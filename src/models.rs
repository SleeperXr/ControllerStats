use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Art des erkannten Controllers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ControllerKind {
    DualSense,
    DualSenseEdge,
    DualShock4,
    XboxWireless,
    SwitchPro,
    GenericBluetooth,
}

impl ControllerKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::DualSense => "Sony DualSense",
            Self::DualSenseEdge => "Sony DualSense Edge",
            Self::DualShock4 => "Sony DualShock 4",
            Self::XboxWireless => "Xbox Wireless Controller",
            Self::SwitchPro => "Nintendo Switch Pro",
            Self::GenericBluetooth => "Bluetooth Gamepad",
        }
    }

    /// Standard-Akkukapazität ab Werk in mAh.
    pub fn stock_capacity_mah(&self) -> u32 {
        match self {
            Self::DualSense => 1560,
            Self::DualSenseEdge => 1050,
            Self::DualShock4 => 1000,
            Self::XboxWireless => 1400, // Play & Charge Kit / Standard NiMH Referenz
            Self::SwitchPro => 1300,
            Self::GenericBluetooth => 1200,
        }
    }
}

/// Verbindungsart des Controllers unter Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionKind {
    Usb,
    BluetoothClassic,
    BluetoothLE,
    XboxWirelessAdapter,
    Simulated,
}

impl ConnectionKind {
    pub fn badge_text(&self) -> &'static str {
        match self {
            Self::Usb => "USB-C / Kabel",
            Self::BluetoothClassic => "BT Classic (HID)",
            Self::BluetoothLE => "Bluetooth LE (GATT %)",
            Self::XboxWirelessAdapter => "XInput / Wireless",
            Self::Simulated => "Simuliert (Demo)",
        }
    }
}

/// Ladestatus des Akkus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChargingState {
    Discharging,
    Charging,
    Full,
    Error,
}

impl ChargingState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Discharging => "Entlädt",
            Self::Charging => "Lädt auf",
            Self::Full => "Voll geladen",
            Self::Error => "Ladefehler / Temperatur",
        }
    }

    pub fn is_charging_or_full(&self) -> bool {
        matches!(self, Self::Charging | Self::Full)
    }
}

/// Einzelner Datenpunkt für den Live-Entladegraphen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatterySample {
    pub timestamp: DateTime<Local>,
    pub elapsed_minutes: f64,
    pub battery_percent: u8,
    pub is_charging: bool,
}

/// Telemetriedaten des 6-Achsen-Bewegungssensors (Gyroskop + Beschleunigungssensor / IMU).
/// Vorhanden in Sony DualSense, DualSense Edge, DualShock 4 und Nintendo Switch Pro.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImuReading {
    pub has_imu: bool,
    /// Neigung nach vorn/hinten in Grad (-90.0° .. +90.0°)
    pub pitch_deg: f32,
    /// Neigung nach links/rechts in Grad (-180.0° .. +180.0°)
    pub roll_deg: f32,
    /// Gier-Drehgeschwindigkeit in Grad/Sekunde (°/s)
    pub yaw_dps: f32,
    /// Beschleunigungskräfte in G (X, Y, Z)
    pub accel_g: (f32, f32, f32),
    /// Winkelgeschwindigkeiten in Grad/Sekunde (X, Y, Z)
    pub gyro_dps: (f32, f32, f32),
}

/// Kreis-Test (Rundheit) eines Sticks: maximaler Radius je 1°-Winkelsegment.
/// Jedes empfangene HID-Paket fließt ein, nicht nur der zuletzt angezeigte Wert.
#[derive(Debug, Clone, Default)]
pub struct StickCircleCapture {
    /// 360 Segmente, 0.0 = noch nicht erreicht. Radius ist ungekappt (Ecken können > 1 sein).
    pub bins: Vec<f32>,
    pub samples: u64,
}

impl StickCircleCapture {
    pub const BINS: usize = 360;
    /// Nur Auslenkungen am Rand zählen für die Rundheit (Mitte/Weg dorthin ignorieren).
    const MIN_RADIUS: f32 = 0.5;

    pub fn add(&mut self, x: f32, y: f32) {
        let r = (x * x + y * y).sqrt();
        if r < Self::MIN_RADIUS {
            return;
        }
        if self.bins.len() != Self::BINS {
            self.bins = vec![0.0; Self::BINS];
        }
        let deg = y.atan2(x).to_degrees().rem_euclid(360.0);
        let idx = (deg as usize).min(Self::BINS - 1);
        if r > self.bins[idx] {
            self.bins[idx] = r;
        }
        self.samples += 1;
    }

    pub fn reset(&mut self) {
        self.bins.clear();
        self.samples = 0;
    }

    /// Anteil der Segmente, die bereits am Rand erreicht wurden (0..100 %).
    pub fn coverage_pct(&self) -> f32 {
        let filled = self.bins.iter().filter(|&&r| r > 0.0).count();
        filled as f32 * 100.0 / Self::BINS as f32
    }

