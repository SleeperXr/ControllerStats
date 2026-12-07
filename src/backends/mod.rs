pub mod sony_hid;
pub mod windows_ble;
pub mod xbox_xinput;

use crate::models::{
    BatterySample, ChargingState, ConnectionKind, ControllerKind, ControllerState,
    GamepadDiagnostics, WARMUP_STABILIZATION_SECS,
};
use chrono::{Duration, Local};
use hidapi::HidApi;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;

/// Ergebnis eines Hardware-Poll-Durchlaufs inkl. getrennter Controller zur Sitzungs-Archivierung.
pub struct PollOutcome {
    pub updated_ids: Vec<String>,
    pub disconnected: Vec<ControllerState>,
}

/// Vereinheitlichter Hardware-Poller für HID (Sony/Nintendo), XInput (Xbox) und Windows BLE GATT.
pub struct HardwarePoller {
    hid_api: Option<HidApi>,
    hid_manager: sony_hid::SonyHidManager,
    xinput_manager: xbox_xinput::XInputManager,
    last_ble_poll: Option<Instant>,
    cached_ble: Vec<windows_ble::BleBatteryDevice>,
    xinput_slots: HashMap<String, u32>,
    last_poll_instant: HashMap<String, Instant>,
    smoothed_ms: HashMap<String, f32>,
    sim_phase: f32,
}

impl Default for HardwarePoller {
    fn default() -> Self {
        Self::new()
    }
}

impl HardwarePoller {
    pub fn new() -> Self {
        Self {
            hid_api: HidApi::new().ok(),
            hid_manager: sony_hid::SonyHidManager::new(),
            xinput_manager: xbox_xinput::XInputManager::new(),
            last_ble_poll: None,
            cached_ble: Vec::new(),
            xinput_slots: HashMap::new(),
            last_poll_instant: HashMap::new(),
            smoothed_ms: HashMap::new(),
            sim_phase: 0.0,
        }
    }

