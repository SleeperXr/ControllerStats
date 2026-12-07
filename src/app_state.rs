use crate::autostart;
use crate::backends::HardwarePoller;
use crate::csv_logger::CsvLogger;
use crate::eta_engine::EtaEngine;
use crate::models::{
    AppConfig, BatterySample, BatteryTrainingPhase, ChargingState, ControllerKind,
    ControllerSessionRecord, ControllerState, CsvLogEntry, LearnedBatteryProfile, LiveSegment,
};
use crate::notifications::{evaluate_notifications, send_windows_toast};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};


#[derive(Serialize, Clone)]
pub struct BatterySampleDto {
    pub elapsed_minutes: f64,
    pub battery_percent: u8,
    pub is_charging: bool,
}

#[derive(Serialize, Clone, Copy)]
pub struct ImuDto {
    pub has_imu: bool,
    pub pitch_deg: f32,
    pub roll_deg: f32,
    pub yaw_dps: f32,
    pub accel_g: (f32, f32, f32),
    pub gyro_dps: (f32, f32, f32),
}

#[derive(Serialize, Clone, Copy)]
pub struct ReachDto {
    pub avg_deficit_pct: f32,
    pub min_reach_pct: f32,
    pub min_reach_deg: u16,
    pub max_reach_pct: f32,
}

impl From<crate::models::ReachStats> for ReachDto {
    fn from(r: crate::models::ReachStats) -> Self {
        Self {
            avg_deficit_pct: r.avg_deficit_pct,
            min_reach_pct: r.min_reach_pct,
            min_reach_deg: r.min_reach_deg,
            max_reach_pct: r.max_reach_pct,
        }
    }
}

#[derive(Serialize)]
pub struct DiagnosticsDto {
    pub left_stick: (f32, f32),
    pub right_stick: (f32, f32),
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub left_drift_pct: f32,
    pub right_drift_pct: f32,
    pub left_trail: Vec<(f32, f32)>,
    pub right_trail: Vec<(f32, f32)>,
    /// Kreis-Test: 360 Segmente (max. Radius je Grad, 0 = noch nicht erreicht)
    pub left_circle: Vec<f32>,
    pub right_circle: Vec<f32>,
    pub left_reach: Option<ReachDto>,
    pub right_reach: Option<ReachDto>,
    pub left_circle_coverage_pct: f32,
    pub right_circle_coverage_pct: f32,
    pub circle_samples: u64,
    pub polling_hz: f32,
    pub latency_ms: f32,
    pub active_buttons: String,
    pub pressed_buttons: Vec<String>,
    pub recommended_deadzone_pct: f32,
    pub imu: ImuDto,
}

#[derive(Serialize, Clone)]
pub struct ControllerProfileDto {
    pub controller_id: String,
    pub custom_name: String,
    pub mac_address: Option<String>,
    pub hardware_model: String,
    pub is_connected: bool,
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
    pub installed_capacity_mah: u32,
    pub stock_capacity_mah: u32,
    pub total_playtime_secs: u64,
    pub total_charge_cycles: u32,
    pub battery_health_pct: u8,
    pub avg_session_hours: f64,
    pub avg_discharge_rate: f64,
    pub first_seen: String,
    pub last_seen: String,
    pub session_count: usize,
    pub sessions: Vec<ControllerSessionRecord>,
    pub historical_samples: Vec<BatterySampleDto>,
}

#[derive(Serialize)]
pub struct ControllerDto {
    pub id: String,
    pub name: String,
    pub kind_label: String,
    pub stock_capacity_mah: u32,
    pub installed_capacity_mah: u32,
    pub connection_badge: String,
    pub battery_percent: u8,
    pub is_exact_percent: bool,
    pub charging_state: String,
    pub is_charging: bool,
    pub is_stabilizing: bool,
    pub warmup_remaining_secs: u64,
    pub session_playtime_secs: u64,
    pub eta_status: String,
    pub eta_remaining_secs: Option<u64>,
    pub mod_reserve_secs: u64,
    pub training_step: u8,
    pub training_phase_label: String,
    pub training_progress_pct: u8,
    pub observed_discharge_drop_pct: u32,
    pub cable_unplug_offset_pct: u8,
    pub learned_tail_reserve_secs: u64,
    pub training_cycles_completed: u32,
    pub mac_address: Option<String>,
    pub hardware_id: String,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
    pub total_charge_cycles: u32,
    pub battery_health_pct: u8,
    pub avg_session_hours: f64,
    pub avg_discharge_rate: f64,
    pub session_count: usize,
    pub session_start_battery: u8,
    pub discharge_rate_pct_per_hour: f64,
    pub sessions: Vec<ControllerSessionRecord>,
    pub history: Vec<BatterySampleDto>,
    /// Aktueller Entlade-Zyklus über alle Sitzungen seit der letzten Ladung (None beim Laden)
    pub discharge_cycle: Option<DischargeCycleDto>,
    pub diagnostics: DiagnosticsDto,
}

#[derive(Serialize)]
pub struct DischargeCycleDto {
    /// true = abgeschlossener Zyklus (Controller lädt gerade)
    pub completed: bool,
    pub started_at: Option<String>,
    pub start_battery_pct: u8,
    pub current_battery_pct: u8,
    pub runtime_secs: u64,
    pub session_count: usize,
    pub dropped_pct: u8,
    pub secs_per_pct: Option<f64>,
    /// Verlauf mit kumulierter Laufzeit (Minuten) als X-Achse, auf max. 240 Punkte reduziert
    pub samples: Vec<BatterySampleDto>,
}