    /// Erreicht der Stick in jeder Richtung den vollen Ausschlag?
    /// Überschießen (z. B. eckiges Gate, typisch bei TMR-/Hall-Modulen) gilt NICHT als Fehler,
    /// nur Unterschreiten des Idealkreises. `None`, solange weniger als 10 % abgefahren sind.
    pub fn reach_stats(&self) -> Option<ReachStats> {
        let n = self.bins.len();
        let filled = self.bins.iter().filter(|&&r| r > 0.0).count();
        if n != Self::BINS || filled < 36 {
            return None;
        }
        // Mittleres Defizit: wie weit fehlt der Ausschlag im Schnitt (nur Unterschreitung)
        let deficit_sum: f32 = self
            .bins
            .iter()
            .filter(|&&r| r > 0.0)
            .map(|&r| (1.0 - r).max(0.0))
            .sum();
        // Schwächste Richtung: über ±2° geglättet, damit ein einzelnes kaum berührtes
        // Segment nicht als Defekt erscheint. Überschuss wird auf 1.0 gekappt.
        let mut min_reach = f32::MAX;
        let mut min_deg = 0u16;
        for i in 0..n {
            if self.bins[i] <= 0.0 {
                continue;
            }
            let (mut sum, mut cnt) = (0.0f32, 0u32);
            for d in -2i32..=2 {
                let r = self.bins[(i as i32 + d).rem_euclid(n as i32) as usize];
                if r > 0.0 {
                    sum += r.min(1.0);
                    cnt += 1;
                }
            }
            let avg = sum / cnt as f32;
            if avg < min_reach {
                min_reach = avg;
                min_deg = i as u16;
            }
        }
        let max_reach = self.bins.iter().copied().fold(0.0f32, f32::max);
        Some(ReachStats {
            avg_deficit_pct: deficit_sum / filled as f32 * 100.0,
            min_reach_pct: min_reach * 100.0,
            min_reach_deg: min_deg,
            max_reach_pct: max_reach * 100.0,
        })
    }
}

/// Ergebnis des Kreis-Tests (siehe `StickCircleCapture::reach_stats`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReachStats {
    /// Mittleres Ausschlag-Defizit über alle erreichten Richtungen (0 = überall voll)
    pub avg_deficit_pct: f32,
    /// Ausschlag in der schwächsten Richtung (100 = voll)
    pub min_reach_pct: f32,
    /// Winkel der schwächsten Richtung (0° = rechts, 90° = unten, wie die HID-Achsen)
    pub min_reach_deg: u16,
    /// Größter Ausschlag (über 100 = Überschuss, z. B. in den Ecken)
    pub max_reach_pct: f32,
}

/// Echtzeit-Diagnosedaten für Analog-Sticks, Trigger und Polling-Rate.
#[derive(Debug, Clone, Default)]
pub struct GamepadDiagnostics {
    /// Linker Stick X/Y normiert auf [-1.0, 1.0]
    pub left_stick: (f32, f32),
    /// Rechter Stick X/Y normiert auf [-1.0, 1.0]
    pub right_stick: (f32, f32),
    /// Linker und rechter Trigger normiert auf [0.0, 1.0]
    pub left_trigger: f32,
    pub right_trigger: f32,
    /// Radiale Ruhe-Abweichung vom Zentrum in Prozent (0.0 - 100.0)
    pub left_drift_pct: f32,
    pub right_drift_pct: f32,
    /// Historische Spur der Stick-Positionen für das Diagnose-Radar
    pub left_trail: VecDeque<(f32, f32)>,
    pub right_trail: VecDeque<(f32, f32)>,
    /// Gemessene Polling-Rate in Hz und Intervall in ms
    pub polling_hz: f32,
    pub latency_ms: f32,
    /// Aktive gedrückte Tasten (Kurzbeschreibung)
    pub active_buttons: String,
    /// Liste aller aktuell gedrückten Tasten-IDs (z. B. ["A", "LB", "DPAD_UP"])
    pub pressed_buttons: Vec<String>,
    /// 6-Achsen-Bewegungssensor Telemetrie (Gyroskop + Beschleunigungsmesser)
    pub imu: ImuReading,
    /// Kreis-Test je Stick
    pub left_circle: StickCircleCapture,
    pub right_circle: StickCircleCapture,
}

impl GamepadDiagnostics {
    /// Zwischenwerte (alle HID-Pakete seit dem letzten Tick) in den Kreis-Test übernehmen.
    pub fn capture_circle_samples(&mut self, samples: &[[f32; 4]]) {
        for s in samples {
            self.left_circle
                .add(s[0].clamp(-1.0, 1.0), s[1].clamp(-1.0, 1.0));
            self.right_circle
                .add(s[2].clamp(-1.0, 1.0), s[3].clamp(-1.0, 1.0));
        }
    }