    /// Aktualisiert die Liste der verbundenen Controller (Hardware + optional Demo-Geräte)
    /// und gibt getrennte Controller zur sauberen Sitzungs-Archivierung zurück.
    pub fn poll_all(
        &mut self,
        existing: &mut Vec<ControllerState>,
        enable_demo: bool,
        force_rescan: bool,
    ) -> PollOutcome {
        let now = Local::now();
        let now_inst = Instant::now();
        let mut active_ids = Vec::new();
        let mut newly_updated_ids = Vec::new();

        if self.hid_api.is_none() && force_rescan {
            self.hid_api = HidApi::new().ok();
        }

        // 1. BLE GATT abfragen: Wenn ein Xbox-Controller gerade verbunden wurde oder noch
        // auf seinen echten 1%-Wert wartet, alle 1 Sekunde abfragen (für sofortige Akku-Anzeige),
        // sonst alle 15 Sekunden (schont Bluetooth-Stack).
        let any_waiting_for_ble = existing.iter().any(|c| {
            c.kind == ControllerKind::XboxWireless && (!c.is_exact_percent || c.is_stabilizing)
        });
        let ble_interval_secs = if any_waiting_for_ble { 1 } else { 15 };

        let should_poll_ble = force_rescan
            || self
                .last_ble_poll
                .map(|t| now_inst.duration_since(t).as_secs() >= ble_interval_secs)
                .unwrap_or(true);
        // Demo-Modus: nur simulierte Controller, echte Hardware bleibt unberührt
        if should_poll_ble && !enable_demo {
            self.cached_ble = windows_ble::poll_ble_controller_batteries();
            self.last_ble_poll = Some(now_inst);
        }

        // 2. Sony DualSense / Edge / DS4 / Switch Pro nicht-blockierend über persistenten HID-Manager abfragen
        if let Some(api) = self.hid_api.as_mut().filter(|_| !enable_demo) {
            for hid in self.hid_manager.poll(api, force_rescan) {
                active_ids.push(hid.id.clone());
                let (hz, ms) = (hid.polling_hz, hid.latency_ms);

                if let Some(ctrl) = existing.iter_mut().find(|c| c.id == hid.id) {
                    let level_changed = ctrl.battery_percent != hid.battery_percent
                        || ctrl.charging_state != hid.charging_state;
                    ctrl.battery_percent = hid.battery_percent;
                    ctrl.charging_state = hid.charging_state;
                    ctrl.connection = hid.connection;
                    ctrl.last_updated = now;
                    let elapsed_secs = (now - ctrl.connected_since).num_seconds().max(0);
                    ctrl.session_playtime_secs = elapsed_secs as u64;

                    let just_stabilized = update_warmup_state(ctrl, elapsed_secs);

                    if ctrl.mac_address.is_none() && hid.mac_address.is_some() {
                        ctrl.mac_address = hid.mac_address.clone();
                    }
                    ctrl.diagnostics.update_sticks(
                        hid.left_stick.0,
                        hid.left_stick.1,
                        hid.right_stick.0,
                        hid.right_stick.1,
                    );
                    ctrl.diagnostics.capture_circle_samples(&hid.stick_samples);
                    ctrl.diagnostics.left_trigger = hid.left_trigger;
                    ctrl.diagnostics.right_trigger = hid.right_trigger;
                    ctrl.diagnostics.active_buttons = hid.active_buttons;
                    ctrl.diagnostics.pressed_buttons = hid.pressed_buttons;
                    ctrl.diagnostics.polling_hz = hz;
                    ctrl.diagnostics.latency_ms = ms;
                    ctrl.diagnostics.imu = hid.imu;

                    append_sample_if_needed(ctrl, now, level_changed || just_stabilized);
                    if !ctrl.is_stabilizing && (level_changed || just_stabilized) {
                        newly_updated_ids.push(ctrl.id.clone());
                    }
                } else {
                    let mut diag = GamepadDiagnostics::default();
                    diag.update_sticks(
                        hid.left_stick.0,
                        hid.left_stick.1,
                        hid.right_stick.0,
                        hid.right_stick.1,
                    );
                    diag.left_trigger = hid.left_trigger;
                    diag.right_trigger = hid.right_trigger;
                    diag.active_buttons = hid.active_buttons;
                    diag.pressed_buttons = hid.pressed_buttons;
                    diag.polling_hz = hz;
                    diag.latency_ms = ms;
                    diag.imu = hid.imu;

                    let mut history = VecDeque::new();
                    history.push_back(BatterySample {
                        timestamp: now,
                        elapsed_minutes: 0.0,
                        battery_percent: hid.battery_percent,
                        is_charging: hid.charging_state.is_charging_or_full(),
                    });

                    existing.push(ControllerState {
                        id: hid.id.clone(),
                        name: hid.name,
                        kind: hid.kind,
                        connection: hid.connection,
                        battery_percent: hid.battery_percent,
                        is_exact_percent: true,
                        charging_state: hid.charging_state,
                        connected_since: now,
                        last_updated: now,
                        session_playtime_secs: 0,
                        is_stabilizing: true,
                        warmup_remaining_secs: WARMUP_STABILIZATION_SECS as u64,
                        eta_status: format!(
                            "Lese echten Akkuwert ein... ({}s)",
                            WARMUP_STABILIZATION_SECS
                        ),
                        eta_remaining_secs: None,
                        mod_reserve_secs: 0,
                        time_spent_at_low_step_secs: 0,
                        history,
                        diagnostics: diag,
                        notified_connected: false,
                        notified_low_20: false,
                        notified_critical_10: false,
                        notified_full: false,
                        session_start_time: now,
                        session_start_battery: hid.battery_percent,
                        peak_left_drift: 0.0,
                        peak_right_drift: 0.0,
                        hz_sum: hz as f64,
                        hz_count: 1,
                        mac_address: hid.mac_address.clone(),
                        last_csv_log_at: None,
                        last_battery_for_cycles: hid.battery_percent,
                        session_was_charging: hid.charging_state.is_charging_or_full(),
                    });
                }
            }
        }

        // 3. Xbox Controller über XInput + Upgrade durch BLE GATT (exakte % UND physische MAC-ID)
        let xbox_ble_devices: Vec<windows_ble::BleBatteryDevice> = self
            .cached_ble
            .iter()
            .filter(|b| b.is_xbox)
            .cloned()
            .collect();

        let xinput = if enable_demo {
            Vec::new()
        } else {
            self.xinput_manager.poll(force_rescan)
        };
        for (idx, mut xb) in xinput
            .into_iter()
            .enumerate()
        {
            let mut xb_mac: Option<String> = None;
            let fallback_slot_id = xb.id.clone();
            if let Some(ble_dev) = xbox_ble_devices.get(idx) {
                xb.battery_percent = ble_dev.battery_percent;
                xb.is_exact_percent = true;
                xb.connection = ConnectionKind::BluetoothLE;
                xb_mac = ble_dev.mac_address.clone();
                // Wenn das BLE-Gerät eine echte MAC-basierte ID liefert (XBOX-XX:XX:...),
                // diese direkt als eindeutige Hardware-ID nutzen und ggf. einen bestehenden Slot-Eintrag nahtlos migrieren.
                if ble_dev.id.starts_with("XBOX-") {
                    if let Some(slot_ctrl) = existing.iter_mut().find(|c| c.id == fallback_slot_id) {
                        slot_ctrl.id = ble_dev.id.clone();
                        slot_ctrl.mac_address = xb_mac.clone();
                    }
                    xb.id = ble_dev.id.clone();
                }
            }

            self.xinput_slots.insert(xb.id.clone(), xb.slot);
            active_ids.push(xb.id.clone());
            let (hz, ms) = self.measure_rate(&xb.id, now_inst);

            if let Some(ctrl) = existing.iter_mut().find(|c| c.id == xb.id) {
                let level_changed = ctrl.battery_percent != xb.battery_percent
                    || ctrl.charging_state != xb.charging_state;
                ctrl.battery_percent = xb.battery_percent;
                ctrl.is_exact_percent = xb.is_exact_percent;
                ctrl.charging_state = xb.charging_state;
                ctrl.connection = xb.connection;
                if ctrl.mac_address.is_none() && xb_mac.is_some() {
                    ctrl.mac_address = xb_mac.clone();
                }
                ctrl.last_updated = now;
                let elapsed_secs = (now - ctrl.connected_since).num_seconds().max(0);
                ctrl.session_playtime_secs = elapsed_secs as u64;

                let just_stabilized = update_warmup_state(ctrl, elapsed_secs);

                ctrl.diagnostics.update_sticks(
                    xb.left_stick.0,
                    xb.left_stick.1,
                    xb.right_stick.0,
                    xb.right_stick.1,
                );
                ctrl.diagnostics.left_trigger = xb.left_trigger;
                ctrl.diagnostics.right_trigger = xb.right_trigger;
                ctrl.diagnostics.active_buttons = xb.active_buttons;
                ctrl.diagnostics.pressed_buttons = xb.pressed_buttons;
                ctrl.diagnostics.polling_hz = hz;
                ctrl.diagnostics.latency_ms = ms;

                append_sample_if_needed(ctrl, now, level_changed || just_stabilized);
                if !ctrl.is_stabilizing && (level_changed || just_stabilized) {
                    newly_updated_ids.push(ctrl.id.clone());
                }
            } else {
                let mut diag = GamepadDiagnostics::default();
                diag.update_sticks(
                    xb.left_stick.0,
                    xb.left_stick.1,
                    xb.right_stick.0,
                    xb.right_stick.1,
                );
                diag.left_trigger = xb.left_trigger;
                diag.right_trigger = xb.right_trigger;
                diag.active_buttons = xb.active_buttons;
                diag.pressed_buttons = xb.pressed_buttons;
                diag.polling_hz = hz;
                diag.latency_ms = ms;

                let mut history = VecDeque::new();
                history.push_back(BatterySample {
                    timestamp: now,
                    elapsed_minutes: 0.0,
                    battery_percent: xb.battery_percent,
                    is_charging: xb.charging_state.is_charging_or_full(),
                });

                existing.push(ControllerState {
                    id: xb.id.clone(),
                    name: xb.name,
                    kind: ControllerKind::XboxWireless,
                    connection: xb.connection,
                    battery_percent: xb.battery_percent,
                    is_exact_percent: xb.is_exact_percent,
                    charging_state: xb.charging_state,
                    connected_since: now,
                    last_updated: now,
                    session_playtime_secs: 0,
                    is_stabilizing: true,
                    warmup_remaining_secs: WARMUP_STABILIZATION_SECS as u64,
                    eta_status: format!(
                        "Lese echten Akkuwert ein... ({}s)",
                        WARMUP_STABILIZATION_SECS
                    ),
                    eta_remaining_secs: None,
                    mod_reserve_secs: 0,
                    time_spent_at_low_step_secs: 0,
                    history,
                    diagnostics: diag,
                    notified_connected: false,
                    notified_low_20: false,
                    notified_critical_10: false,
                    notified_full: false,
                    session_start_time: now,
                    session_start_battery: xb.battery_percent,
                    peak_left_drift: 0.0,
                    peak_right_drift: 0.0,
                    hz_sum: hz as f64,
                    hz_count: 1,
                    mac_address: xb_mac,
                    last_csv_log_at: None,
                    last_battery_for_cycles: xb.battery_percent,
                    session_was_charging: xb.charging_state.is_charging_or_full(),
                });
            }
        }

        // 4. Weitere reine Bluetooth-LE-Gamepads (die nicht schon über XInput laufen)
        for ble_dev in self.cached_ble.iter().filter(|b| !b.is_xbox) {
            active_ids.push(ble_dev.id.clone());
            if let Some(ctrl) = existing.iter_mut().find(|c| c.id == ble_dev.id) {
                let changed = ctrl.battery_percent != ble_dev.battery_percent;
                ctrl.battery_percent = ble_dev.battery_percent;
                if ctrl.mac_address.is_none() && ble_dev.mac_address.is_some() {
                    ctrl.mac_address = ble_dev.mac_address.clone();
                }
                ctrl.last_updated = now;
                let elapsed_secs = (now - ctrl.connected_since).num_seconds().max(0);
                ctrl.session_playtime_secs = elapsed_secs as u64;

                let just_stabilized = update_warmup_state(ctrl, elapsed_secs);

                append_sample_if_needed(ctrl, now, changed || just_stabilized);
                if !ctrl.is_stabilizing && (changed || just_stabilized) {
                    newly_updated_ids.push(ctrl.id.clone());
                }
            } else {
                let mut history = VecDeque::new();
                history.push_back(BatterySample {
                    timestamp: now,
                    elapsed_minutes: 0.0,
                    battery_percent: ble_dev.battery_percent,
                    is_charging: false,
                });
                existing.push(ControllerState {
                    id: ble_dev.id.clone(),
                    name: ble_dev.name.clone(),
                    kind: ControllerKind::GenericBluetooth,
                    connection: ConnectionKind::BluetoothLE,
                    battery_percent: ble_dev.battery_percent,
                    is_exact_percent: true,
                    charging_state: ChargingState::Discharging,
                    connected_since: now,
                    last_updated: now,
                    session_playtime_secs: 0,
                    is_stabilizing: true,
                    warmup_remaining_secs: WARMUP_STABILIZATION_SECS as u64,
                    eta_status: format!(
                        "Lese echten Akkuwert ein... ({}s)",
                        WARMUP_STABILIZATION_SECS
                    ),
                    eta_remaining_secs: None,
                    mod_reserve_secs: 0,
                    time_spent_at_low_step_secs: 0,
                    history,
                    diagnostics: GamepadDiagnostics::default(),
                    notified_connected: false,
                    notified_low_20: false,
                    notified_critical_10: false,
                    notified_full: false,
                    session_start_time: now,
                    session_start_battery: ble_dev.battery_percent,
                    peak_left_drift: 0.0,
                    peak_right_drift: 0.0,
                    hz_sum: 125.0,
                    hz_count: 1,
                    mac_address: ble_dev.mac_address.clone(),
                    last_csv_log_at: None,
                    last_battery_for_cycles: ble_dev.battery_percent,
                    session_was_charging: false,
                });
            }
        }

        // 5. Optionaler Simulations-Modus falls per --demo gestartet
        if enable_demo {
            self.sim_phase += 0.14;
            self.inject_demo_controllers(existing, &mut active_ids, &mut newly_updated_ids);
        }

        // Nicht mehr verbundene Controller sauber extrahieren (statt still zu verwerfen!),
        // damit deren laufende Sitzungen im Profil archiviert werden können.
        let mut disconnected = Vec::new();
        let mut kept = Vec::with_capacity(existing.len());
        for ctrl in existing.drain(..) {
            if active_ids.contains(&ctrl.id) {
                kept.push(ctrl);
            } else {
                self.xinput_slots.remove(&ctrl.id);
                disconnected.push(ctrl);
            }
        }
        *existing = kept;

        PollOutcome {
            updated_ids: newly_updated_ids,
            disconnected,
        }
    }

