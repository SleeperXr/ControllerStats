use crate::models::{
    BatteryTrainingPhase, ChargingState, ControllerState, LearnedBatteryProfile,
};
use chrono::{DateTime, Duration, Local};
use std::collections::HashMap;

/// Ab dieser Anzeige-Stufe beginnt die "letzte Stufe" (bei Akku-Mods die Tail-Reserve).
const LOW_STEP_PCT: u8 = 10;

/// Interner Sitzungs-Tracker für einen einzelnen Controller.
#[derive(Debug, Clone, Default)]
struct SessionTracker {
    start_time: Option<DateTime<Local>>,
    start_level: Option<u8>,
    last_level: Option<u8>,
    low_step_entered_at: Option<DateTime<Local>>,
    live_secs_per_pct: Option<f64>,
    was_on_cable_100_at: Option<DateTime<Local>>,
    unplugged_at: Option<DateTime<Local>>,
    /// Ob die Messung an einer echten Stufen-Grenze verankert ist. Der erste Messpunkt liegt
    /// irgendwo innerhalb einer Stufe (DualSense meldet nur 10-%-Schritte); erst ab dem ersten
    /// beobachteten Abfall ist die Zeitbasis verlässlich.
    anchored: bool,
}

impl SessionTracker {
    fn restart_measurement(&mut self, now: DateTime<Local>, level: u8) {
        self.start_time = Some(now);
        self.start_level = Some(level);
        self.last_level = Some(level);
        self.live_secs_per_pct = None;
        self.anchored = false;
    }
}

/// Berechnet die Restlaufzeit (ETA) aus Live-Entladung + gelerntem Akku-Mod-Profil.
pub struct EtaEngine {
    trackers: HashMap<String, SessionTracker>,
    /// Über den ganzen Ladezyklus (alle Sitzungen seit der letzten Ladung) gemessene s/%.
    cycle_rates: HashMap<String, f64>,
}

impl Default for EtaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl EtaEngine {
    pub fn new() -> Self {
        Self {
            trackers: HashMap::new(),
            cycle_rates: HashMap::new(),
        }
    }

    pub fn reset_tracker(&mut self, controller_id: &str) {
        self.trackers.remove(controller_id);
    }

    /// Setzt (oder löscht) die über den aktuellen Ladezyklus gemessene Entladerate.
    /// Sie ist belastbarer als die Messung innerhalb einer Sitzung, weil sich der Akku in
    /// Spielpausen erholt und jede neue Sitzung wieder eine Stufe höher beginnt.
    pub fn set_cycle_rate(&mut self, controller_id: &str, secs_per_pct: Option<f64>) {
        match secs_per_pct {
            Some(rate) => {
                self.cycle_rates.insert(controller_id.to_string(), rate);
            }
            None => {
                self.cycle_rates.remove(controller_id);
            }
        }
    }

    /// Aktualisiert den ETA-Status eines Controllers und lernt bei Prozent-Sprüngen dazu.
    pub fn update_controller(
        &mut self,
        ctrl: &mut ControllerState,
        profile: &mut LearnedBatteryProfile,
    ) {
        self.update_controller_at(ctrl, profile, Local::now());
    }