    pub fn update_sticks(&mut self, lx: f32, ly: f32, rx: f32, ry: f32) {
        let clamped_l = (lx.clamp(-1.0, 1.0), ly.clamp(-1.0, 1.0));
        let clamped_r = (rx.clamp(-1.0, 1.0), ry.clamp(-1.0, 1.0));
        self.left_circle.add(clamped_l.0, clamped_l.1);
        self.right_circle.add(clamped_r.0, clamped_r.1);

        self.left_stick = clamped_l;
        self.right_stick = clamped_r;

        self.left_drift_pct = (clamped_l.0 * clamped_l.0 + clamped_l.1 * clamped_l.1)
            .sqrt()
            .min(1.0)
            * 100.0;
        self.right_drift_pct = (clamped_r.0 * clamped_r.0 + clamped_r.1 * clamped_r.1)
            .sqrt()
            .min(1.0)
            * 100.0;

        let should_push_l = self
            .left_trail
            .back()
            .map(|&(px, py)| {
                let dx = clamped_l.0 - px;
                let dy = clamped_l.1 - py;
                (dx * dx + dy * dy) >= 0.00005
            })
            .unwrap_or(true);
        if should_push_l {
            self.left_trail.push_back(clamped_l);
            if self.left_trail.len() > 96 {
                self.left_trail.pop_front();
            }
        }

        let should_push_r = self
            .right_trail
            .back()
            .map(|&(px, py)| {
                let dx = clamped_r.0 - px;
                let dy = clamped_r.1 - py;
                (dx * dx + dy * dy) >= 0.00005
            })
            .unwrap_or(true);
        if should_push_r {
            self.right_trail.push_back(clamped_r);
            if self.right_trail.len() > 96 {
                self.right_trail.pop_front();
            }
        }
    }

    /// Empfohlene In-Game-Deadzone basierend auf der aktuellen Ruhe-Abweichung.
    pub fn recommended_deadzone_pct(&self) -> f32 {
        let max_drift = self.left_drift_pct.max(self.right_drift_pct);
        if max_drift < 15.0 {
            (max_drift + 2.0).clamp(3.0, 20.0)
        } else {
            8.0
        }
    }
}

/// Trainingsphase für frisch gewechselte Controller-Akkus (z. B. PAXO 2600 mAh).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BatteryTrainingPhase {
    /// Phase 1/3: Erste Entlade-Kurve messen (100% / 80% -> 10%).
    #[default]
    InitialDischarge,
    /// Phase 2/3: Auf der letzten 10%-Stufe angekommen -> bis zur Abschaltung laufen lassen, um Reserve zu stoppen.
    TailReserveMeasurement,
    /// Phase 3/3: Tiefentladung abgeschlossen -> einmal am Stück auf 100% vollladen zur PMIC-Synchronisation.
    FullRechargePending,
    /// Akku-Training abgeschlossen (Volle Kalibrierungs-Genauigkeit).
    Calibrated,
}

impl BatteryTrainingPhase {
    pub fn step_number(&self) -> u8 {
        match self {
            Self::InitialDischarge => 1,
            Self::TailReserveMeasurement => 2,
            Self::FullRechargePending => 3,
            Self::Calibrated => 4,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::InitialDischarge => "Phase 1/3: Entlade-Kennlinie einlernen (bis 10 % spielen)",
            Self::TailReserveMeasurement => {
                "Phase 2/3: 10-%-Reserve stoppen (bis Abschaltung anlassen!)"
            }
            Self::FullRechargePending => "Phase 3/3: Einmal komplett vollladen (PMIC-Sync)",
            Self::Calibrated => "Akku vollständig angelernt & kalibriert",
        }
    }
}

fn default_battery_health() -> u8 {
    100
}

/// Aufgezeichnete Spiel- oder Ladesitzung eines Controllers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControllerSessionRecord {
    pub session_id: String,
    pub started_at: String,
    pub ended_at: String,
    pub duration_minutes: f64,
    pub start_battery_pct: u8,
    pub end_battery_pct: u8,
    pub discharge_rate_pct_per_hour: f64,
    pub connection_type: String,
    pub was_charging: bool,
    pub avg_polling_hz: f32,
    pub peak_left_drift_pct: f32,
    pub peak_right_drift_pct: f32,
    /// Aufgezeichneter Akku-Verlauf dieser Sitzung für die historische Kurvenansicht.
    #[serde(default)]
    pub samples: Vec<BatterySample>,
}

/// Persistentes Lern-Profil für einen Controller (insb. für Akku-Mods wie 2600 mAh PAXO DualSense).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearnedBatteryProfile {
    pub controller_id: String,
    pub custom_name: String,
    /// Eingebaute Akkukapazität in mAh (z. B. 1560 Original oder 2600 PAXO Mod).
    pub installed_capacity_mah: u32,
    /// Serienmäßige Akkukapazität des Controllers in mAh.
    pub stock_capacity_mah: u32,
    /// Gelernte durchschnittliche Sekunden pro 1% Akkuverlust (100% -> 10%).
    pub learned_secs_per_percent: f64,
    /// Gemessene Extra-Laufzeit auf der letzten 10%-Stufe in Sekunden (Akku-Mod Tail-Reserve).
    pub learned_tail_reserve_secs: u64,
    /// Gesamte aufgezeichnete Spielzeit mit diesem Controller in Sekunden.
    pub total_playtime_secs: u64,
    /// Aktuelle Trainings-Phase nach einem Akku-Wechsel.
    #[serde(default)]
    pub training_phase: BatteryTrainingPhase,
    /// Bisher im Training beobachteter %-Abfall (Ziel für Schritt 1: >= 30%).
    #[serde(default)]
    pub observed_discharge_drop_pct: u32,
    /// Kompensierter Spannungs-Sprung beim Abziehen des Ladekabels (z. B. 20% bei 100% -> 80%).
    #[serde(default)]
    pub cable_unplug_offset_pct: u8,
    /// Anzahl abgeschlossener Voll-Kalibrierungszyklen.
    #[serde(default)]
    pub training_cycles_completed: u32,
    /// Eindeutige Hardware-MAC-Adresse (z. B. "C8:7F:54:31:8A:99")
    #[serde(default)]
    pub mac_address: Option<String>,
    /// Seriennummer falls vom HID-Treiber gemeldet
    #[serde(default)]
    pub serial_number: Option<String>,
    /// Hardware-Modellbezeichnung (z. B. "Sony DualSense (CFI-ZCT1W)")
    #[serde(default)]
    pub hardware_model: Option<String>,
    /// Datum der Erstregistrierung
    #[serde(default)]
    pub first_seen: Option<String>,
    /// Zuletzt aktiv gesehen
    #[serde(default)]
    pub last_seen: Option<String>,
    /// Gemessene Ladezyklen (Vollzyklus-Äquivalente)
    #[serde(default)]
    pub total_charge_cycles: u32,
    /// Kumulierte entladene Prozentpunkte zur exakten Berechnung der Vollzyklus-Äquivalente (100% = 1 Zyklus)
    #[serde(default)]
    pub cumulative_discharge_pct: u32,
    /// Berechnete Akku-Gesundheit in Prozent (100% = Neuwertig)
    #[serde(default = "default_battery_health")]
    pub battery_health_pct: u8,
    /// Chronologische Liste vergangener Sitzungen
    #[serde(default)]
    pub sessions: Vec<ControllerSessionRecord>,
    /// Historische Entladepunkte für Vergleiche im Graphen
    #[serde(default)]
    pub historical_samples: Vec<BatterySample>,
}