    /// Steuert die Vibrationsmotoren (Rumble) für Xbox (XInput) und PlayStation (HID) an.
    /// left_pct: 0..100 % (Schweres Bass-Rumpeln)
    /// right_pct: 0..100 % (Feiner Hochfrequenz-Buzz)
    pub fn set_rumble(&mut self, controller_id: &str, left_pct: u8, right_pct: u8) -> Result<(), String> {
        let left_pct = left_pct.min(100);
        let right_pct = right_pct.min(100);

        if let Some(&slot) = self.xinput_slots.get(controller_id) {
            let left_speed = ((left_pct as u32 * 65535) / 100) as u16;
            let right_speed = ((right_pct as u32 * 65535) / 100) as u16;
            return self.xinput_manager.set_rumble(slot, left_speed, right_speed);
        } else if controller_id.starts_with("XINPUT-SLOT-") {
            // Fallback für direkte Slot-ID
            if let Ok(slot_num) = controller_id.trim_start_matches("XINPUT-SLOT-").parse::<u32>() {
                let slot = slot_num.saturating_sub(1);
                let left_speed = ((left_pct as u32 * 65535) / 100) as u16;
                let right_speed = ((right_pct as u32 * 65535) / 100) as u16;
                return self.xinput_manager.set_rumble(slot, left_speed, right_speed);
            }
        } else if controller_id.starts_with("SIM-") {
            return Ok(());
        } else {
            // DualSense / DualShock 4 via HID Output Report (USB 0x02 / BT 0x31)
            let left_val = ((left_pct as u32 * 255) / 100) as u8;
            let right_val = ((right_pct as u32 * 255) / 100) as u8;
            return self.hid_manager.set_dualsense_rumble(controller_id, left_val, right_val);
        }

        Err(format!("Vibration für Controller-ID {} nicht unterstützt", controller_id))
    }

