use crate::models::{ControllerState, CsvLogEntry};
use chrono::Local;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::path::Path;

const MAX_RECENT_ENTRIES: usize = 500;

/// Verwaltet das Schreiben, Auslesen, Nachladen und Bereinigen der `controller_battery_log.csv`.
pub struct CsvLogger {
    path: String,
    pub recent_entries: VecDeque<CsvLogEntry>,
    /// Nur lesen: keine Einträge anhängen und nichts leeren (z. B. für die native Vorschau,
    /// die parallel zur installierten App laufen kann).
    pub read_only: bool,
}

impl CsvLogger {
    pub fn new(path: &str) -> Self {
        let mut logger = Self {
            path: path.to_string(),
            recent_entries: VecDeque::with_capacity(MAX_RECENT_ENTRIES),
            read_only: false,
        };
        logger.ensure_header();
        logger.load_recent(MAX_RECENT_ENTRIES);
        logger
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    fn ensure_parent_dir(&self) {
        if let Some(parent) = Path::new(&self.path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
    }

    fn ensure_header(&self) {
        self.ensure_parent_dir();
        let file_exists = Path::new(&self.path).exists();
        if let Ok(file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let is_empty = file.metadata().map(|m| m.len() == 0).unwrap_or(!file_exists);
            if is_empty {
                let mut wtr = csv::WriterBuilder::new()
                    .delimiter(b';')
                    .has_headers(false)
                    .from_writer(file);
                let _ = wtr.write_record([
                    "Zeitstempel",
                    "Controller",
                    "Verbindung",
                    "Akku_Prozent",
                    "Ladestatus",
                    "Status_ETA",
                    "Controller_ID",
                ]);
                let _ = wtr.flush();
            }
        }
    }

    pub fn append_controller_state(&mut self, ctrl: &ControllerState) {
        self.append_custom(
            &ctrl.id,
            &ctrl.name,
            ctrl.connection.badge_text(),
            ctrl.battery_percent,
            ctrl.charging_state.label(),
            &ctrl.eta_status,
        );
    }

    pub fn append_event(
        &mut self,
        ctrl: &ControllerState,
        status_label: &str,
        detail: &str,
    ) {
        self.append_custom(
            &ctrl.id,
            &ctrl.name,
            ctrl.connection.badge_text(),
            ctrl.battery_percent,
            status_label,
            detail,
        );
    }

    fn append_custom(
        &mut self,
        controller_id: &str,
        controller_name: &str,
        connection: &str,
        battery_percent: u8,
        charging: &str,
        status_eta: &str,
    ) {
        if self.read_only {
            return;
        }
        self.ensure_parent_dir();
        let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let entry = CsvLogEntry {
            timestamp: timestamp.clone(),
            controller: controller_name.to_string(),
            connection: connection.to_string(),
            battery_percent,
            charging: charging.to_string(),
            status_eta: status_eta.to_string(),
            controller_id: controller_id.to_string(),
        };

        if let Ok(file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let mut wtr = csv::WriterBuilder::new()
                .delimiter(b';')
                .has_headers(false)
                .from_writer(file);
            let _ = wtr.write_record([
                &entry.timestamp,
                &entry.controller,
                &entry.connection,
                &entry.battery_percent.to_string(),
                &entry.charging,
                &entry.status_eta,
                &entry.controller_id,
            ]);
            let _ = wtr.flush();
        }

        self.recent_entries.push_front(entry);
        if self.recent_entries.len() > MAX_RECENT_ENTRIES {
            self.recent_entries.pop_back();
        }
    }

    /// Lädt die letzten Einträge sauber via `csv::Reader` (unterstützt Anführungszeichen,
    /// Semikolons in Feldern sowie alte 6-Spalten- und neue 7-Spalten-CSVs).
    pub fn reload(&mut self) {
        self.recent_entries.clear();
        self.load_recent(MAX_RECENT_ENTRIES);
    }

    /// Leert die CSV-Logdatei und schreibt einen frischen Header.
    pub fn clear(&mut self) {
        if self.read_only {
            return;
        }
        self.ensure_parent_dir();
        if let Ok(file) = File::create(&self.path) {
            let mut wtr = csv::WriterBuilder::new()
                .delimiter(b';')
                .has_headers(false)
                .from_writer(file);
            let _ = wtr.write_record([
                "Zeitstempel",
                "Controller",
                "Verbindung",
                "Akku_Prozent",
                "Ladestatus",
                "Status_ETA",
                "Controller_ID",
            ]);
            let _ = wtr.flush();
        }
        self.recent_entries.clear();
    }

    fn load_recent(&mut self, max_items: usize) {
        let Ok(file) = File::open(&self.path) else {
            return;
        };
        let mut rdr = csv::ReaderBuilder::new()
            .delimiter(b';')
            .has_headers(true)
            .flexible(true)
            .from_reader(file);

        let mut parsed = Vec::new();
        for record in rdr.records().flatten() {
            if record.len() < 6 {
                continue;
            }
            let pct = record
                .get(3)
                .unwrap_or("0")
                .trim()
                .parse::<u8>()
                .unwrap_or(0);
            parsed.push(CsvLogEntry {
                timestamp: record.get(0).unwrap_or_default().to_string(),
                controller: record.get(1).unwrap_or_default().to_string(),
                connection: record.get(2).unwrap_or_default().to_string(),
                battery_percent: pct,
                charging: record.get(4).unwrap_or_default().to_string(),
                status_eta: record.get(5).unwrap_or_default().to_string(),
                controller_id: record.get(6).unwrap_or_default().to_string(),
            });
        }

        for entry in parsed.into_iter().rev().take(max_items) {
            self.recent_entries.push_back(entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_logger_parses_legacy_and_quoted_entries() {
        let path = std::env::temp_dir().join(format!("cs-csv-test-{}.csv", std::process::id()));
        let content = concat!(
            "Zeitstempel;Controller;Verbindung;Akku_Prozent;Ladestatus;Status_ETA\n",
            "2026-11-19 20:00:00;Sony DualSense;BT Classic (HID);80;Entlädt;\"ca. 5h 00m; Test\"\n",
            "2026-11-19 20:10:00;Xbox Mod;Bluetooth LE (GATT %);75;Entlädt;ca. 4h 30m;XBOX-AA:BB:CC:DD:EE:FF\n"
        );
        fs::write(&path, content).expect("write test csv");

        let mut logger = CsvLogger::new(&path.to_string_lossy());
        assert_eq!(logger.recent_entries.len(), 2);
        // Neueste zuerst
        assert_eq!(logger.recent_entries[0].controller, "Xbox Mod");
        assert_eq!(
            logger.recent_entries[0].controller_id,
            "XBOX-AA:BB:CC:DD:EE:FF"
        );
        assert_eq!(logger.recent_entries[1].status_eta, "ca. 5h 00m; Test");
        assert_eq!(logger.recent_entries[1].controller_id, "");

        logger.clear();
        assert!(logger.recent_entries.is_empty());
        logger.reload();
        assert!(logger.recent_entries.is_empty());

        let _ = fs::remove_file(&path);
    }
}