impl LearnedBatteryProfile {
    pub fn new(controller_id: String, kind: ControllerKind) -> Self {
        let stock = kind.stock_capacity_mah();
        Self {
            controller_id,
            custom_name: kind.label().to_string(),
            installed_capacity_mah: stock,
            stock_capacity_mah: stock,
            // Realistischer Startwert: ~6.5h (23400s) für 100%, also 234s pro 1%
            learned_secs_per_percent: 234.0,
            learned_tail_reserve_secs: 0,
            total_playtime_secs: 0,
            training_phase: BatteryTrainingPhase::InitialDischarge,
            observed_discharge_drop_pct: 0,
            cable_unplug_offset_pct: 0,
            training_cycles_completed: 0,
            mac_address: None,
            serial_number: None,
            hardware_model: Some(kind.label().to_string()),
            first_seen: Some(chrono::Local::now().format("%d.%m.%Y %H:%M").to_string()),
            last_seen: Some(chrono::Local::now().format("%d.%m.%Y %H:%M").to_string()),
            total_charge_cycles: 0,
            cumulative_discharge_pct: 0,
            battery_health_pct: 100,
            sessions: Vec::new(),
            historical_samples: Vec::new(),
        }
    }

    pub fn record_session(&mut self, session: ControllerSessionRecord) {
        self.sessions.insert(0, session);
        if self.sessions.len() > 100 {
            self.sessions.truncate(100);
        }
    }