    /// Steuert die adaptiven Trigger (Schrittmotoren) für Sony DualSense & Edge Controller.
    /// trigger: "left", "right" oder "both"
    /// mode: "off", "rigid", "feedback", "weapon", "vibration"
    /// start_pos: 0..9 (Wegpunkt für den Beginn des Effekts)
    /// force: 1..8 (Gegenkraft-Stufe)
    /// freq: 10..50 Hz (Vibrationsfrequenz)
    pub fn set_trigger_effect(
        &mut self,
        controller_id: &str,
        trigger: &str,
        mode: &str,
        start_pos: u8,
        force: u8,
        freq: u8,
    ) -> Result<(), String> {
        if controller_id.starts_with("SIM-") {
            return Ok(());
        } else if controller_id.starts_with("XINPUT-SLOT-") {
            return Err("Adaptive Trigger werden auf Xbox Controllern nicht unterstützt".to_string());
        }

        let start = start_pos.clamp(0, 9);
        let f = force.clamp(1, 8);
        // Zonenformat der DualSense-Firmware (10 Zonen à 10 % Weg, Kraft 1..8)
        let (raw_mode, params) = match mode {
            // Fester Anschlag: volle Kraft ab der Startzone
            "rigid" => sony_hid::trigger_feedback(start, 8),
            // Bogen spannen: Widerstand steigt bis zum Ende an
            "feedback" => sony_hid::trigger_slope(start, f),
            // Druckpunkt mit Snap über drei Zonen
            "weapon" => sony_hid::trigger_weapon(start, start.saturating_add(3), f),
            // Rattern / ABS
            "vibration" => sony_hid::trigger_vibration(start, f, freq.clamp(5, 60)),
            _ => (sony_hid::TRIGGER_MODE_OFF, [0u8; 10]),
        };

        self.hid_manager.set_dualsense_trigger_effect(
            controller_id,
            trigger,
            raw_mode,
            params,
        )
    }

