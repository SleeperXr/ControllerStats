use crate::installer;
use std::env;
use winreg::enums::*;
use winreg::RegKey;

const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_REG_NAME: &str = "ControllerStats";

/// Prüft, ob ControllerStats im Windows-Autostart eingetragen ist.
pub fn is_autostart_enabled() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(run_key) = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ) {
        let val: Result<String, _> = run_key.get_value(APP_REG_NAME);
        return val.is_ok();
    }
    false
}

/// Aktiviert oder deaktiviert den Windows-Autostart (startet minimiert im System-Tray).
/// Falls die App in %LOCALAPPDATA%\Programs\ControllerStats installiert ist, wird dieser
/// permanente Pfad verwendet.
pub fn set_autostart_enabled(enable: bool) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = hkcu
        .create_subkey(RUN_KEY_PATH)
        .map_err(|e| format!("Registry-Zugriff fehlgeschlagen: {e}"))?;

    if enable {
        let exe_path = if installer::is_installed() {
            installer::get_installed_exe_path()
        } else {
            env::current_exe().map_err(|e| format!("EXE-Pfad nicht ermittelbar: {e}"))?
        };
        let cmd = format!("\"{}\" --minimized", exe_path.display());
        run_key
            .set_value(APP_REG_NAME, &cmd)
            .map_err(|e| format!("Autostart konnte nicht gesetzt werden: {e}"))?;
    } else {
        let _ = run_key.delete_value(APP_REG_NAME);
    }
    Ok(())
}
