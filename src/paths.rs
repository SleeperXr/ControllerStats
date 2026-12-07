//! Feste Speicherorte für Config und CSV-Log.
//!
//! Früher lagen beide Dateien relativ zum Arbeitsverzeichnis. Beim Windows-Autostart
//! (Run-Key) ist das meist `C:\Windows\System32`, wodurch Speichern still fehlschlug.
//! Jetzt liegen sie immer in `%LOCALAPPDATA%\ControllerStats\` – außerhalb des
//! Installationsordners, damit eine Deinstallation die Nutzerdaten nicht löscht.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DATA_DIR_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Eigener Datenordner (Demo-Modus). Muss vor dem ersten Zugriff gesetzt werden.
pub fn set_data_dir_override(dir: PathBuf) {
    let _ = DATA_DIR_OVERRIDE.set(dir);
}

pub const CONFIG_FILE_NAME: &str = "controller_stats_config.json";

/// Datenordner `%LOCALAPPDATA%\ControllerStats` (Fallback: Ordner der EXE).
///
/// In Test-Builds zeigt er immer auf einen Temp-Ordner, damit `cargo test` niemals
/// die echten Nutzerdaten liest, migriert oder überschreibt.
pub fn data_dir() -> PathBuf {
    if cfg!(test) {
        return env::temp_dir().join(format!("controllerstats-test-data-{}", std::process::id()));
    }
    if let Some(dir) = DATA_DIR_OVERRIDE.get() {
        return dir.clone();
    }
    if let Ok(local) = env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("ControllerStats");
        }
    }
    exe_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn exe_dir() -> Option<PathBuf> {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Legt den Datenordner an und gibt ihn zurück.
pub fn ensure_data_dir() -> PathBuf {
    let dir = data_dir();
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("Datenordner {} konnte nicht angelegt werden: {e}", dir.display());
    }
    dir
}

pub fn config_path() -> PathBuf {
    data_dir().join(CONFIG_FILE_NAME)
}

/// Löst einen (evtl. relativen) Pfad aus der Config gegen den Datenordner auf.
pub fn resolve_data_file(path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        data_dir().join(p)
    }
}

/// Übernimmt einmalig eine Datei aus einem alten Speicherort (Arbeitsverzeichnis,
/// EXE-Ordner, Installationsordner), falls im Datenordner noch keine existiert.
/// Es wird kopiert, nicht verschoben – das Original bleibt als Sicherung liegen.
pub fn migrate_legacy_file(file_name: &str) {
    // Eigener Datenordner (Demo): nichts von anderswo übernehmen
    if DATA_DIR_OVERRIDE.get().is_some() {
        return;
    }
    let target = data_dir().join(file_name);
    if target.exists() {
        return;
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join(file_name));
    }
    if let Some(dir) = exe_dir() {
        candidates.push(dir.join(file_name));
    }
    candidates.push(crate::installer::get_install_dir().join(file_name));

    // Bei mehreren Kandidaten die zuletzt geschriebene Datei nehmen
    let newest = candidates
        .into_iter()
        .filter(|c| c.is_file())
        .max_by_key(|c| fs::metadata(c).and_then(|m| m.modified()).ok());

    if let Some(src) = newest {
        ensure_data_dir();
        match fs::copy(&src, &target) {
            Ok(_) => eprintln!("{} nach {} übernommen", src.display(), target.display()),
            Err(e) => eprintln!("Migration von {} fehlgeschlagen: {e}", src.display()),
        }
    }
}

/// Schreibt atomar: erst in `<datei>.tmp`, dann per Rename ersetzen.
/// Ein Absturz mitten im Schreiben hinterlässt so nie eine halbe Config.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

/// Benennt eine nicht lesbare Config um, statt sie beim nächsten Speichern zu überschreiben.
pub fn quarantine_corrupt_file(path: &Path) -> Option<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let target = path.with_file_name(format!("{stem}.corrupt-{stamp}.json"));
    fs::rename(path, &target).ok()?;
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_replaces_existing_file() {
        let dir = env::temp_dir().join(format!("cs-paths-test-{}", std::process::id()));
        let file = dir.join("cfg.json");
        write_atomic(&file, b"alt").expect("first write");
        write_atomic(&file, b"neu").expect("second write");
        assert_eq!(fs::read_to_string(&file).expect("read"), "neu");
        assert!(!dir.join("cfg.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_paths_resolve_into_data_dir() {
        let resolved = resolve_data_file("controller_battery_log.csv");
        assert!(resolved.starts_with(data_dir()));
        let abs = if cfg!(windows) { r"C:\tmp\log.csv" } else { "/tmp/log.csv" };
        assert_eq!(resolve_data_file(abs), PathBuf::from(abs));
    }
}
