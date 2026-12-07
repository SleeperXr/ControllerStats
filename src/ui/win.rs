//! Win32-Helfer: Einzelinstanz, Fenster im Tray verstecken / wieder zeigen.
//!
//! GPUI beendet die App, sobald das letzte Fenster geschlossen wird. "In den Tray" versteckt
//! das Fenster deshalb nur (SW_HIDE), statt es zu schließen.

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE,
    SW_SHOW,
};

/// Fenstertitel der nativen App. Zusammen mit GPUIs Fensterklasse eindeutig
/// (ein Explorer-Fenster namens "ControllerStats" hat eine andere Klasse).
pub const WINDOW_TITLE: &str = "ControllerStats";

/// Hält den Einzelinstanz-Mutex bis Prozessende.
pub struct InstanceGuard(#[allow(dead_code)] HANDLE);

/// `None`, wenn bereits eine schreibende Instanz läuft.
pub fn acquire_single_instance() -> Option<InstanceGuard> {
    unsafe {
        let handle = CreateMutexW(None, true, w!("Local\\ControllerStats.Native.Instance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(InstanceGuard(handle))
    }
}

fn main_window() -> Option<HWND> {
    unsafe { FindWindowW(w!("Zed::Window"), w!("ControllerStats")).ok() }
        .filter(|h| !h.0.is_null())
}

/// Holt das Hauptfenster (auch aus dem Tray) in den Vordergrund. `false`, wenn keins gefunden.
pub fn show_main_window() -> bool {
    let Some(hwnd) = main_window() else {
        return false;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

pub fn hide_main_window() {
    if let Some(hwnd) = main_window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn main_window_visible() -> bool {
    main_window()
        .map(|h| unsafe { IsWindowVisible(h).as_bool() })
        .unwrap_or(false)
}
