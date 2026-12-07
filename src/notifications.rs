use crate::models::{AppConfig, ChargingState, ControllerState};
use winrt_notification::{Duration, Sound, Toast};

/// Sendet eine native Windows-10/11-Toast-Notification.
pub fn send_windows_toast(title: &str, body_line1: &str, body_line2: &str) {
    let title = title.to_string();
    let l1 = body_line1.to_string();
    let l2 = body_line2.to_string();

    // Non-blocking in eigenem kurzem Thread ausführen, damit die GUI flüssig bleibt
    std::thread::spawn(move || {
        let _ = Toast::new(Toast::POWERSHELL_APP_ID)
            .title(&title)
            .text1(&l1)
            .text2(&l2)
            .sound(Some(Sound::Default))
            .duration(Duration::Short)
            .show();
    });
}

/// Prüft Schwellenwerte (Verbindung, 20%, 10%, 100% Voll) und löst Windows-Notifications aus.
/// Wartet nach dem Verbinden 15 Sekunden (`ctrl.is_stabilizing`), damit der echte Akkuwert
/// stabil anliegt und keine falsche 4%-Warnung direkt beim Einschalten ausgelöst wird.
pub fn evaluate_notifications(ctrl: &mut ControllerState, config: &AppConfig) {
    if ctrl.is_stabilizing {
        return;
    }

    // 1. Beim ersten Verbinden (nach Ablauf der 15s Stabilisierung)
    if !ctrl.notified_connected {
        ctrl.notified_connected = true;
        if config.notify_on_connect {
            send_windows_toast(
                &format!("{} verbunden", ctrl.name),
                &format!(
                    "Akkustand: {} % ({})",
                    ctrl.battery_percent,
                    ctrl.connection.badge_text()
                ),
                &ctrl.eta_status,
            );
        }
    }

    // 2. Vollständig aufgeladen
    if (ctrl.charging_state == ChargingState::Full
        || (ctrl.charging_state == ChargingState::Charging && ctrl.battery_percent >= 100))
        && !ctrl.notified_full
    {
        ctrl.notified_full = true;
        if config.notify_on_full {
            send_windows_toast(
                &format!("{} vollständig geladen", ctrl.name),
                "Akkustand hat 100 % erreicht.",
                "Du kannst das Ladekabel jetzt trennen.",
            );
        }
    } else if ctrl.charging_state == ChargingState::Discharging && ctrl.battery_percent < 95 {
        ctrl.notified_full = false;
    }

    // 3. Niedriger / Kritischer Akku beim Entladen
    if ctrl.charging_state == ChargingState::Discharging {
        if ctrl.battery_percent <= config.notify_critical_threshold && !ctrl.notified_critical_10 {
            ctrl.notified_critical_10 = true;
            ctrl.notified_low_20 = true;
            send_windows_toast(
                &format!("KRITISCHER AKKU: {} ({} %)", ctrl.name, ctrl.battery_percent),
                &ctrl.eta_status,
                "Bei einem Akku-Mod (z. B. 2500 mAh) greift jetzt die Tail-Reserve auf der 10%-Stufe.",
            );
        } else if ctrl.battery_percent <= config.notify_low_threshold && !ctrl.notified_low_20 {
            ctrl.notified_low_20 = true;
            send_windows_toast(
                &format!("Akku niedrig: {} ({} %)", ctrl.name, ctrl.battery_percent),
                &ctrl.eta_status,
                "Ladekabel bereithalten.",
            );
        }
    } else if ctrl.charging_state.is_charging_or_full() {
        // Zurücksetzen sobald geladen wird
        ctrl.notified_low_20 = false;
        ctrl.notified_critical_10 = false;
    }
}