    /// Steuert die Touchpad-RGB-Lightbar für Sony DualSense & Edge Controller.
    pub fn set_lightbar(&mut self, controller_id: &str, r: u8, g: u8, b: u8) -> Result<(), String> {
        if controller_id.starts_with("SIM-") {
            return Ok(());
        } else if controller_id.starts_with("XINPUT-SLOT-") {
            return Err("Lightbar wird auf Xbox Controllern nicht unterstützt".to_string());
        }

        self.hid_manager.set_dualsense_lightbar(controller_id, r, g, b)
    }

    fn measure_rate(&mut self, id: &str, now: Instant) -> (f32, f32) {
        if let Some(prev) = self.last_poll_instant.insert(id.to_string(), now) {
            let dt_ms = (now.duration_since(prev).as_secs_f32() * 1000.0).clamp(0.5, 500.0);
            let entry = self.smoothed_ms.entry(id.to_string()).or_insert(dt_ms);
            *entry = *entry * 0.85 + dt_ms * 0.15;
            let hz = (1000.0 / *entry).clamp(1.0, 1000.0);
            (hz, *entry)
        } else {
            self.smoothed_ms.insert(id.to_string(), 4.0);
            (250.0, 4.0)
        }
    }

    fn inject_demo_controllers(
        &self,
        existing: &mut Vec<ControllerState>,
        active_ids: &mut Vec<String>,
        newly_updated_ids: &mut Vec<String>,
    ) {
        let now = Local::now();
        let ds_id = "SIM-DUALSENSE-2500MAH".to_string();
        active_ids.push(ds_id.clone());

        // Demo: linker Stick kreist am Rand (leicht eckiges Gate) für den Kreis-Test,
        // rechter Stick zeigt leichten Ruhe-Drift.
        let a = self.sim_phase * 1.3;
        let gate = 1.0 + 0.06 * (a * 4.0).cos().abs();
        let lx = (a.cos() * gate).clamp(-1.0, 1.0);
        let ly = (a.sin() * gate).clamp(-1.0, 1.0);
        let rx = ((self.sim_phase * 0.7).cos() * 0.024) - 0.019;
        let ry = ((self.sim_phase * 0.7).sin() * 0.021) + 0.014;

        let pitch = (self.sim_phase * 0.6).sin() * 14.5;
        let roll = (self.sim_phase * 0.45).cos() * 22.0;
        let yaw_dps = (self.sim_phase * 0.8).sin() * 32.0;
        let ds_imu = crate::models::ImuReading {
            has_imu: true,
            pitch_deg: pitch,
            roll_deg: roll,
            yaw_dps,
            accel_g: (
                (roll / 57.29578).sin() * 0.4,
                (pitch / 57.29578).sin() * 0.35,
                0.97,
            ),
            gyro_dps: (pitch * 1.8, roll * 1.4, yaw_dps),
        };

        if let Some(ds) = existing.iter_mut().find(|c| c.id == ds_id) {
            ds.last_updated = now;
            ds.session_playtime_secs = (now - ds.connected_since).num_seconds().max(0) as u64;
            ds.diagnostics.update_sticks(lx, ly, rx, ry);
            ds.diagnostics.imu = ds_imu;
        } else {
            let start = now - Duration::minutes(95);
            let mut history = VecDeque::new();
            for (mins, pct) in [(0.0, 90u8), (32.0, 80), (68.0, 70), (95.0, 70)] {
                history.push_back(BatterySample {
                    timestamp: start + Duration::minutes(mins as i64),
                    elapsed_minutes: mins,
                    battery_percent: pct,
                    is_charging: false,
                });
            }
            let mut diag = GamepadDiagnostics::default();
            diag.update_sticks(lx, ly, rx, ry);
            diag.polling_hz = 655.0;
            diag.latency_ms = 1.5;
            diag.imu = ds_imu;

            existing.push(ControllerState {
                id: ds_id.clone(),
                name: "DualSense Midnight Black (2500 mAh Mod)".to_string(),
                kind: ControllerKind::DualSense,
                connection: ConnectionKind::BluetoothClassic,
                battery_percent: 70,
                is_exact_percent: true,
                charging_state: ChargingState::Discharging,
                connected_since: start,
                last_updated: now,
                session_playtime_secs: 95 * 60,
                is_stabilizing: false,
                warmup_remaining_secs: 0,
                eta_status: "Berechne...".to_string(),
                eta_remaining_secs: None,
                mod_reserve_secs: 0,
                time_spent_at_low_step_secs: 0,
                history,
                diagnostics: diag,
                notified_connected: true,
                notified_low_20: false,
                notified_critical_10: false,
                notified_full: false,
                session_start_time: start,
                session_start_battery: 90,
                peak_left_drift: 1.4,
                peak_right_drift: 1.6,
                hz_sum: 655.0 * 200.0,
                hz_count: 200,
                mac_address: Some("C8:7F:54:31:8A:99".to_string()),
                last_csv_log_at: None,
                last_battery_for_cycles: 70,
                session_was_charging: false,
            });
            newly_updated_ids.push(ds_id);
        }
    }
}

