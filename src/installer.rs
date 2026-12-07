use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use winreg::enums::*;
use winreg::RegKey;

const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const UNINSTALL_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ControllerStats";
const APP_REG_NAME: &str = "ControllerStats";
const EMBEDDED_APP_ICO: &[u8] = include_bytes!("../assets/app.ico");

/// Ermittelt das Standard-Installationsverzeichnis im Benutzerprofil (%LOCALAPPDATA%\Programs\ControllerStats).
/// Benötigt keine Administratorrechte (UAC-frei) und ist der offizielle Windows-Standard für Benutzer-Apps.
pub fn get_install_dir() -> PathBuf {
    let local_app_data = env::var("LOCALAPPDATA")
        .unwrap_or_else(|_| r"C:\Users\Default\AppData\Local".to_string());
    PathBuf::from(local_app_data)
        .join("Programs")
        .join("ControllerStats")
}

pub fn get_installed_exe_path() -> PathBuf {
    get_install_dir().join("ControllerStats.exe")
}

/// Prüft, ob ControllerStats bereits im Standard-Installationsordner installiert ist.
pub fn is_installed() -> bool {
    let exe = get_installed_exe_path();
    exe.exists() && exe.is_file()
}

/// Prüft, ob die aktuell laufende Instanz aus dem Installationsverzeichnis ausgeführt wird.
pub fn is_running_from_install_dir() -> bool {
    if let Ok(curr) = env::current_exe() {
        let install_dir = get_install_dir();
        curr.starts_with(install_dir)
    } else {
        false
    }
}

/// Installiert ControllerStats fest in Windows:
/// 1. Kopiert die EXE nach %LOCALAPPDATA%\Programs\ControllerStats\ControllerStats.exe
/// 2. Erstellt eine Windows-Startmenü-Verknüpfung (in Windows-Suche auffindbar)
/// 3. Trägt ControllerStats im Windows-Autostart ein (startet minimiert im System-Tray)
/// 4. Registriert ControllerStats in "Windows Einstellungen > Installierte Apps"
pub fn install_app(enable_autostart: bool) -> Result<PathBuf, String> {
    let curr_exe = env::current_exe().map_err(|e| format!("Aktuelle EXE nicht ermittelbar: {e}"))?;
    let install_dir = get_install_dir();
    fs::create_dir_all(&install_dir)
        .map_err(|e| format!("Installationsordner konnte nicht erstellt werden: {e}"))?;

    let target_exe = install_dir.join("ControllerStats.exe");

    // Falls die Datei nicht schon identisch ist, kopieren
    if curr_exe != target_exe {
        // Falls eine alte Instanz läuft oder blockiert ist, versuchen wir erst zu kopieren
        fs::copy(&curr_exe, &target_exe)
            .map_err(|e| format!("ControllerStats.exe konnte nicht nach {:?} kopiert werden: {e}", target_exe))?;
    }

    // Modernes Anwendungs-Icon in den Installationsordner schreiben
    let icon_path = install_dir.join("app.ico");
    let _ = fs::write(&icon_path, EMBEDDED_APP_ICO);

    // Startmenü-Verknüpfung erstellen
    create_start_menu_shortcut(&target_exe, &icon_path)?;

    // Windows-Autostart eintragen (zeigt auf die feste Ziel-EXE mit --minimized)
    if enable_autostart {
        register_autostart(&target_exe)?;
    }

    // In Windows "Apps & Features / Installierte Apps" registrieren
    register_uninstall_entry(&target_exe, &icon_path)?;

    Ok(target_exe)
}