fn live_segment(c: &ControllerState) -> LiveSegment<'_> {
    LiveSegment {
        start_battery_pct: c.session_start_battery,
        current_battery_pct: c.battery_percent,
        runtime_secs: c.session_playtime_secs,
        history: &c.history,
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct AppConfigDto {
    pub poll_interval_secs: u64,
    pub notify_on_connect: bool,
    pub notify_low_threshold: u8,
    pub notify_critical_threshold: u8,
    pub notify_on_full: bool,
    pub autostart_minimized: bool,
    pub enable_demo_controllers: bool,
    pub csv_log_path: String,
}

#[derive(Serialize)]
pub struct ApiStateResponse {
    pub controllers: Vec<ControllerDto>,
    pub all_profiles: Vec<ControllerProfileDto>,
    pub config: AppConfigDto,
    pub app_version: &'static str,
    pub is_installed: bool,
    pub installed_path: String,
    pub csv_log_full_path: String,
    pub recent_logs: Vec<CsvLogEntry>,
}

#[derive(Serialize)]
pub struct ControllerDiagnosticsItemDto {
    pub id: String,
    pub diagnostics: DiagnosticsDto,
}

#[derive(Serialize)]
pub struct ApiDiagnosticsResponse {
    pub items: Vec<ControllerDiagnosticsItemDto>,
}

/// Gemeinsamer App-Zustand zwischen Hardware-Abfrage, Tray und Oberfläche.
pub struct SharedAppState {
    pub config: AppConfig,
    pub controllers: Vec<ControllerState>,
    pub poller: HardwarePoller,
    pub eta_engine: EtaEngine,
    pub csv_logger: CsvLogger,
    pub last_poll: Instant,
    pub last_eta_eval: Instant,
    pub last_fast_ui_request: Option<Instant>,
    pub last_config_save: Instant,
    pub minimize_requested: bool,
    pub rumble_reset_at: Option<(String, Instant)>,
    /// Nur lesen: Config und CSV werden nicht geschrieben (native Vorschau neben der App).
    pub read_only: bool,
    /// Demo-Modus: eigener Datenordner, keine Änderungen an Registry oder Installation.
    pub sandbox: bool,
}

impl SharedAppState {
    pub fn new(force_demo: bool) -> Self {
        // Erster Start im Datenordner = es gibt dort noch keine Config. Nur dann werden Altdateien
        // übernommen. Sonst würde ein vom Nutzer geleertes oder gelöschtes CSV-Log bei jedem Start
        // aus dem alten Installations-/Projektordner wiederhergestellt.
        let first_run_in_data_dir = !crate::paths::config_path().exists();

        let mut config = load_config();
        config.autostart_minimized = autostart::is_autostart_enabled();
        config.enable_demo_controllers = force_demo;

        let mut poller = HardwarePoller::new();
        let mut eta_engine = EtaEngine::new();
        if first_run_in_data_dir && !Path::new(&config.csv_log_path).is_absolute() {
            crate::paths::migrate_legacy_file(&config.csv_log_path);
        }
        let csv_path = crate::paths::resolve_data_file(&config.csv_log_path);
        let mut csv_logger = CsvLogger::new(&csv_path.to_string_lossy());
        let mut controllers = Vec::new();

        let outcome = poller.poll_all(&mut controllers, config.enable_demo_controllers, true);
        let now_inst = Instant::now();
        for ctrl in &mut controllers {
            let profile = get_or_create_profile(
                &mut config.profiles,
                &ctrl.id,
                ctrl.kind,
                ctrl.mac_address.as_deref(),
            );
            // Demo-Modus: Beispiel-Profil mit Sitzungsverlauf (nur wenn noch keins existiert)
            if ctrl.id == DEMO_DUALSENSE_ID && profile.sessions.is_empty() {
                *profile = demo_dualsense_profile();
            }
            // Gespeicherten eigenen Namen immer auf den verbundenen Controller anwenden
            if !profile.custom_name.trim().is_empty() {
                ctrl.name = profile.custom_name.clone();
            }
            eta_engine.update_controller(ctrl, profile);
            if outcome.updated_ids.contains(&ctrl.id) && !ctrl.is_stabilizing {
                csv_logger.append_controller_state(ctrl);
                ctrl.last_csv_log_at = Some(now_inst);
            }
        }

        if force_demo && !config.profiles.iter().any(|p| p.controller_id == DEMO_XBOX_ID) {
            config.profiles.push(demo_xbox_profile());
        }

        let now = Instant::now();
        Self {
            config,
            controllers,
            poller,
            eta_engine,
            csv_logger,
            last_poll: now,
            last_eta_eval: now,
            last_fast_ui_request: None,
            last_config_save: now,
            minimize_requested: false,
            rumble_reset_at: None,
            read_only: false,
            sandbox: false,
        }
    }

    /// Demo-Modus: keine Änderungen an Registry oder Installation.
    pub fn enable_demo_sandbox(&mut self) {
        self.sandbox = true;
    }

    /// Schaltet den Nur-Lesen-Modus für Config und CSV-Log.

    pub fn set_read_only(&mut self, on: bool) {
        self.read_only = on;
        self.csv_logger.read_only = on;
    }

    pub fn save_config(&mut self) {
        if self.read_only {
            self.last_config_save = Instant::now();
            return;
        }
        match serde_json::to_string_pretty(&self.config) {
            Ok(json) => {
                let path = crate::paths::config_path();
                if let Err(e) = crate::paths::write_atomic(&path, json.as_bytes()) {
                    eprintln!("Config konnte nicht nach {} gespeichert werden: {e}", path.display());
                }
            }
            Err(e) => eprintln!("Config konnte nicht serialisiert werden: {e}"),
        }
        self.last_config_save = Instant::now();
    }

    /// Archiviert eine abgeschlossene (oder manuell gesicherte) Controller-Sitzung ins Profil.
    /// Gibt `true` zurück, wenn tatsächlich eine Sitzung angelegt wurde.
    pub fn archive_controller_session(
        &mut self,
        ctrl: &ControllerState,
        reason: &str,
        force_short: bool,
    ) -> bool {
        let now_local = Local::now();
        let duration_secs = (now_local - ctrl.session_start_time).num_seconds().max(0) as u64;
        let battery_changed = ctrl.session_start_battery != ctrl.battery_percent;

        // Kurze Fehlverbindungen (< 15s ohne Akku-Änderung) nicht als Rauschen archivieren,
        // außer der Nutzer fordert die Archivierung manuell an.
        if !force_short && duration_secs < 15 && !battery_changed {
            return false;
        }

        let duration_minutes = (duration_secs as f64 / 60.0).max(0.1);
        let was_charging = ctrl.session_was_charging || ctrl.charging_state.is_charging_or_full();

        let discharge_rate = if !was_charging
            && duration_secs >= 30
            && ctrl.session_start_battery > ctrl.battery_percent
        {
            let hrs = duration_secs as f64 / 3600.0;
            let drop = (ctrl.session_start_battery - ctrl.battery_percent) as f64;
            ((drop / hrs) * 10.0).round() / 10.0
        } else {
            0.0
        };

        let avg_hz = if ctrl.hz_count > 0 {
            ((ctrl.hz_sum / ctrl.hz_count as f64) * 10.0).round() as f32 / 10.0
        } else {
            ctrl.diagnostics.polling_hz.round()
        };

        // Verlaufspunkte auf maximal 60 Stützstellen komprimieren (Start- & Endpunkt immer erhalten)
        let samples = downsample_battery_samples(&ctrl.history, 60);

        let record = ControllerSessionRecord {
            session_id: format!("{}-{}", ctrl.id, now_local.timestamp_millis()),
            started_at: ctrl.session_start_time.format("%d.%m.%Y %H:%M").to_string(),
            ended_at: now_local.format("%H:%M").to_string(),
            duration_minutes: (duration_minutes * 10.0).round() / 10.0,
            start_battery_pct: ctrl.session_start_battery,
            end_battery_pct: ctrl.battery_percent,
            discharge_rate_pct_per_hour: discharge_rate,
            connection_type: ctrl.connection.badge_text().to_string(),
            was_charging,
            avg_polling_hz: avg_hz,
            peak_left_drift_pct: (ctrl.peak_left_drift * 10.0).round() / 10.0,
            peak_right_drift_pct: (ctrl.peak_right_drift * 10.0).round() / 10.0,
            samples: samples.clone(),
        };

        let profile = get_or_create_profile(
            &mut self.config.profiles,
            &ctrl.id,
            ctrl.kind,
            ctrl.mac_address.as_deref(),
        );
        profile.total_playtime_secs = profile.total_playtime_secs.saturating_add(duration_secs);
        profile.last_seen = Some(now_local.format("%d.%m.%Y %H:%M").to_string());
        if !samples.is_empty() {
            profile.historical_samples = samples;
        }
        profile.record_session(record);
        profile.recalculate_battery_health();

        self.csv_logger.append_event(
            ctrl,
            reason,
            &format!(
                "Sitzung archiviert ({:.1} Min · {}% -> {}%)",
                duration_minutes, ctrl.session_start_battery, ctrl.battery_percent
            ),
        );
        true
    }

    /// Sauberes Beenden: Archiviert alle noch aktiven Sitzungen und speichert die Config atomar.
    pub fn shutdown(&mut self) {
        let active_snapshot = self.controllers.clone();
        for ctrl in &active_snapshot {
            if !ctrl.is_stabilizing {
                self.archive_controller_session(ctrl, "App beendet", false);
            }
        }
        self.save_config();
    }

    pub fn poll_hardware(&mut self, force: bool) {
        let now = Instant::now();
        if !force && now.duration_since(self.last_poll) < Duration::from_millis(2) {
            return;
        }
        self.last_poll = now;

        // Automatische Rumble-Rücksetzung nach Ablauf eines Test-Impulses (z. B. 0.5s)
        if let Some((ref id, reset_instant)) = self.rumble_reset_at {
            if now >= reset_instant {
                let _ = self.poller.set_rumble(id, 0, 0);
                self.rumble_reset_at = None;
            }
        }

        let outcome =
            self.poller
                .poll_all(&mut self.controllers, self.config.enable_demo_controllers, force);

        // Getrennte Controller sofort archivieren!
        let mut archived_any = false;
        for disconnected_ctrl in &outcome.disconnected {
            self.eta_engine.reset_tracker(&disconnected_ctrl.id);
            if !disconnected_ctrl.is_stabilizing
                && self.archive_controller_session(disconnected_ctrl, "Getrennt", false)
            {
                archived_any = true;
            }
        }
        if archived_any {
            self.save_config();
        }

        let should_eval_eta = force
            || !outcome.updated_ids.is_empty()
            || now.duration_since(self.last_eta_eval) >= Duration::from_millis(500);

        if should_eval_eta {
            self.last_eta_eval = now;
            let poll_interval = Duration::from_secs(self.config.poll_interval_secs.max(2));
            let mut segments_to_archive: Vec<(ControllerState, &'static str)> = Vec::new();

            for ctrl in &mut self.controllers {
                // Nur echten Ruhe-Drift (< 12% Auslenkung) für das Sitzungs-Peak messen,
                // damit normales Spielen (100% Stick-Vollausschlag) den Drift-Wert nicht verfälscht.
                if ctrl.diagnostics.left_drift_pct < 12.0 {
                    ctrl.peak_left_drift = ctrl.peak_left_drift.max(ctrl.diagnostics.left_drift_pct);
                }
                if ctrl.diagnostics.right_drift_pct < 12.0 {
                    ctrl.peak_right_drift =
                        ctrl.peak_right_drift.max(ctrl.diagnostics.right_drift_pct);
                }
                ctrl.hz_sum += ctrl.diagnostics.polling_hz as f64;
                ctrl.hz_count += 1;

                // Wechsel zwischen Entladen <-> Laden erkennen und abgeschlossenes Segment archivieren
                let now_charging = ctrl.charging_state.is_charging_or_full();
                if !ctrl.is_stabilizing && now_charging != ctrl.session_was_charging {
                    let seg_secs = (Local::now() - ctrl.session_start_time).num_seconds().max(0);
                    let batt_diff = ctrl.session_start_battery.abs_diff(ctrl.battery_percent);
                    if seg_secs >= 120 || batt_diff >= 5 {
                        let reason = if now_charging {
                            "Laden gestartet"
                        } else {
                            "Kabel getrennt"
                        };
                        segments_to_archive.push((ctrl.clone(), reason));
                        let now_local = Local::now();
                        ctrl.session_start_time = now_local;
                        ctrl.connected_since = now_local;
                        ctrl.session_playtime_secs = 0;
                        ctrl.session_start_battery = ctrl.battery_percent;
                        ctrl.peak_left_drift = 0.0;
                        ctrl.peak_right_drift = 0.0;
                        ctrl.hz_sum = ctrl.diagnostics.polling_hz as f64;
                        ctrl.hz_count = 1;
                        ctrl.history.clear();
                        ctrl.history.push_back(BatterySample {
                            timestamp: now_local,
                            elapsed_minutes: 0.0,
                            battery_percent: ctrl.battery_percent,
                            is_charging: now_charging,
                        });
                    }
                    ctrl.session_was_charging = now_charging;
                }

                {
                    let profile = get_or_create_profile(
                        &mut self.config.profiles,
                        &ctrl.id,
                        ctrl.kind,
                        ctrl.mac_address.as_deref(),
                    );
                    if ctrl.id == "SIM-DUALSENSE-2500MAH" && profile.installed_capacity_mah == 1560 {
                        profile.installed_capacity_mah = 2500;
                    }
                    // Gespeicherten eigenen Controller-Namen dauerhaft synchron halten
                    if !profile.custom_name.trim().is_empty() && ctrl.name != profile.custom_name {
                        ctrl.name = profile.custom_name.clone();
                    }

                    // Entlade-Prozentpunkte für exakte Ladezyklen-Berechnung aufsummieren
                    if !ctrl.is_stabilizing && ctrl.charging_state == ChargingState::Discharging {
                        if ctrl.last_battery_for_cycles > ctrl.battery_percent {
                            let drop = (ctrl.last_battery_for_cycles - ctrl.battery_percent) as u32;
                            // Plausibilitätsfilter: Sprung <= 20% (kein falscher Sensor-Reset)
                            if drop <= 20 {
                                profile.add_discharge_drop(drop);
                            }
                        }
                    }
                    ctrl.last_battery_for_cycles = ctrl.battery_percent;

                    // Entladerate über den ganzen Ladezyklus (alle Sitzungen seit der letzten Ladung).
                    // Innerhalb einer Sitzung ist sie verfälscht, weil sich der Akku in Pausen erholt.
                    let cycle_rate = if !ctrl.is_stabilizing
                        && ctrl.charging_state == ChargingState::Discharging
                    {
                        profile
                            .current_discharge_cycle(Some(&live_segment(ctrl)), false)
                            .and_then(|cycle| cycle.secs_per_pct())
                    } else {
                        None
                    };
                    self.eta_engine.set_cycle_rate(&ctrl.id, cycle_rate);
                    if let Some(rate) = cycle_rate {
                        // Dient nach der nächsten Ladung als Startprognose, bis wieder genug gemessen ist
                        profile.learned_secs_per_percent = rate;
                    }

                    self.eta_engine.update_controller(ctrl, profile);
                    profile.last_seen = Some(Local::now().format("%d.%m.%Y %H:%M").to_string());
                    profile.recalculate_battery_health();
                }

                // Eine schreibgeschützte Vorschau meldet nichts, sonst kämen Toasts doppelt
                if !self.read_only {
                    evaluate_notifications(ctrl, &self.config);
                }

                // CSV-Protokollierung bei Zustandsänderung ODER nach Ablauf von `poll_interval_secs`
                let periodic_due = !ctrl.is_stabilizing
                    && ctrl
                        .last_csv_log_at
                        .map(|t| now.duration_since(t) >= poll_interval)
                        .unwrap_or(true);

                if !ctrl.is_stabilizing
                    && (outcome.updated_ids.contains(&ctrl.id) || periodic_due)
                {
                    self.csv_logger.append_controller_state(ctrl);
                    ctrl.last_csv_log_at = Some(now);
                }
            }

            if !segments_to_archive.is_empty() {
                for (seg_ctrl, reason) in &segments_to_archive {
                    self.archive_controller_session(seg_ctrl, reason, false);
                }
                self.save_config();
            }
        }

        if now.duration_since(self.last_config_save) >= Duration::from_secs(60) {
            self.save_config();
        }
    }

    pub fn to_diagnostics_response(&self) -> ApiDiagnosticsResponse {
        let items = self
            .controllers
            .iter()
            .map(|c| ControllerDiagnosticsItemDto {
                id: c.id.clone(),
                diagnostics: DiagnosticsDto {
                    left_stick: c.diagnostics.left_stick,
                    right_stick: c.diagnostics.right_stick,
                    left_trigger: c.diagnostics.left_trigger,
                    right_trigger: c.diagnostics.right_trigger,
                    left_drift_pct: c.diagnostics.left_drift_pct,
                    right_drift_pct: c.diagnostics.right_drift_pct,
                    left_trail: c.diagnostics.left_trail.iter().copied().collect(),
                    right_trail: c.diagnostics.right_trail.iter().copied().collect(),
                    left_circle: c.diagnostics.left_circle.bins.clone(),
                    right_circle: c.diagnostics.right_circle.bins.clone(),
                    left_reach: c.diagnostics.left_circle.reach_stats().map(ReachDto::from),
                    right_reach: c.diagnostics.right_circle.reach_stats().map(ReachDto::from),
                    left_circle_coverage_pct: c.diagnostics.left_circle.coverage_pct(),
                    right_circle_coverage_pct: c.diagnostics.right_circle.coverage_pct(),
                    circle_samples: c.diagnostics.left_circle.samples
                        + c.diagnostics.right_circle.samples,
                    polling_hz: c.diagnostics.polling_hz,
                    latency_ms: c.diagnostics.latency_ms,
                    active_buttons: c.diagnostics.active_buttons.clone(),
                    pressed_buttons: c.diagnostics.pressed_buttons.clone(),
                    recommended_deadzone_pct: c.diagnostics.recommended_deadzone_pct(),
                    imu: ImuDto {
                        has_imu: c.diagnostics.imu.has_imu,
                        pitch_deg: c.diagnostics.imu.pitch_deg,
                        roll_deg: c.diagnostics.imu.roll_deg,
                        yaw_dps: c.diagnostics.imu.yaw_dps,
                        accel_g: c.diagnostics.imu.accel_g,
                        gyro_dps: c.diagnostics.imu.gyro_dps,
                    },
                },
            })
            .collect();
        ApiDiagnosticsResponse { items }
    }

    pub fn to_api_response(&mut self) -> ApiStateResponse {
        let mut dtos = Vec::with_capacity(self.controllers.len());
        for c in &self.controllers {
            let profile_opt = self
                .config
                .profiles
                .iter()
                .find(|p| p.controller_id == c.id);
            let installed_mah = profile_opt
                .map(|p| p.installed_capacity_mah)
                .unwrap_or_else(|| c.kind.stock_capacity_mah());
            let training_step = profile_opt
                .map(|p| p.training_phase.step_number())
                .unwrap_or(1);
            let training_phase_label = profile_opt
                .map(|p| p.training_phase.label().to_string())
                .unwrap_or_else(|| BatteryTrainingPhase::InitialDischarge.label().to_string());
            let training_progress_pct = profile_opt
                .map(|p| p.training_progress_percent())
                .unwrap_or(5);
            let observed_discharge_drop_pct = profile_opt
                .map(|p| p.observed_discharge_drop_pct)
                .unwrap_or(0);
            let cable_unplug_offset_pct = profile_opt
                .map(|p| p.cable_unplug_offset_pct)
                .unwrap_or(0);
            let learned_tail_reserve_secs = profile_opt
                .map(|p| p.learned_tail_reserve_secs)
                .unwrap_or(0);
            let training_cycles_completed = profile_opt
                .map(|p| p.training_cycles_completed)
                .unwrap_or(0);
            let mac_address = profile_opt
                .and_then(|p| p.mac_address.clone())
                .or_else(|| extract_mac_from_id(&c.id));
            let hardware_id = c.id.clone();
            let first_seen = profile_opt.and_then(|p| p.first_seen.clone());
            let last_seen = profile_opt.and_then(|p| p.last_seen.clone());
            let total_charge_cycles = profile_opt.map(|p| p.total_charge_cycles).unwrap_or(0);
            let battery_health_pct = profile_opt.map(|p| p.battery_health_pct).unwrap_or(100);
            let avg_session_hours = profile_opt.map(|p| (p.avg_session_hours() * 10.0).round() / 10.0).unwrap_or(0.0);
            let avg_discharge_rate = profile_opt.map(|p| (p.avg_discharge_rate() * 10.0).round() / 10.0).unwrap_or(0.0);
            let session_count = profile_opt.map(|p| p.sessions.len()).unwrap_or(0);
            let sessions = profile_opt.map(|p| p.sessions.clone()).unwrap_or_default();
            let live_discharge_rate = if c.charging_state == ChargingState::Discharging
                && c.session_playtime_secs >= 60
                && c.session_start_battery > c.battery_percent
            {
                let hrs = c.session_playtime_secs as f64 / 3600.0;
                let drop = (c.session_start_battery - c.battery_percent) as f64;
                ((drop / hrs) * 10.0).round() / 10.0
            } else {
                0.0
            };

            dtos.push(ControllerDto {
                id: c.id.clone(),
                name: c.name.clone(),
                kind_label: c.kind.label().to_string(),
                stock_capacity_mah: c.kind.stock_capacity_mah(),
                installed_capacity_mah: installed_mah,
                connection_badge: c.connection.badge_text().to_string(),
                battery_percent: c.battery_percent,
                is_exact_percent: c.is_exact_percent,
                charging_state: c.charging_state.label().to_string(),
                is_charging: c.charging_state != ChargingState::Discharging,
                is_stabilizing: c.is_stabilizing,
                warmup_remaining_secs: c.warmup_remaining_secs,
                session_playtime_secs: c.session_playtime_secs,
                eta_status: c.eta_status.clone(),
                eta_remaining_secs: c.eta_remaining_secs,
                mod_reserve_secs: c.mod_reserve_secs,
                training_step,
                training_phase_label,
                training_progress_pct,
                observed_discharge_drop_pct,
                cable_unplug_offset_pct,
                learned_tail_reserve_secs,
                training_cycles_completed,
                mac_address,
                hardware_id,
                first_seen,
                last_seen,
                total_charge_cycles,
                battery_health_pct,
                avg_session_hours,
                avg_discharge_rate,
                session_count,
                session_start_battery: c.session_start_battery,
                discharge_rate_pct_per_hour: live_discharge_rate,
                sessions,
                history: c
                    .history
                    .iter()
                    .map(|h| BatterySampleDto {
                        elapsed_minutes: h.elapsed_minutes,
                        battery_percent: h.battery_percent,
                        is_charging: h.is_charging,
                    })
                    .collect(),
                // Beim Entladen: laufender Zyklus inkl. dieser Sitzung.
                // Beim Laden: der zuletzt abgeschlossene Zyklus (wie lange hat der Akku gehalten?).
                discharge_cycle: {
                    let live = (c.charging_state == ChargingState::Discharging)
                        .then(|| live_segment(c));
                    profile_opt
                        .and_then(|p| p.current_discharge_cycle(live.as_ref(), true))
                        .map(|cycle| {
                            let all: std::collections::VecDeque<BatterySample> =
                                cycle.samples.iter().cloned().collect();
                            DischargeCycleDto {
                                completed: cycle.completed,
                                started_at: cycle.started_at.clone(),
                                start_battery_pct: cycle.start_battery_pct,
                                current_battery_pct: cycle.current_battery_pct,
                                runtime_secs: cycle.runtime_secs,
                                session_count: cycle.session_count,
                                dropped_pct: cycle.dropped_pct(),
                                secs_per_pct: cycle.secs_per_pct(),
                                samples: downsample_battery_samples(&all, 240)
                                    .into_iter()
                                    .map(|s| BatterySampleDto {
                                        elapsed_minutes: s.elapsed_minutes,
                                        battery_percent: s.battery_percent,
                                        is_charging: s.is_charging,
                                    })
                                    .collect(),
                            }
                        })
                },
                diagnostics: DiagnosticsDto {
                    left_stick: c.diagnostics.left_stick,
                    right_stick: c.diagnostics.right_stick,
                    left_trigger: c.diagnostics.left_trigger,
                    right_trigger: c.diagnostics.right_trigger,
                    left_drift_pct: c.diagnostics.left_drift_pct,
                    right_drift_pct: c.diagnostics.right_drift_pct,
                    left_trail: c.diagnostics.left_trail.iter().copied().collect(),
                    right_trail: c.diagnostics.right_trail.iter().copied().collect(),
                    left_circle: c.diagnostics.left_circle.bins.clone(),
                    right_circle: c.diagnostics.right_circle.bins.clone(),
                    left_reach: c.diagnostics.left_circle.reach_stats().map(ReachDto::from),
                    right_reach: c.diagnostics.right_circle.reach_stats().map(ReachDto::from),
                    left_circle_coverage_pct: c.diagnostics.left_circle.coverage_pct(),
                    right_circle_coverage_pct: c.diagnostics.right_circle.coverage_pct(),
                    circle_samples: c.diagnostics.left_circle.samples
                        + c.diagnostics.right_circle.samples,
                    polling_hz: c.diagnostics.polling_hz,
                    latency_ms: c.diagnostics.latency_ms,
                    active_buttons: c.diagnostics.active_buttons.clone(),
                    pressed_buttons: c.diagnostics.pressed_buttons.clone(),
                    recommended_deadzone_pct: c.diagnostics.recommended_deadzone_pct(),
                    imu: ImuDto {
                        has_imu: c.diagnostics.imu.has_imu,
                        pitch_deg: c.diagnostics.imu.pitch_deg,
                        roll_deg: c.diagnostics.imu.roll_deg,
                        yaw_dps: c.diagnostics.imu.yaw_dps,
                        accel_g: c.diagnostics.imu.accel_g,
                        gyro_dps: c.diagnostics.imu.gyro_dps,
                    },
                },
            });
        }

        let all_profiles: Vec<ControllerProfileDto> = self
            .config
            .profiles
            .iter()
            .map(|p| {
                let connected_ctrl = self.controllers.iter().find(|c| c.id == p.controller_id);
                ControllerProfileDto {
                    controller_id: p.controller_id.clone(),
                    custom_name: p.custom_name.clone(),
                    mac_address: p.mac_address.clone(),
                    hardware_model: p.hardware_model.clone().unwrap_or_else(|| "Gamepad".to_string()),
                    is_connected: connected_ctrl.is_some(),
                    battery_percent: connected_ctrl.map(|c| c.battery_percent),
                    is_charging: connected_ctrl
                        .map(|c| c.charging_state != ChargingState::Discharging)
                        .unwrap_or(false),
                    installed_capacity_mah: p.installed_capacity_mah,
                    stock_capacity_mah: p.stock_capacity_mah,
                    total_playtime_secs: p
                        .total_playtime_secs
                        .saturating_add(connected_ctrl.map(|c| c.session_playtime_secs).unwrap_or(0)),
                    total_charge_cycles: p.total_charge_cycles,
                    battery_health_pct: p.battery_health_pct,
                    avg_session_hours: (p.avg_session_hours() * 10.0).round() / 10.0,
                    avg_discharge_rate: (p.avg_discharge_rate() * 10.0).round() / 10.0,
                    first_seen: p.first_seen.clone().unwrap_or_default(),
                    last_seen: p.last_seen.clone().unwrap_or_default(),
                    session_count: p.sessions.len(),
                    sessions: p.sessions.clone(),
                    historical_samples: p
                        .historical_samples
                        .iter()
                        .map(|s| BatterySampleDto {
                            elapsed_minutes: s.elapsed_minutes,
                            battery_percent: s.battery_percent,
                            is_charging: s.is_charging,
                        })
                        .collect(),
                }
            })
            .collect();

        ApiStateResponse {
            controllers: dtos,
            all_profiles,
            config: AppConfigDto {
                poll_interval_secs: self.config.poll_interval_secs,
                notify_on_connect: self.config.notify_on_connect,
                notify_low_threshold: self.config.notify_low_threshold,
                notify_critical_threshold: self.config.notify_critical_threshold,
                notify_on_full: self.config.notify_on_full,
                autostart_minimized: self.config.autostart_minimized,
                enable_demo_controllers: self.config.enable_demo_controllers,
                csv_log_path: self.config.csv_log_path.clone(),
            },
            app_version: env!("CARGO_PKG_VERSION"),
            is_installed: crate::installer::is_installed(),
            installed_path: crate::installer::get_installed_exe_path()
                .to_string_lossy()
                .to_string(),
            csv_log_full_path: self.csv_logger.path().to_string(),
            recent_logs: self.csv_logger.recent_entries.iter().cloned().collect(),
        }
    }

    pub fn handle_action(&mut self, body: &Value) {
        let action = body
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or_default();

        match action {
            "set_demo" => {
                if let Some(enabled) = body.get("enabled").and_then(|v| v.as_bool()) {
                    self.config.enable_demo_controllers = enabled;
                    self.poll_hardware(true);
                    self.save_config();
                }
            }
            "force_scan" => {
                self.poll_hardware(true);
            }
            "minimize_to_tray" => {
                self.minimize_requested = true;
            }
            "install_app" | "uninstall_app" if self.sandbox => {}
            "install_app" => {
                match crate::installer::install_app(true) {
                    Ok(path) => {
                        self.config.autostart_minimized = true;
                        let _ = autostart::set_autostart_enabled(true);
                        self.save_config();
                        send_windows_toast(
                            "ControllerStats fest installiert",
                            &format!("Installiert nach: {}", path.display()),
                            "Autostart und Startmenü-Verknüpfung wurden eingerichtet.",
                        );
                    }
                    Err(e) => {
                        eprintln!("Fehler bei Installation: {e}");
                    }
                }
            }
            "uninstall_app" => {
                let _ = crate::installer::uninstall_app();
                self.config.autostart_minimized = false;
                self.save_config();
                send_windows_toast(
                    "ControllerStats deinstalliert",
                    "Autostart und Startmenü-Verknüpfungen wurden entfernt.",
                    "ControllerStats läuft nun wieder portabel.",
                );
            }
            "set_capacity" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let Some(mah) = body.get("capacity_mah").and_then(|v| v.as_u64()) else {
                    return;
                };
                if let Some(ctrl) = self.controllers.iter_mut().find(|c| c.id == id) {
                    let p = get_or_create_profile(
                        &mut self.config.profiles,
                        &ctrl.id,
                        ctrl.kind,
                        ctrl.mac_address.as_deref(),
                    );
                    p.installed_capacity_mah = mah as u32;
                    self.eta_engine.update_controller(ctrl, p);
                    self.csv_logger.append_controller_state(ctrl);
                    self.save_config();
                }
            }
            "start_battery_training" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(ctrl) = self.controllers.iter_mut().find(|c| c.id == id) {
                    let p = get_or_create_profile(
                        &mut self.config.profiles,
                        &ctrl.id,
                        ctrl.kind,
                        ctrl.mac_address.as_deref(),
                    );
                    p.training_phase = BatteryTrainingPhase::InitialDischarge;
                    p.observed_discharge_drop_pct = 0;
                    p.learned_tail_reserve_secs = 0;
                    p.learned_secs_per_percent = 234.0;
                    // Wenn der frisch getauschte Akku direkt nach dem Abziehen 80% oder 90% zeigt,
                    // automatisch den Kabel-Abzieh-Offset (+20% / +10%) vormerken
                    if ctrl.charging_state == ChargingState::Discharging
                        && (70..=90).contains(&ctrl.battery_percent)
                    {
                        p.cable_unplug_offset_pct = 100u8.saturating_sub(ctrl.battery_percent);
                    } else {
                        p.cable_unplug_offset_pct = 0;
                    }
                    self.eta_engine.reset_tracker(&ctrl.id);
                    self.eta_engine.update_controller(ctrl, p);
                    self.save_config();
                }
            }
            "toggle_unplug_offset" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(ctrl) = self.controllers.iter_mut().find(|c| c.id == id) {
                    let p = get_or_create_profile(
                        &mut self.config.profiles,
                        &ctrl.id,
                        ctrl.kind,
                        ctrl.mac_address.as_deref(),
                    );
                    if p.cable_unplug_offset_pct > 0 {
                        p.cable_unplug_offset_pct = 0;
                    } else {
                        let inferred = if (70..=90).contains(&ctrl.battery_percent) {
                            100u8.saturating_sub(ctrl.battery_percent)
                        } else {
                            20
                        };
                        p.cable_unplug_offset_pct = inferred;
                    }
                    self.eta_engine.update_controller(ctrl, p);
                    self.save_config();
                }
            }
            "mark_training_calibrated" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(ctrl) = self.controllers.iter_mut().find(|c| c.id == id) {
                    let p = get_or_create_profile(
                        &mut self.config.profiles,
                        &ctrl.id,
                        ctrl.kind,
                        ctrl.mac_address.as_deref(),
                    );
                    p.training_phase = BatteryTrainingPhase::Calibrated;
                    p.training_cycles_completed = p.training_cycles_completed.max(1);
                    self.eta_engine.update_controller(ctrl, p);
                    self.save_config();
                }
            }
            "update_config" => {
                if let Some(cfg_val) = body.get("config") {
                    if let Ok(new_cfg) = serde_json::from_value::<AppConfigDto>(cfg_val.clone()) {
                        if new_cfg.autostart_minimized != self.config.autostart_minimized {
                            if !self.sandbox {
                                let _ = autostart::set_autostart_enabled(new_cfg.autostart_minimized);
                            }
                        }
                        self.config.poll_interval_secs = new_cfg.poll_interval_secs.max(2);
                        self.config.notify_on_connect = new_cfg.notify_on_connect;
                        self.config.notify_low_threshold = new_cfg.notify_low_threshold;
                        self.config.notify_critical_threshold = new_cfg.notify_critical_threshold;
                        self.config.notify_on_full = new_cfg.notify_on_full;
                        self.config.autostart_minimized = new_cfg.autostart_minimized;
                        self.save_config();
                    }
                }
            }
            "test_toast" => {
                send_windows_toast(
                    "DualSense (2500 mAh Mod) verbunden",
                    "Akkustand: 80 % · ca. 8h 45m Restlaufzeit (+2h 50m Mod-Reserve)",
                    "ControllerStats überwacht deine Controller im Hintergrund.",
                );
            }
            "open_csv" => {
                let path = crate::paths::resolve_data_file(&self.config.csv_log_path);
                if path.exists() {
                    let path_str = path.to_string_lossy().to_string();
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", "", &path_str])
                        .spawn();
                }
            }
            "sim_drop_10" | "sim_set_10" | "sim_toggle_charge" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(ctrl) = self.controllers.iter_mut().find(|c| c.id == id) {
                    match action {
                        "sim_drop_10" => {
                            ctrl.battery_percent = ctrl.battery_percent.saturating_sub(10).max(5);
                            ctrl.charging_state = ChargingState::Discharging;
                            let elapsed_mins = (Local::now() - ctrl.connected_since)
                                .num_seconds()
                                .max(0) as f64
                                / 60.0
                                + ctrl.history.len() as f64 * 12.0;
                            ctrl.history.push_back(BatterySample {
                                timestamp: Local::now(),
                                elapsed_minutes: elapsed_mins,
                                battery_percent: ctrl.battery_percent,
                                is_charging: false,
                            });
                        }
                        "sim_set_10" => {
                            ctrl.battery_percent = 10;
                            ctrl.charging_state = ChargingState::Discharging;
                        }
                        "sim_toggle_charge" => {
                            ctrl.charging_state = match ctrl.charging_state {
                                ChargingState::Discharging => ChargingState::Charging,
                                _ => ChargingState::Discharging,
                            };
                        }
                        _ => {}
                    }
                    let p = get_or_create_profile(
                        &mut self.config.profiles,
                        &ctrl.id,
                        ctrl.kind,
                        ctrl.mac_address.as_deref(),
                    );
                    self.eta_engine.update_controller(ctrl, p);
                    evaluate_notifications(ctrl, &self.config);
                    self.csv_logger.append_controller_state(ctrl);
                    self.save_config();
                }
            }
            "test_rumble" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let left = body.get("left").and_then(|v| v.as_u64()).unwrap_or(75) as u8;
                let right = body.get("right").and_then(|v| v.as_u64()).unwrap_or(75) as u8;
                let duration_ms = body.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(600);

                let _ = self.poller.set_rumble(id, left, right);
                if duration_ms > 0 {
                    self.rumble_reset_at = Some((
                        id.to_string(),
                        Instant::now() + Duration::from_millis(duration_ms),
                    ));
                } else {
                    self.rumble_reset_at = None;
                }
            }
            "set_rumble" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let left = body.get("left").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let right = body.get("right").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                self.rumble_reset_at = None;
                let _ = self.poller.set_rumble(id, left, right);
            }
            "stop_rumble" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                self.rumble_reset_at = None;
                let _ = self.poller.set_rumble(id, 0, 0);
            }
            "set_trigger_effect" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let trigger = body
                    .get("trigger")
                    .and_then(|v| v.as_str())
                    .unwrap_or("both");
                let mode = body.get("mode").and_then(|v| v.as_str()).unwrap_or("off");
                let start_pos = body.get("start_pos").and_then(|v| v.as_u64()).unwrap_or(3) as u8;
                let force = body.get("force").and_then(|v| v.as_u64()).unwrap_or(7) as u8;
                let freq = body.get("freq").and_then(|v| v.as_u64()).unwrap_or(30) as u8;

                let _ = self
                    .poller
                    .set_trigger_effect(id, trigger, mode, start_pos, force, freq);
            }
            "reset_stick_test" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let stick = body.get("stick").and_then(|v| v.as_str()).unwrap_or("both");
                if let Some(c) = self.controllers.iter_mut().find(|c| c.id == id) {
                    if stick != "right" {
                        c.diagnostics.left_circle.reset();
                    }
                    if stick != "left" {
                        c.diagnostics.right_circle.reset();
                    }
                }
            }
            "reset_triggers" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let _ = self
                    .poller
                    .set_trigger_effect(id, "both", "off", 0, 0, 0);
            }
            "set_lightbar" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let red = body.get("red").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let green = body.get("green").and_then(|v| v.as_u64()).unwrap_or(114) as u8;
                let blue = body.get("blue").and_then(|v| v.as_u64()).unwrap_or(206) as u8;

                let _ = self.poller.set_lightbar(id, red, green, blue);
            }
            "rename_controller" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let Some(new_name) = body.get("custom_name").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(p) = self.config.profiles.iter_mut().find(|p| p.controller_id == id) {
                    p.custom_name = new_name.trim().to_string();
                    self.save_config();
                }
                if let Some(c) = self.controllers.iter_mut().find(|c| c.id == id) {
                    c.name = new_name.trim().to_string();
                }
            }
            "delete_controller_profile" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                self.config.profiles.retain(|p| p.controller_id != id);
                self.save_config();
            }
            "reset_controller_history" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(p) = self.config.profiles.iter_mut().find(|p| p.controller_id == id) {
                    p.sessions.clear();
                    p.historical_samples.clear();
                    p.total_charge_cycles = 0;
                    p.cumulative_discharge_pct = 0;
                    p.total_playtime_secs = 0;
                    p.battery_health_pct = 100;
                    self.save_config();
                }
            }
            "archive_active_session" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(idx) = self.controllers.iter().position(|c| c.id == id) {
                    let snapshot = self.controllers[idx].clone();
                    if self.archive_controller_session(&snapshot, "Manuell archiviert", true) {
                        let now_local = Local::now();
                        let c = &mut self.controllers[idx];
                        c.session_start_time = now_local;
                        c.connected_since = now_local;
                        c.session_playtime_secs = 0;
                        c.session_start_battery = c.battery_percent;
                        c.peak_left_drift = 0.0;
                        c.peak_right_drift = 0.0;
                        c.hz_sum = c.diagnostics.polling_hz as f64;
                        c.hz_count = 1;
                        c.history.clear();
                        c.history.push_back(BatterySample {
                            timestamp: now_local,
                            elapsed_minutes: 0.0,
                            battery_percent: c.battery_percent,
                            is_charging: c.charging_state.is_charging_or_full(),
                        });
                        self.save_config();
                    }
                }
            }
            "delete_session" => {
                let Some(id) = body.get("controller_id").and_then(|v| v.as_str()) else {
                    return;
                };
                let Some(session_id) = body.get("session_id").and_then(|v| v.as_str()) else {
                    return;
                };
                if let Some(p) = self.config.profiles.iter_mut().find(|p| p.controller_id == id) {
                    if let Some(pos) = p.sessions.iter().position(|s| s.session_id == session_id) {
                        let removed = p.sessions.remove(pos);
                        let removed_secs = (removed.duration_minutes * 60.0).round() as u64;
                        p.total_playtime_secs = p.total_playtime_secs.saturating_sub(removed_secs);
                        self.save_config();
                    }
                }
            }
            "clear_csv_logs" => {
                self.csv_logger.clear();
            }
            "reload_logs" => {
                self.csv_logger.reload();
            }
            "open_data_dir" => {
                let dir = crate::paths::ensure_data_dir();
                let _ = std::process::Command::new("explorer")
                    .arg(dir.to_string_lossy().to_string())
                    .spawn();
            }
            _ => {}
        }
    }
}