    /// Fasst den aktuellen Entlade-Zyklus zusammen: alle Sitzungen seit der letzten Ladung
    /// plus (falls verbunden) die laufende Sitzung.
    ///
    /// Eine Ladung gilt als erkannt, wenn eine Sitzung als Lade-Sitzung archiviert wurde oder
    /// eine neuere Sitzung deutlich höher startet, als die ältere geendet hat (geladen, während
    /// die App nicht lief). Kleine Sprünge nach oben (+10 %) sind normale Spannungserholung
    /// in Spielpausen und gehören zum selben Zyklus.
    pub fn current_discharge_cycle(
        &self,
        live: Option<&LiveSegment<'_>>,
        include_samples: bool,
    ) -> Option<DischargeCycle> {
        // `sessions` ist neueste zuerst gespeichert. Ohne laufende Entlade-Sitzung (Controller lädt
        // oder ist offline) wird der letzte abgeschlossene Zyklus gesucht: führende Lade-Sitzungen
        // werden dafür übersprungen.
        let mut included: Vec<&ControllerSessionRecord> = Vec::new();
        let mut newer_start = live.map(|l| l.start_battery_pct);
        let mut skipping_charge = live.is_none();
        for s in &self.sessions {
            if s.was_charging {
                if skipping_charge {
                    continue;
                }
                break;
            }
            skipping_charge = false;
            if let Some(ns) = newer_start {
                if ns > s.end_battery_pct.saturating_add(CHARGE_GAP_PCT) {
                    break;
                }
            }
            included.push(s);
            newer_start = Some(s.start_battery_pct);
        }

        if included.is_empty() && live.is_none() {
            return None;
        }
        included.reverse(); // chronologisch: älteste zuerst

        // Zeitlich geordnete Segmente: archivierte Sitzungen + ggf. laufende Sitzung.
        // Punkte: (Minuten seit Segmentstart, Akku-%, Zeitstempel)
        struct Seg {
            started_at: Option<String>,
            dur_min: f64,
            points: Vec<(f64, u8, DateTime<Local>)>,
        }
        let mut segs: Vec<Seg> = included
            .iter()
            .map(|s| {
                let dur = s.duration_minutes.max(0.0);
                let mut points: Vec<_> = s
                    .samples
                    .iter()
                    .map(|p| (p.elapsed_minutes.clamp(0.0, dur), p.battery_percent, p.timestamp))
                    .collect();
                if points.is_empty() {
                    let now = Local::now();
                    points = vec![(0.0, s.start_battery_pct, now), (dur, s.end_battery_pct, now)];
                }
                Seg {
                    started_at: Some(s.started_at.clone()),
                    dur_min: dur,
                    points,
                }
            })
            .collect();
        if let Some(l) = live {
            let dur = l.runtime_secs as f64 / 60.0;
            let mut points: Vec<_> = l
                .history
                .iter()
                .map(|p| (p.elapsed_minutes.clamp(0.0, dur), p.battery_percent, p.timestamp))
                .collect();
            if points.is_empty() {
                points.push((0.0, l.start_battery_pct, Local::now()));
            }
            // Endpunkt immer auf "jetzt" legen, damit die Kurve bis zur aktuellen Laufzeit reicht
            points.push((dur, l.current_battery_pct, Local::now()));
            segs.push(Seg {
                started_at: None,
                dur_min: dur,
                points,
            });
        }

        // Ladungen auch IM Verlauf erkennen (z. B. Xbox mit Akkupack oder Ladestation:
        // 5 % -> 100 %, ohne dass eine Lade-Sitzung archiviert wurde). Der Zyklus beginnt
        // am letzten solchen Sprung nach oben.
        let mut cut: Option<(usize, usize)> = None;
        let mut prev: Option<u8> = None;
        for (si, seg) in segs.iter().enumerate() {
            for (pi, &(_, pct, _)) in seg.points.iter().enumerate() {
                if let Some(p) = prev {
                    if pct > p.saturating_add(CHARGE_GAP_PCT) {
                        cut = Some((si, pi));
                    }
                }
                prev = Some(pct);
            }
        }
        if let Some((si, pi)) = cut {
            segs.drain(..si);
            let seg = &mut segs[0];
            let (t0, _, ts) = seg.points[pi];
            seg.points.drain(..pi);
            for p in &mut seg.points {
                p.0 = (p.0 - t0).max(0.0);
            }
            seg.dur_min = (seg.dur_min - t0).max(0.0);
            if pi > 0 && seg.started_at.is_some() {
                seg.started_at = Some(ts.format("%d.%m.%Y %H:%M").to_string());
            }
        }

        let first = segs.first()?;
        let last = segs.last()?;
        let start_battery_pct = first.points.first()?.1;
        let current_battery_pct = last.points.last()?.1;
        let started_at = first.started_at.clone();
        let runtime_secs = segs.iter().map(|s| (s.dur_min * 60.0).round() as u64).sum();

        let mut samples = Vec::new();
        if include_samples {
            let mut offset_min = 0.0f64;
            for seg in &segs {
                for &(el, pct, ts) in &seg.points {
                    samples.push(BatterySample {
                        timestamp: ts,
                        elapsed_minutes: offset_min + el,
                        battery_percent: pct,
                        is_charging: false,
                    });
                }
                offset_min += seg.dur_min;
            }
        }

        Some(DischargeCycle {
            completed: live.is_none(),
            started_at,
            start_battery_pct,
            current_battery_pct,
            runtime_secs,
            session_count: segs.len(),
            samples,
        })
    }

    /// Aktualisiert Ladezyklen-Äquivalente bei beobachtetem Entlade-Abfall (100 % = 1 Zyklus).
    pub fn add_discharge_drop(&mut self, drop_pct: u32) {
        if drop_pct == 0 {
            return;
        }
        self.cumulative_discharge_pct = self.cumulative_discharge_pct.saturating_add(drop_pct);
        let computed_cycles = self.cumulative_discharge_pct / 100;
        if computed_cycles > self.total_charge_cycles {
            self.total_charge_cycles = computed_cycles;
        }
    }

    /// Schätzt den Akku-Gesundheitszustand (Wear-Level) realistisch anhand gemessener Entladerate
    /// im Verhältnis zur erwarteten Kapazität (erst ab >= 30 % beobachtetem Abfall).
    pub fn recalculate_battery_health(&mut self) {
        if self.observed_discharge_drop_pct < 30 && self.training_cycles_completed == 0 {
            return;
        }
        // Erwartete Referenz: ~234 s/% bei Werksakku (skaliert mit Mod-Kapazität)
        let ratio = (self.installed_capacity_mah as f64 / self.stock_capacity_mah.max(500) as f64)
            .max(0.5);
        let expected_total_secs = 23_400.0 * ratio;
        let measured_total_secs =
            self.learned_secs_per_percent * 100.0 + self.effective_tail_reserve_secs(self.learned_secs_per_percent) as f64;
        if expected_total_secs > 0.0 && measured_total_secs > 0.0 {
            let health = ((measured_total_secs / expected_total_secs) * 100.0)
                .round()
                .clamp(50.0, 100.0) as u8;
            self.battery_health_pct = health;
        }
    }

    pub fn avg_session_hours(&self) -> f64 {
        if self.sessions.is_empty() {
            return 0.0;
        }
        let total_mins: f64 = self.sessions.iter().map(|s| s.duration_minutes).sum();
        (total_mins / self.sessions.len() as f64) / 60.0
    }