/// Deinstalliert ControllerStats:
/// Entfernt Autostart, Startmenü-Verknüpfung, Registrierungseinträge und die installierte EXE.
pub fn uninstall_app() -> Result<(), String> {
    // 1. Autostart entfernen
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(run_key) = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_WRITE) {
        let _ = run_key.delete_value(APP_REG_NAME);
    }

    // 2. Startmenü-Verknüpfung entfernen
    if let Ok(app_data) = env::var("APPDATA") {
        let shortcut = PathBuf::from(app_data)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("ControllerStats.lnk");
        let _ = fs::remove_file(shortcut);
    }

    // 3. Uninstall-Eintrag aus Registry entfernen
    let _ = hkcu.delete_subkey_all(UNINSTALL_KEY_PATH);

    // 4. Programm-Dateien löschen
    let install_dir = get_install_dir();
    if install_dir.exists() {
        let _ = fs::remove_dir_all(&install_dir);
    }

    Ok(())
}

/// Trägt die angegebene EXE im Windows-Autostart ein (startet minimiert im System-Tray).
pub fn register_autostart(exe_path: &Path) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = hkcu
        .create_subkey(RUN_KEY_PATH)
        .map_err(|e| format!("Registry-Zugriff fehlgeschlagen: {e}"))?;

    let cmd = format!("\"{}\" --minimized", exe_path.display());
    run_key
        .set_value(APP_REG_NAME, &cmd)
        .map_err(|e| format!("Autostart-Eintrag konnte nicht gesetzt werden: {e}"))?;

    Ok(())
}

/// Erstellt eine Windows-Startmenü-Verknüpfung für ControllerStats mit individuellem Icon.
fn create_start_menu_shortcut(target_exe: &Path, icon_path: &Path) -> Result<(), String> {
    let app_data = env::var("APPDATA")
        .map_err(|_| "Umgebungsvariable APPDATA nicht vorhanden".to_string())?;
    let start_menu_dir = PathBuf::from(app_data)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs");

    fs::create_dir_all(&start_menu_dir)
        .map_err(|e| format!("Startmenü-Ordner nicht erreichbar: {e}"))?;

    let lnk_path = start_menu_dir.join("ControllerStats.lnk");
    let target_str = target_exe.to_string_lossy();
    let working_dir = target_exe
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let icon_str = icon_path.to_string_lossy();

    let ps_script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{lnk}'); \
         $s.TargetPath = '{target}'; \
         $s.WorkingDirectory = '{workdir}'; \
         $s.IconLocation = '{icon}'; \
         $s.Description = 'ControllerStats — Gamepad Telemetrie, Adaptive Restlaufzeit & Stick-Diagnose'; \
         $s.Save()",
        lnk = lnk_path.to_string_lossy().replace('\'', "''"),
        target = target_str.replace('\'', "''"),
        workdir = working_dir.replace('\'', "''"),
        icon = icon_str.replace('\'', "''")
    );

    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
        .status()
        .map_err(|e| format!("Konnte Startmenü-Verknüpfung nicht erstellen: {e}"))?;

    if !status.success() {
        return Err("PowerShell-Shortcut-Erstellung fehlgeschlagen".to_string());
    }

    Ok(())
}

/// Registriert ControllerStats in "Windows-Einstellungen > Apps > Installierte Apps",
/// damit die App wie ein normales Windows-Programm deinstalliert werden kann.
fn register_uninstall_entry(target_exe: &Path, icon_path: &Path) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (uninst_key, _) = hkcu
        .create_subkey(UNINSTALL_KEY_PATH)
        .map_err(|e| format!("Konnte Uninstall-Schlüssel nicht erstellen: {e}"))?;

    let exe_str = target_exe.to_string_lossy().to_string();
    let uninst_cmd = format!("\"{}\" --uninstall", exe_str);
    let icon_str = icon_path.to_string_lossy().to_string();

    let _ = uninst_key.set_value("DisplayName", &"ControllerStats (DualSense & Xbox Telemetrie)");
    let _ = uninst_key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"));
    let _ = uninst_key.set_value("Publisher", &"Oliver");
    let _ = uninst_key.set_value("DisplayIcon", &icon_str);
    let _ = uninst_key.set_value("UninstallString", &uninst_cmd);
    let _ = uninst_key.set_value("QuietUninstallString", &format!("{} --silent", uninst_cmd));

    Ok(())
}