const DEMO_DUALSENSE_ID: &str = "SIM-DUALSENSE-2500MAH";
const DEMO_XBOX_ID: &str = "XBOX-SIM-A1:B2:C3:D4:E5:F6";

/// Sitzung mit Akku-Verlauf in 10-%-Stufen (so meldet der DualSense), `ago_min` = Ende vor x Minuten.
fn demo_session(
    id: &str,
    ago_min: i64,
    duration_min: i64,
    start_pct: u8,
    end_pct: u8,
    charging: bool,
    connection: &str,
    hz: f32,
    drift: (f32, f32),
) -> ControllerSessionRecord {
    let end = Local::now() - chrono::Duration::minutes(ago_min);
    let start = end - chrono::Duration::minutes(duration_min);
    let steps = (start_pct as i32 - end_pct as i32).unsigned_abs() / 10;
    let mut samples = Vec::new();
    for i in 0..=steps.max(1) {
        let frac = i as f64 / steps.max(1) as f64;
        let pct = if charging {
            (start_pct as f64 + (end_pct as f64 - start_pct as f64) * frac).round() as u8
        } else {
            (start_pct as f64 - (start_pct as f64 - end_pct as f64) * frac).round() as u8
        };
        let m = duration_min as f64 * frac;
        samples.push(BatterySample {
            timestamp: start + chrono::Duration::seconds((m * 60.0) as i64),
            elapsed_minutes: m,
            battery_percent: pct,
            is_charging: charging,
        });
    }
    let hrs = duration_min as f64 / 60.0;
    ControllerSessionRecord {
        session_id: format!("{id}-{}", start.timestamp_millis()),
        started_at: start.format("%d.%m.%Y %H:%M").to_string(),
        ended_at: end.format("%H:%M").to_string(),
        duration_minutes: duration_min as f64,
        start_battery_pct: start_pct,
        end_battery_pct: end_pct,
        discharge_rate_pct_per_hour: if charging || hrs <= 0.0 {
            0.0
        } else {
            (((start_pct as f64 - end_pct as f64) / hrs) * 10.0).round() / 10.0
        },
        connection_type: connection.to_string(),
        was_charging: charging,
        avg_polling_hz: hz,
        peak_left_drift_pct: drift.0,
        peak_right_drift_pct: drift.1,
        samples,
    }
}