    pub fn avg_discharge_rate(&self) -> f64 {
        let discharging: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| !s.was_charging && s.duration_minutes >= 5.0)
            .collect();
        if discharging.is_empty() {
            return 0.0;
        }
        let sum: f64 = discharging.iter().map(|s| s.discharge_rate_pct_per_hour).sum();
        sum / discharging.len() as f64
    }

    /// Berechnet den Trainings-Fortschritt in Prozent (0..100%).
    pub fn training_progress_percent(&self) -> u8 {
        match self.training_phase {
            BatteryTrainingPhase::InitialDischarge => {
                // Schritt 1 liefert 0..45 % Fortschritt (je nach bereits gemessenem %-Abfall)
                let drop_progress = (self.observed_discharge_drop_pct.min(60) * 45) / 60;
                (drop_progress as u8).max(5)
            }
            BatteryTrainingPhase::TailReserveMeasurement => {
                // Schritt 2 liefert 50..80 % Fortschritt während auf <= 10% gemessen wird
                let tail_mins = (self.learned_tail_reserve_secs / 60).min(120);
                50 + ((tail_mins * 30) / 120) as u8
            }
            BatteryTrainingPhase::FullRechargePending => 85,
            BatteryTrainingPhase::Calibrated => 100,
        }
    }

    /// Zusätzliche Reserve (Sekunden) auf der letzten 10-%-Stufe, ÜBER die normale Stufe
    /// (10 % × s/%) hinaus – ausschließlich aus der echten Messung `learned_tail_reserve_secs`.
    ///
    /// Eine aus dem mAh-Verhältnis hochgerechnete Reserve gibt es bewusst nicht mehr: Die
    /// Akku-Anzeige des Controllers skaliert bei einem größeren Akku mit, die größere Zelle
    /// steckt also bereits in den gemessenen s/%. (Real: DualSense mit 2600 mAh war bei
    /// Anzeige 5 % nach ~25 Min leer, die Hochrechnung versprach dort noch +2 Std. 49 Min.)
    pub fn effective_tail_reserve_secs(&self, current_secs_per_pct: f64) -> u64 {
        let normal_low_step_secs = (current_secs_per_pct * 10.0) as u64;
        self.learned_tail_reserve_secs
            .saturating_sub(normal_low_step_secs)
    }
}

/// Verbindungs-Aufwärmzeit in Sekunden, um nach dem Einschalten auf den echten,
/// stabilisierten ADC-Akkuwert des Controllers zu warten (verhindert initiale 4%-/5%-Spikes).
pub const WARMUP_STABILIZATION_SECS: i64 = 5;

/// Startet eine neuere Sitzung um mehr als diesen Wert höher als die ältere geendet hat,
/// wurde dazwischen geladen. (+10 % Sprünge sind Spannungserholung nach einer Pause.)
const CHARGE_GAP_PCT: u8 = 15;

/// Die gerade laufende (noch nicht archivierte) Sitzung eines verbundenen Controllers.
pub struct LiveSegment<'a> {
    pub start_battery_pct: u8,
    pub current_battery_pct: u8,
    pub runtime_secs: u64,
    pub history: &'a VecDeque<BatterySample>,
}

/// Der aktuelle Entlade-Zyklus über alle Sitzungen seit der letzten Ladung.
#[derive(Debug, Clone)]
pub struct DischargeCycle {
    /// true = abgeschlossener Zyklus (Controller lädt gerade oder ist offline)
    pub completed: bool,
    /// Startzeit der ältesten Sitzung im Zyklus (None = Zyklus begann in der laufenden Sitzung)
    pub started_at: Option<String>,
    pub start_battery_pct: u8,
    pub current_battery_pct: u8,
    /// Echte Einschaltzeit des Controllers im Zyklus (Summe aller Sitzungen)
    pub runtime_secs: u64,
    pub session_count: usize,
    /// Akku-Verlauf mit kumulierter Laufzeit als X-Achse (nur wenn angefordert)
    pub samples: Vec<BatterySample>,
}

impl DischargeCycle {
    pub fn dropped_pct(&self) -> u8 {
        self.start_battery_pct.saturating_sub(self.current_battery_pct)
    }

    /// Über den ganzen Zyklus gemessene Sekunden pro Prozent. Erst ab 20 % Abfall und 1 h
    /// Laufzeit belastbar, weil DualSense nur in 10-%-Stufen meldet.
    pub fn secs_per_pct(&self) -> Option<f64> {
        let drop = self.dropped_pct();
        if drop < 20 || self.runtime_secs < 3600 {
            return None;
        }
        let rate = self.runtime_secs as f64 / drop as f64;
        (15.0..=3600.0).contains(&rate).then_some(rate)
    }
}