/// Aktualisiert den Aufwärm- und Stabilisierungsstatus.
/// Verhindert fehlerhafte Früh-Meldungen:
/// - Bei DualSense / HID wird 5 Sekunden auf stabilisierte ADC-Werte gewartet.
/// - Bei Xbox-Controllern wird aktiv gewartet, bis der echte 1%-Akkustand über den
///   Windows BLE GATT Battery Service eingetroffen ist (is_exact_percent == true),
///   maximal jedoch 25 Sekunden als Sicherheits-Timeout.
fn update_warmup_state(ctrl: &mut ControllerState, elapsed_secs: i64) -> bool {
    let was_stabilizing = ctrl.is_stabilizing;

    let is_still_warming_up = if ctrl.kind == ControllerKind::XboxWireless && !ctrl.is_exact_percent {
        // Noch kein echter BLE GATT 1%-Wert da: Weiter stabilisieren (bis maximal 25s)
        elapsed_secs < 25
    } else {
        // DualSense oder bereits mit echtem 1%-Wert: 5 Sekunden genügen völlig
        elapsed_secs < WARMUP_STABILIZATION_SECS
    };

    if is_still_warming_up {
        ctrl.is_stabilizing = true;
        let max_secs = if ctrl.kind == ControllerKind::XboxWireless && !ctrl.is_exact_percent {
            25
        } else {
            WARMUP_STABILIZATION_SECS
        };
        ctrl.warmup_remaining_secs = (max_secs - elapsed_secs).max(1) as u64;
        false
    } else {
        ctrl.is_stabilizing = false;
        ctrl.warmup_remaining_secs = 0;
        was_stabilizing
    }
}