fn demo_dualsense_profile() -> LearnedBatteryProfile {
    let id = DEMO_DUALSENSE_ID;
    let bt = "BT Classic (HID)";
    let mut p = LearnedBatteryProfile::new(id.to_string(), ControllerKind::DualSense);
    p.custom_name = "DualSense Midnight Black (2500 mAh Mod)".into();
    p.mac_address = Some("C8:7F:54:31:8A:99".into());
    p.installed_capacity_mah = 2500;
    p.learned_secs_per_percent = 274.0;
    p.learned_tail_reserve_secs = 7_800;
    p.training_phase = BatteryTrainingPhase::Calibrated;
    p.training_cycles_completed = 3;
    p.observed_discharge_drop_pct = 270;
    p.total_charge_cycles = 14;
    p.cumulative_discharge_pct = 1_400;
    // Neueste zuerst: heute 100 → 90, davor geladen, gestern zwei Spielsitzungen bis 15 %
    p.sessions = vec![
        demo_session(id, 180, 50, 100, 90, false, bt, 655.0, (1.2, 1.5)),
        demo_session(id, 300, 135, 15, 100, true, "USB-C", 250.0, (1.1, 1.4)),
        demo_session(id, 1_200, 230, 60, 15, false, bt, 648.0, (1.3, 1.6)),
        demo_session(id, 1_560, 215, 100, 60, false, bt, 661.0, (1.2, 1.5)),
        demo_session(id, 2_900, 150, 20, 100, true, "USB-C", 250.0, (1.0, 1.3)),
        demo_session(id, 3_300, 410, 100, 20, false, bt, 652.0, (1.4, 1.7)),
    ];
    p.total_playtime_secs = p
        .sessions
        .iter()
        .filter(|s| !s.was_charging)
        .map(|s| (s.duration_minutes * 60.0) as u64)
        .sum();
    p.first_seen = Some((Local::now() - chrono::Duration::days(41)).format("%d.%m.%Y %H:%M").to_string());
    p.recalculate_battery_health();
    p
}