/// Vollständiger Live-Zustand eines verbundenen Controllers.
#[derive(Debug, Clone)]
pub struct ControllerState {
    pub id: String,
    pub name: String,
    pub kind: ControllerKind,
    pub connection: ConnectionKind,
    pub battery_percent: u8,
    pub is_exact_percent: bool,
    pub charging_state: ChargingState,
    pub connected_since: DateTime<Local>,
    pub last_updated: DateTime<Local>,
    pub session_playtime_secs: u64,
    /// True während der ersten 15 Sekunden nach dem Verbinden (ADC-Stabilisierung).
    pub is_stabilizing: bool,
    /// Verbleibende Sekunden der 15s-Stabilisierungsphase.
    pub warmup_remaining_secs: u64,
    /// Vom ETA-Engine berechneter Statustext (z. B. "ca. 8h 45m übrig (Leer um ~03:15 Uhr)")
    pub eta_status: String,
    /// Geschätzte gesamte Restlaufzeit in Sekunden (inkl. Akku-Mod Reserve)
    pub eta_remaining_secs: Option<u64>,
    /// Davon auf die Akku-Mod-Reserve (10%-Stufe) entfallende Sekunden
    pub mod_reserve_secs: u64,
    /// Sekunden, die der Controller in dieser Sitzung bereits auf <= 10% läuft
    pub time_spent_at_low_step_secs: u64,
    /// Verlauf für den Live-Entladegraphen
    pub history: VecDeque<BatterySample>,
    /// Hardware-Diagnose (Sticks, Trigger, Polling-Rate)
    pub diagnostics: GamepadDiagnostics,
    /// Ob für diese Sitzung bereits Benachrichtigungen gesendet wurden
    pub notified_connected: bool,
    pub notified_low_20: bool,
    pub notified_critical_10: bool,
    pub notified_full: bool,
    /// Zeitstempel zu Beginn der aktuellen Spiel-/Ladesitzung
    pub session_start_time: DateTime<Local>,
    /// Anfangs-Akkustand zu Beginn der Sitzung
    pub session_start_battery: u8,
    /// Maximal gemessener Ruhe-Drift des linken Sticks während der Sitzung (nur im Ruhebereich < 12%)
    pub peak_left_drift: f32,
    /// Maximal gemessener Ruhe-Drift des rechten Sticks während der Sitzung (nur im Ruhebereich < 12%)
    pub peak_right_drift: f32,
    /// Summe aller gemessenen Polling-Raten für Durchschnittsberechnung
    pub hz_sum: f64,
    /// Anzahl Messpunkte für Polling-Rate
    pub hz_count: u64,
    /// Physische MAC-Adresse falls ermittelt (HID Feature Report / BLE GATT)
    pub mac_address: Option<String>,
    /// Zeitpunkt des letzten periodischen CSV-Log-Eintrags
    pub last_csv_log_at: Option<std::time::Instant>,
    /// Zuletzt für Ladezyklen berücksichtigter Akkustand (zur Zählung von Entlade-Prozentpunkten)
    pub last_battery_for_cycles: u8,
    /// Ob die aktuelle Sitzung als Ladesitzung begonnen/geführt wurde
    pub session_was_charging: bool,
}

/// Benutzereinstellungen & persistente Daten.
/// `serde(default)`: Fehlt ein Feld (z. B. nach einem Update), wird es mit dem Standardwert
/// aufgefüllt, statt die gesamte Config inklusive aller Profile zu verwerfen.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub poll_interval_secs: u64,
    pub notify_on_connect: bool,
    pub notify_low_threshold: u8,
    pub notify_critical_threshold: u8,
    pub notify_on_full: bool,
    pub autostart_minimized: bool,
    pub enable_demo_controllers: bool,
    pub csv_log_path: String,
    pub profiles: Vec<LearnedBatteryProfile>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 10,
            notify_on_connect: true,
            notify_low_threshold: 20,
            notify_critical_threshold: 10,
            notify_on_full: true,
            autostart_minimized: false,
            enable_demo_controllers: false,
            csv_log_path: "controller_battery_log.csv".to_string(),
            profiles: Vec::new(),
        }
    }
}