fn append_sample_if_needed(
    ctrl: &mut ControllerState,
    now: chrono::DateTime<Local>,
    level_changed: bool,
) {
    // Während der ersten 15s (Stabilisierung) überschreiben wir den Startpunkt laufend mit dem
    // aktuellsten Wert, damit ein initialer 4%-/5%-Einschaltwert niemals im Graphen stehenbleibt.
    if ctrl.is_stabilizing {
        ctrl.session_start_battery = ctrl.battery_percent;
        ctrl.history.clear();
        ctrl.history.push_back(BatterySample {
            timestamp: now,
            elapsed_minutes: 0.0,
            battery_percent: ctrl.battery_percent,
            is_charging: ctrl.charging_state.is_charging_or_full(),
        });
        return;
    }

    let elapsed_mins =
        ((now - ctrl.connected_since).num_seconds() - WARMUP_STABILIZATION_SECS).max(0) as f64
            / 60.0;

    if elapsed_mins == 0.0 && ctrl.history.len() <= 1 {
        ctrl.history.clear();
        ctrl.history.push_back(BatterySample {
            timestamp: now,
            elapsed_minutes: 0.0,
            battery_percent: ctrl.battery_percent,
            is_charging: ctrl.charging_state.is_charging_or_full(),
        });
        return;
    }

    let should_add = level_changed
        || ctrl
            .history
            .back()
            .map(|last| (elapsed_mins - last.elapsed_minutes) >= 0.25)
            .unwrap_or(true);

    if should_add {
        ctrl.history.push_back(BatterySample {
            timestamp: now,
            elapsed_minutes: elapsed_mins,
            battery_percent: ctrl.battery_percent,
            is_charging: ctrl.charging_state.is_charging_or_full(),
        });
        if ctrl.history.len() > 720 {
            ctrl.history.pop_front();
        }
    }
}