fn demo_xbox_profile() -> LearnedBatteryProfile {
    let id = DEMO_XBOX_ID;
    let ble = "Bluetooth LE (GATT %)";
    let mut p = LearnedBatteryProfile::new(id.to_string(), ControllerKind::XboxWireless);
    p.custom_name = "Xbox Wireless Controller".into();
    p.mac_address = Some("A1:B2:C3:D4:E5:F6".into());
    p.sessions = vec![
        demo_session(id, 4_400, 95, 64, 55, false, ble, 125.0, (2.1, 0.9)),
        demo_session(id, 7_300, 160, 82, 64, false, ble, 125.0, (2.4, 1.0)),
    ];
    p.total_playtime_secs = 255 * 60;
    p.first_seen = Some((Local::now() - chrono::Duration::days(12)).format("%d.%m.%Y %H:%M").to_string());
    p
}

fn load_config() -> AppConfig {
    crate::paths::ensure_data_dir();
    // Alte Config (früher relativ zum Arbeitsverzeichnis) einmalig übernehmen
    crate::paths::migrate_legacy_file(crate::paths::CONFIG_FILE_NAME);

    let path = crate::paths::config_path();
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("Config {} nicht lesbar: {e}", path.display());
            }
            return AppConfig::default();
        }
    };

    match serde_json::from_str::<AppConfig>(&raw) {
        Ok(cfg) => cfg,
        Err(e) => {
            // Nicht still überschreiben: kaputte Datei beiseitelegen, damit Profile rettbar bleiben
            let moved = crate::paths::quarantine_corrupt_file(&path);
            eprintln!(
                "Config {} ungültig ({e}); gesichert als {:?}, starte mit Standardwerten",
                path.display(),
                moved
            );
            AppConfig::default()
        }
    }
}