/// Zeile in der CSV-Logdatei.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CsvLogEntry {
    pub timestamp: String,
    pub controller: String,
    pub connection: String,
    pub battery_percent: u8,
    pub charging: String,
    pub status_eta: String,
    #[serde(default)]
    pub controller_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(start: u8, end: u8, minutes: f64, charging: bool) -> ControllerSessionRecord {
        ControllerSessionRecord {
            session_id: format!("S-{start}-{end}-{minutes}"),
            started_at: "01.01.2026 12:00".to_string(),
            ended_at: "13:00".to_string(),
            duration_minutes: minutes,
            start_battery_pct: start,
            end_battery_pct: end,
            discharge_rate_pct_per_hour: 0.0,
            connection_type: "BT Classic (HID)".to_string(),
            was_charging: charging,
            avg_polling_hz: 250.0,
            peak_left_drift_pct: 0.0,
            peak_right_drift_pct: 0.0,
            samples: Vec::new(),
        }
    }

    /// Nachgebaut aus einem echten Verlauf: Ladung, dann viele Sitzungen mit +10-%-Erholung
    /// zwischen den Sitzungen. Sessions sind wie in der App neueste zuerst gespeichert.
    #[test]
    fn cycle_spans_all_sessions_since_last_charge() {
        let mut p = LearnedBatteryProfile::new("DS".to_string(), ControllerKind::DualSense);
        p.sessions = vec![
            session(50, 30, 60.0, false), // neueste
            session(60, 50, 90.0, false), // +10 % Erholung zur neueren -> gleicher Zyklus
            session(80, 60, 120.0, false),
            session(50, 40, 50.0, true),  // Lade-Sitzung -> Zyklusgrenze
            session(90, 50, 300.0, false),
        ];
        let history = VecDeque::new();
        let live = LiveSegment {
            start_battery_pct: 30,
            current_battery_pct: 20,
            runtime_secs: 30 * 60,
            history: &history,
        };

        let c = p.current_discharge_cycle(Some(&live), true).expect("Zyklus");
        assert_eq!(c.session_count, 4); // 3 archivierte + laufende
        assert_eq!(c.start_battery_pct, 80);
        assert_eq!(c.current_battery_pct, 20);
        assert_eq!(c.runtime_secs, (60 + 90 + 120 + 30) * 60);
        // 300 min für 60 % = 300 s/%
        assert_eq!(c.secs_per_pct(), Some(300.0));
        assert_eq!(c.samples.last().map(|s| s.elapsed_minutes), Some(300.0));
    }

    #[test]
    fn while_charging_the_last_completed_cycle_is_shown() {
        let mut p = LearnedBatteryProfile::new("DS".to_string(), ControllerKind::DualSense);
        p.sessions = vec![
            session(10, 30, 20.0, true), // gerade laufende Ladung (archiviertes Lade-Segment)
            session(30, 10, 120.0, false),
            session(50, 30, 90.0, false),
            session(40, 20, 60.0, true), // ältere Ladung -> Grenze
        ];
        let c = p.current_discharge_cycle(None, false).expect("letzter Zyklus");
        assert!(c.completed);
        assert_eq!(c.session_count, 2);
        assert_eq!((c.start_battery_pct, c.current_battery_pct), (50, 10));
        assert_eq!(c.runtime_secs, (120 + 90) * 60);
    }

    /// Xbox-Fall: Ladung ohne archivierte Lade-Sitzung, sichtbar nur als Sprung im Verlauf
    /// (5 % -> 100 % mitten in einer Sitzung). Der Zyklus muss am Sprung beginnen.
    #[test]
    fn charge_inside_session_samples_starts_new_cycle() {
        let mut p = LearnedBatteryProfile::new("XB".to_string(), ControllerKind::XboxWireless);
        let pt = |min: f64, pct: u8| BatterySample {
            timestamp: Local::now(),
            elapsed_minutes: min,
            battery_percent: pct,
            is_charging: false,
        };
        let mut jump = session(5, 100, 120.0, false);
        jump.samples = vec![pt(0.0, 5), pt(40.0, 5), pt(60.0, 100), pt(120.0, 100)];
        p.sessions = vec![
            session(100, 60, 90.0, false), // neueste
            jump,
            session(60, 5, 600.0, false), // alter Zyklus vor der Ladung
        ];
        let c = p.current_discharge_cycle(None, true).expect("Zyklus");
        assert_eq!(c.session_count, 2);
        assert_eq!(c.start_battery_pct, 100);
        // 60 min nach dem Sprung + 90 min neueste Sitzung, die 600 min davor zählen nicht mehr
        assert_eq!(c.runtime_secs, (60 + 90) * 60);
        assert!(c.samples.iter().all(|s| s.battery_percent >= 60));
    }

    #[test]
    fn charge_while_app_closed_starts_new_cycle() {
        let mut p = LearnedBatteryProfile::new("DS".to_string(), ControllerKind::DualSense);
        // Ältere Sitzung endete bei 40 %, neuere startet bei 80 % -> dazwischen geladen
        p.sessions = vec![session(80, 70, 45.0, false), session(60, 40, 120.0, false)];
        let c = p.current_discharge_cycle(None, false).expect("Zyklus");
        assert_eq!(c.session_count, 1);
        assert_eq!(c.start_battery_pct, 80);
        assert_eq!(c.runtime_secs, 45 * 60);
        // Zu wenig Abfall für eine belastbare Rate
        assert_eq!(c.secs_per_pct(), None);
    }

    #[test]
    fn circle_capture_only_counts_undershoot() {
        let mut c = StickCircleCapture::default();
        assert!(c.reach_stats().is_none());
        // Eckiges Gate (Überschuss bis 1.41) ist gesund: voller Ausschlag überall
        for i in 0..1440 {
            let a = (i as f32 * 0.25).to_radians();
            let (x, y) = (a.cos(), a.sin());
            let m = x.abs().max(y.abs());
            c.add(x / m, y / m);
        }
        let st = c.reach_stats().unwrap();
        assert!(c.coverage_pct() > 99.0);
        assert!(st.avg_deficit_pct < 0.5);
        assert!(st.min_reach_pct > 99.0);
        assert!(st.max_reach_pct > 140.0);

        // Kreis mit Delle nach innen um 90° (Stick kommt dort nur auf 85 %)
        let mut d = StickCircleCapture::default();
        for i in 0..1440 {
            let deg = i as f32 * 0.25;
            let r = if (80.0..100.0).contains(&deg) { 0.85 } else { 1.0 };
            let a = deg.to_radians();
            d.add(a.cos() * r, a.sin() * r);
        }
        let st = d.reach_stats().unwrap();
        assert!((st.min_reach_pct - 85.0).abs() < 1.0);
        assert!((80..100).contains(&st.min_reach_deg));
        assert!(st.avg_deficit_pct > 0.5);

        // Mittelstellung zählt nicht
        let mut z = StickCircleCapture::default();
        z.add(0.05, 0.02);
        assert_eq!(z.samples, 0);
    }
}