    /// Wie `update_controller`, aber mit expliziter Uhrzeit (für Tests).
    ///
    /// Die Funktion darf beliebig oft aufgerufen werden (Poll alle 500 ms, Aktionen, UI-Thread):
    /// Gelernt wird nur, wenn tatsächlich eine Akku-Stufe gefallen ist.
    pub fn update_controller_at(
        &mut self,
        ctrl: &mut ControllerState,
        profile: &mut LearnedBatteryProfile,
        now: DateTime<Local>,
    ) {
        let tracker = self.trackers.entry(ctrl.id.clone()).or_default();

        // 0. Während der Stabilisierungsphase nach dem Einschalten Startwerte laufend auf den
        //    aktuellsten Sensorwert setzen, damit ein kurzes Einschalt-Flackern nichts verfälscht.
        if ctrl.is_stabilizing {
            tracker.restart_measurement(now, ctrl.battery_percent);
            tracker.low_step_entered_at = None;
            ctrl.eta_remaining_secs = None;
            ctrl.mod_reserve_secs = 0;
            ctrl.eta_status = format!(
                "Lese echten Akkuwert ein... ({}s)",
                ctrl.warmup_remaining_secs
            );
            return;
        }

        // 1. Prüfen, ob der Controller geladen wird oder voll ist
        match ctrl.charging_state {
            ChargingState::Charging => {
                tracker.start_time = None;
                tracker.start_level = None;
                tracker.last_level = Some(ctrl.battery_percent);
                tracker.low_step_entered_at = None;
                tracker.unplugged_at = None;
                tracker.anchored = false;
                if ctrl.battery_percent >= 95 {
                    tracker.was_on_cable_100_at = Some(now);
                }
                if profile.training_phase == BatteryTrainingPhase::TailReserveMeasurement
                    && profile.learned_tail_reserve_secs >= 180
                {
                    profile.training_phase = BatteryTrainingPhase::FullRechargePending;
                }
                ctrl.eta_remaining_secs = None;
                ctrl.mod_reserve_secs = 0;
                ctrl.eta_status = "Lädt auf...".to_string();
                return;
            }
            ChargingState::Full => {
                tracker.start_time = None;
                tracker.start_level = None;
                tracker.last_level = Some(100);
                tracker.low_step_entered_at = None;
                tracker.unplugged_at = None;
                tracker.anchored = false;
                tracker.was_on_cable_100_at = Some(now);
                if profile.training_phase == BatteryTrainingPhase::FullRechargePending
                    || (profile.training_phase == BatteryTrainingPhase::TailReserveMeasurement
                        && profile.learned_tail_reserve_secs >= 180)
                {
                    profile.training_phase = BatteryTrainingPhase::Calibrated;
                    profile.training_cycles_completed += 1;
                    profile.cable_unplug_offset_pct = 0;
                }
                ctrl.eta_remaining_secs = None;
                ctrl.mod_reserve_secs = 0;
                ctrl.eta_status = "Voll geladen (100 %)".to_string();
                return;
            }
            ChargingState::Error => {
                ctrl.eta_remaining_secs = None;
                ctrl.eta_status = "Ladefehler / USB-Port prüfen".to_string();
                return;
            }
            ChargingState::Discharging => {}
        }

        // 2. Initialisierung oder Reset falls zwischendurch geladen / Kabel gerade abgezogen wurde
        let is_first_reading = tracker.start_level.is_none();
        let was_recharged = tracker
            .last_level
            .map(|last| ctrl.battery_percent > last)
            .unwrap_or(false);

        if is_first_reading || was_recharged {
            tracker.restart_measurement(now, ctrl.battery_percent);
            if tracker.was_on_cable_100_at.is_some() {
                tracker.unplugged_at = Some(now);
            }
            if ctrl.battery_percent <= LOW_STEP_PCT {
                tracker.low_step_entered_at = Some(now);
            } else {
                tracker.low_step_entered_at = None;
            }
        }

        // 2b. Automatische Erkennung des "100% am Kabel -> 80% abgezogen" Sprungs:
        //     Springt der Wert innerhalb von 20s nach dem Abziehen von 100% auf 70..90%,
        //     ist das ein Kabel-Abzieh-Offset und KEINE Entladung.
        if let Some(unplugged_time) = tracker.unplugged_at {
            if (now - unplugged_time).num_seconds() <= 20 {
                if (70..=90).contains(&ctrl.battery_percent) {
                    profile.cable_unplug_offset_pct = 100u8.saturating_sub(ctrl.battery_percent);
                    tracker.restart_measurement(now, ctrl.battery_percent);
                }
            } else {
                tracker.unplugged_at = None;
                tracker.was_on_cable_100_at = None;
            }
        }

        // 3. Überwachung der letzten 10%-Stufe (wichtig für Akku-Umbauten)
        if ctrl.battery_percent <= LOW_STEP_PCT {
            if profile.training_phase == BatteryTrainingPhase::InitialDischarge {
                profile.training_phase = BatteryTrainingPhase::TailReserveMeasurement;
            }
            let entered = *tracker.low_step_entered_at.get_or_insert(now);
            let spent_secs = (now - entered).num_seconds().max(0) as u64;
            ctrl.time_spent_at_low_step_secs = spent_secs;

            // Hält der Controller länger auf <= 10% durch als bisher gemessen, Profil erweitern
            if spent_secs > profile.learned_tail_reserve_secs {
                profile.learned_tail_reserve_secs = spent_secs;
            }
        } else {
            tracker.low_step_entered_at = None;
            ctrl.time_spent_at_low_step_secs = 0;
        }

        // 4. Lernen – nur wenn in diesem Aufruf wirklich eine Stufe gefallen ist.
        //    (Früher lief der EMA bei jedem 500-ms-Poll, das Profil war nach ~5 s überschrieben.)
        if let Some(prev_lvl) = tracker.last_level {
            if prev_lvl > ctrl.battery_percent && tracker.unplugged_at.is_none() {
                let step_drop = (prev_lvl - ctrl.battery_percent) as u32;
                profile.observed_discharge_drop_pct =
                    profile.observed_discharge_drop_pct.saturating_add(step_drop);

                if !tracker.anchored {
                    // Erste Stufengrenze: Ab hier ist die Zeitbasis exakt, vorher unbekannt.
                    tracker.start_time = Some(now);
                    tracker.start_level = Some(ctrl.battery_percent);
                    tracker.anchored = true;
                } else if let (Some(start_time), Some(start_level)) =
                    (tracker.start_time, tracker.start_level)
                {
                    if start_level > ctrl.battery_percent {
                        let dropped_pct = (start_level - ctrl.battery_percent) as f64;
                        let elapsed_secs = (now - start_time).num_seconds().max(1) as f64;
                        let measured_secs_per_pct = elapsed_secs / dropped_pct;

                        // Plausibilitätsfilter (15 s/% = 25 Min ... 1200 s/% = 33 Std)
                        if (15.0..=1200.0).contains(&measured_secs_per_pct) {
                            tracker.live_secs_per_pct = Some(measured_secs_per_pct);
                            // Die Tail-Stufe (Abfall unter 10 %) verzerrt die Rate und
                            // wird separat gelernt (learned_tail_reserve_secs).
                            if prev_lvl > LOW_STEP_PCT {
                                profile.learned_secs_per_percent = profile
                                    .learned_secs_per_percent
                                    * 0.8
                                    + measured_secs_per_pct * 0.2;
                            }
                        }
                    }
                }
            }
        }

        tracker.last_level = Some(ctrl.battery_percent);

        // 5. Effektive Sekunden pro Prozent bestimmen (Live-Messung bevorzugt, sonst Profil-Prognose)
        let cycle_rate = self.cycle_rates.get(&ctrl.id).copied();
        let (secs_per_pct, mode_tag) = match (cycle_rate, tracker.live_secs_per_pct) {
            (Some(cycle), _) => (cycle, "Ladezyklus"),
            (None, Some(live)) => (live * 0.7 + profile.learned_secs_per_percent * 0.3, "Live"),
            (None, None) => (profile.learned_secs_per_percent, "Profil-Prognose"),
        };

        // 6. Restlaufzeit. Die normale letzte Stufe (10 % × s/%) steckt bereits in
        //    `battery_percent × s/%`; die Mod-Reserve ist nur die Zeit DARÜBER hinaus.
        //    (Früher wurde die gemessene Gesamtzeit auf der 10-%-Stufe zusätzlich addiert.)
        let extra_reserve = profile.effective_tail_reserve_secs(secs_per_pct);
        let pct_secs = (ctrl.battery_percent as f64 * secs_per_pct).max(0.0) as u64;

        let (total_remaining_secs, remaining_mod_reserve) =
            if ctrl.battery_percent > LOW_STEP_PCT {
                (pct_secs + extra_reserve, extra_reserve)
            } else {
                let spent = ctrl.time_spent_at_low_step_secs;
                let baseline_tail = (LOW_STEP_PCT as f64 * secs_per_pct) as u64;
                let baseline_left = pct_secs.min(baseline_tail.saturating_sub(spent));
                let extra_left = extra_reserve.saturating_sub(spent.saturating_sub(baseline_tail));
                (baseline_left + extra_left, extra_left)
            };

        ctrl.mod_reserve_secs = remaining_mod_reserve;
        ctrl.eta_remaining_secs = Some(total_remaining_secs);

        let eta_clock = now + Duration::seconds(total_remaining_secs as i64);
        let hours = total_remaining_secs / 3600;
        let minutes = (total_remaining_secs % 3600) / 60;

        if remaining_mod_reserve >= 300 {
            let res_h = remaining_mod_reserve / 3600;
            let res_m = (remaining_mod_reserve % 3600) / 60;
            ctrl.eta_status = format!(
                "ca. {}h {:02}m übrig (+{}h {:02}m Mod-Reserve · Leer ~{} Uhr [{}])",
                hours,
                minutes,
                res_h,
                res_m,
                eta_clock.format("%H:%M"),
                mode_tag
            );
        } else {
            ctrl.eta_status = format!(
                "ca. {}h {:02}m übrig (Leer um ~{} Uhr [{}])",
                hours,
                minutes,
                eta_clock.format("%H:%M"),
                mode_tag
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionKind, ControllerKind, GamepadDiagnostics};
    use std::collections::VecDeque;

    fn dummy_controller(pct: u8, state: ChargingState) -> ControllerState {
        let now = Local::now();
        ControllerState {
            id: "TEST-DS".to_string(),
            name: "Sony DualSense".to_string(),
            kind: ControllerKind::DualSense,
            connection: ConnectionKind::BluetoothClassic,
            battery_percent: pct,
            is_exact_percent: true,
            charging_state: state,
            connected_since: now,
            last_updated: now,
            session_playtime_secs: 0,
            is_stabilizing: false,
            warmup_remaining_secs: 0,
            eta_status: String::new(),
            eta_remaining_secs: None,
            mod_reserve_secs: 0,
            time_spent_at_low_step_secs: 0,
            history: VecDeque::new(),
            diagnostics: GamepadDiagnostics::default(),
            notified_connected: false,
            notified_low_20: false,
            notified_critical_10: false,
            notified_full: false,
            session_start_time: now,
            session_start_battery: pct,
            peak_left_drift: 0.0,
            peak_right_drift: 0.0,
            hz_sum: 250.0,
            hz_count: 1,
            mac_address: None,
            last_csv_log_at: None,
            last_battery_for_cycles: pct,
            session_was_charging: state.is_charging_or_full(),
        }
    }

    fn stock_profile() -> LearnedBatteryProfile {
        LearnedBatteryProfile::new("TEST-DS".to_string(), ControllerKind::DualSense)
    }

    #[test]
    fn larger_battery_setting_does_not_invent_reserve() {
        let mut engine = EtaEngine::new();
        let mut ctrl = dummy_controller(80, ChargingState::Discharging);
        let mut profile = stock_profile();

        engine.update_controller(&mut ctrl, &mut profile);
        let stock_eta = ctrl.eta_remaining_secs.expect("Stock ETA present");

        // Nur die mAh-Einstellung ändern: ohne Messung auf der 10-%-Stufe keine Zusatz-Reserve
        profile.installed_capacity_mah = 2600;
        engine.update_controller(&mut ctrl, &mut profile);
        assert_eq!(ctrl.mod_reserve_secs, 0);
        assert_eq!(ctrl.eta_remaining_secs, Some(stock_eta));
        assert!(!ctrl.eta_status.contains("Mod-Reserve"));

        // Erst eine echte Messung (1 h auf der letzten Stufe) ergibt eine Reserve
        profile.learned_tail_reserve_secs = 3600;
        engine.update_controller(&mut ctrl, &mut profile);
        assert_eq!(ctrl.mod_reserve_secs, 3600 - 2340);
    }

    #[test]
    fn test_charging_resets_eta() {
        let mut engine = EtaEngine::new();
        let mut ctrl = dummy_controller(50, ChargingState::Charging);
        let mut profile = stock_profile();

        engine.update_controller(&mut ctrl, &mut profile);
        assert_eq!(ctrl.eta_remaining_secs, None);
        assert_eq!(ctrl.eta_status, "Lädt auf...");
    }

    #[test]
    fn learning_happens_once_per_step_not_per_call() {
        let mut engine = EtaEngine::new();
        let mut profile = stock_profile();
        let t0 = Local::now();
        let mut ctrl = dummy_controller(80, ChargingState::Discharging);

        engine.update_controller_at(&mut ctrl, &mut profile, t0);

        // Erster Abfall: Position innerhalb der Stufe war unbekannt -> nur verankern, nicht lernen
        ctrl.battery_percent = 70;
        engine.update_controller_at(&mut ctrl, &mut profile, t0 + Duration::seconds(600));
        assert_eq!(profile.learned_secs_per_percent, 234.0);

        // Zweiter Abfall nach 2400 s für 10 % => 240 s/% gemessen, genau EIN EMA-Schritt
        ctrl.battery_percent = 60;
        let t_step = t0 + Duration::seconds(600 + 2400);
        engine.update_controller_at(&mut ctrl, &mut profile, t_step);
        let expected = 234.0 * 0.8 + 240.0 * 0.2;
        assert!((profile.learned_secs_per_percent - expected).abs() < 1e-9);

        // Viele weitere Polls ohne Stufenwechsel dürfen das Profil nicht weiter verschieben
        for i in 1..=100 {
            engine.update_controller_at(
                &mut ctrl,
                &mut profile,
                t_step + Duration::milliseconds(500 * i),
            );
        }
        assert!((profile.learned_secs_per_percent - expected).abs() < 1e-9);
        assert!(ctrl.eta_status.contains("[Live]"));
    }

    #[test]
    fn low_step_is_not_counted_twice() {
        let mut engine = EtaEngine::new();
        let mut profile = stock_profile();
        // Früher gemessen: 1 h Gesamtlaufzeit auf der 10-%-Stufe bis zur Abschaltung
        profile.learned_tail_reserve_secs = 3600;
        let mut ctrl = dummy_controller(10, ChargingState::Discharging);

        engine.update_controller_at(&mut ctrl, &mut profile, Local::now());

        // Erwartet: genau die gemessene Stunde (früher: 10 % × 234 s + 3600 s = 5940 s)
        assert_eq!(ctrl.eta_remaining_secs, Some(3600));
        assert_eq!(ctrl.mod_reserve_secs, 3600 - 2340);
    }

    #[test]
    fn cycle_rate_wins_over_default_profile() {
        let mut engine = EtaEngine::new();
        let mut profile = stock_profile();
        let mut ctrl = dummy_controller(20, ChargingState::Discharging);

        // Über 16 Sitzungen gemessen: 800 s pro Prozent
        engine.set_cycle_rate(&ctrl.id, Some(800.0));
        engine.update_controller_at(&mut ctrl, &mut profile, Local::now());
        assert_eq!(ctrl.eta_remaining_secs, Some(20 * 800));
        assert!(ctrl.eta_status.contains("[Ladezyklus]"));

        // Ohne Zyklus-Rate fällt die Engine auf die Profil-Prognose zurück
        engine.set_cycle_rate(&ctrl.id, None);
        engine.update_controller_at(&mut ctrl, &mut profile, Local::now());
        assert_eq!(ctrl.eta_remaining_secs, Some(20 * 234));
    }
}