fn extract_mac_from_id(id: &str) -> Option<String> {
    if let Some(idx) = id.find('-') {
        let candidate = &id[idx + 1..];
        if candidate.contains(':') && candidate.len() == 17 {
            return Some(candidate.to_string());
        }
    }
    None
}

fn downsample_battery_samples(
    history: &std::collections::VecDeque<BatterySample>,
    max_points: usize,
) -> Vec<BatterySample> {
    let n = history.len();
    if n <= max_points || max_points < 2 {
        return history.iter().cloned().collect();
    }
    let mut out = Vec::with_capacity(max_points);
    let step = (n - 1) as f64 / (max_points - 1) as f64;
    for i in 0..max_points {
        let idx = ((i as f64) * step).round() as usize;
        if let Some(sample) = history.get(idx.min(n - 1)) {
            out.push(sample.clone());
        }
    }
    out
}

fn get_or_create_profile<'a>(
    profiles: &'a mut Vec<LearnedBatteryProfile>,
    id: &str,
    kind: ControllerKind,
    explicit_mac: Option<&str>,
) -> &'a mut LearnedBatteryProfile {
    let mac_opt = explicit_mac
        .map(|s| s.to_uppercase())
        .or_else(|| extract_mac_from_id(id));

    // 1. Direkter Treffer über controller_id
    if let Some(pos) = profiles.iter().position(|p| p.controller_id == id) {
        let p = &mut profiles[pos];
        if p.mac_address.is_none() && mac_opt.is_some() {
            p.mac_address = mac_opt;
        }
        return p;
    }

    // 2. Nahtlose Zusammenführung über physische MAC-Adresse (z. B. USB-Fallback -> BT MAC oder XInput -> BLE MAC)
    if let Some(ref mac) = mac_opt {
        if let Some(pos) = profiles
            .iter()
            .position(|p| p.mac_address.as_deref().map(|m| m.eq_ignore_ascii_case(mac)).unwrap_or(false))
        {
            let p = &mut profiles[pos];
            // Auf die neue MAC-basierte ID aktualisieren, falls vorher nur eine Fallback-ID gespeichert war
            if p.controller_id.starts_with("XINPUT-SLOT-")
                || p.controller_id.contains("-USB-")
                || p.controller_id.starts_with("HID-")
            {
                p.controller_id = id.to_string();
            }
            return p;
        }
    }

    // 3. Neues Profil mit Werkskapazität anlegen
    let mut p = LearnedBatteryProfile::new(id.to_string(), kind);
    p.mac_address = mac_opt;
    profiles.push(p);
    profiles.last_mut().expect("Just pushed profile")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionKind, GamepadDiagnostics};
    use std::collections::VecDeque;

    #[test]
    fn profile_lookup_merges_by_mac_address() {
        let mut profiles = Vec::new();
        {
            let p = get_or_create_profile(
                &mut profiles,
                "XINPUT-SLOT-1",
                ControllerKind::XboxWireless,
                Some("AA:BB:CC:DD:EE:FF"),
            );
            p.custom_name = "Mein Elite Xbox".to_string();
            p.total_playtime_secs = 3600;
        }

        let merged = get_or_create_profile(
            &mut profiles,
            "XBOX-AA:BB:CC:DD:EE:FF",
            ControllerKind::XboxWireless,
            Some("AA:BB:CC:DD:EE:FF"),
        );
        assert_eq!(merged.custom_name, "Mein Elite Xbox");
        assert_eq!(merged.total_playtime_secs, 3600);
        assert_eq!(merged.controller_id, "XBOX-AA:BB:CC:DD:EE:FF");
        assert_eq!(profiles.len(), 1);
    }

    #[test]
    fn downsample_preserves_endpoints() {
        let mut q = VecDeque::new();
        let now = Local::now();
        for i in 0..120 {
            q.push_back(BatterySample {
                timestamp: now,
                elapsed_minutes: i as f64,
                battery_percent: (100 - (i / 2)) as u8,
                is_charging: false,
            });
        }
        let sampled = downsample_battery_samples(&q, 60);
        assert_eq!(sampled.len(), 60);
        assert_eq!(sampled.first().unwrap().elapsed_minutes, 0.0);
        assert_eq!(sampled.last().unwrap().elapsed_minutes, 119.0);
    }

    #[test]
    fn charge_cycles_accumulate_per_100_percent() {
        let mut profile =
            LearnedBatteryProfile::new("DUALSENSE-AA:BB:CC:DD:EE:FF".to_string(), ControllerKind::DualSense);
        profile.add_discharge_drop(40);
        assert_eq!(profile.total_charge_cycles, 0);
        profile.add_discharge_drop(60);
        assert_eq!(profile.total_charge_cycles, 1);
        profile.add_discharge_drop(120);
        assert_eq!(profile.total_charge_cycles, 2);
    }

    /// Zustand ohne Hardware-Abfrage, Registry-Zugriff, Config-Laden oder Migration.
    /// Das CSV-Log liegt in einem eigenen Temp-Ordner, der danach gelöscht wird.
    fn isolated_test_state(dir: &std::path::Path) -> SharedAppState {
        std::fs::create_dir_all(dir).expect("Temp-Ordner anlegen");
        let csv_path = dir.join("test_log.csv");
        let now = Instant::now();
        SharedAppState {
            config: AppConfig::default(),
            controllers: Vec::new(),
            poller: HardwarePoller::new(),
            eta_engine: EtaEngine::new(),
            csv_logger: CsvLogger::new(&csv_path.to_string_lossy()),
            last_poll: now,
            last_eta_eval: now,
            last_fast_ui_request: None,
            last_config_save: now,
            minimize_requested: false,
            rumble_reset_at: None,
            read_only: false,
            sandbox: false,
        }
    }

    #[test]
    fn archive_session_accumulates_playtime_and_records_samples() {
        let tmp = std::env::temp_dir().join(format!(
            "controllerstats-archive-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut state = isolated_test_state(&tmp);
        let now = Local::now();
        let start = now - chrono::Duration::minutes(45);
        let mut history = VecDeque::new();
        history.push_back(BatterySample {
            timestamp: start,
            elapsed_minutes: 0.0,
            battery_percent: 90,
            is_charging: false,
        });
        history.push_back(BatterySample {
            timestamp: now,
            elapsed_minutes: 45.0,
            battery_percent: 80,
            is_charging: false,
        });

        let ctrl = ControllerState {
            id: "DUALSENSE-11:22:33:44:55:66".to_string(),
            name: "Test DualSense".to_string(),
            kind: ControllerKind::DualSense,
            connection: ConnectionKind::BluetoothClassic,
            battery_percent: 80,
            is_exact_percent: true,
            charging_state: ChargingState::Discharging,
            connected_since: start,
            last_updated: now,
            session_playtime_secs: 45 * 60,
            is_stabilizing: false,
            warmup_remaining_secs: 0,
            eta_status: "ca. 6h 00m".to_string(),
            eta_remaining_secs: Some(21600),
            mod_reserve_secs: 0,
            time_spent_at_low_step_secs: 0,
            history,
            diagnostics: GamepadDiagnostics::default(),
            notified_connected: true,
            notified_low_20: false,
            notified_critical_10: false,
            notified_full: false,
            session_start_time: start,
            session_start_battery: 90,
            peak_left_drift: 1.3,
            peak_right_drift: 1.7,
            hz_sum: 250.0,
            hz_count: 1,
            mac_address: Some("11:22:33:44:55:66".to_string()),
            last_csv_log_at: None,
            last_battery_for_cycles: 80,
            session_was_charging: false,
        };

        assert!(state.archive_controller_session(&ctrl, "Getrennt", false));
        let prof = state
            .config
            .profiles
            .iter()
            .find(|p| p.controller_id == ctrl.id)
            .expect("Profile created");
        assert_eq!(prof.sessions.len(), 1);
        assert!(prof.total_playtime_secs >= 44 * 60);
        assert_eq!(prof.sessions[0].samples.len(), 2);
        assert_eq!(prof.sessions[0].start_battery_pct, 90);
        assert_eq!(prof.sessions[0].end_battery_pct, 80);

        // Das Archiv-Ereignis landet im Temp-Log, nicht im echten CSV des Nutzers
        let log = std::fs::read_to_string(tmp.join("test_log.csv")).expect("Temp-CSV lesbar");
        assert!(log.contains("Sitzung archiviert"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
