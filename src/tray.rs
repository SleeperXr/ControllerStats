use crate::models::{ChargingState, ControllerState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    ShowWindow,
    SendTestToast,
    Quit,
}

/// Verwaltet das dynamische Windows-System-Tray-Icon samt Kontextmenü.
pub struct SystemTrayManager {
    tray_icon: Option<TrayIcon>,
    item_show_id: tray_icon::menu::MenuId,
    item_test_id: tray_icon::menu::MenuId,
    item_quit_id: tray_icon::menu::MenuId,
    last_rendered_pct: Option<(u8, bool)>,
}

impl SystemTrayManager {
    pub fn new() -> Self {
        let menu = Menu::new();
        let item_show = MenuItem::new("ControllerStats Dashboard öffnen", true, None);
        let item_test = MenuItem::new("Test-Notification senden", true, None);
        let item_quit = MenuItem::new("Beenden", true, None);

        let item_show_id = item_show.id().clone();
        let item_test_id = item_test.id().clone();
        let item_quit_id = item_quit.id().clone();

        let _ = menu.append(&item_show);
        let _ = menu.append(&item_test);
        let _ = menu.append(&item_quit);

        let initial_icon = build_battery_rgba_icon(None, false);
        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("ControllerStats – Suche nach Controllern...")
            .with_icon(initial_icon)
            .build()
            .ok();

        Self {
            tray_icon,
            item_show_id,
            item_test_id,
            item_quit_id,
            last_rendered_pct: None,
        }
    }

    /// Aktualisiert Tooltip und dynamische Akku-Grafik im System-Tray.
    pub fn update_from_controllers(&mut self, controllers: &[ControllerState]) {
        let Some(tray) = &mut self.tray_icon else {
            return;
        };

        if controllers.is_empty() {
            if self.last_rendered_pct.is_some() {
                let _ = tray.set_icon(Some(build_battery_rgba_icon(None, false)));
                let _ = tray.set_tooltip(Some(
                    "ControllerStats – Kein Controller aktiv (Standby)",
                ));
                self.last_rendered_pct = None;
            }
            return;
        }

        let primary = &controllers[0];
        let is_charging = primary.charging_state != ChargingState::Discharging;
        let state_key = (primary.battery_percent, is_charging);

        if self.last_rendered_pct != Some(state_key) {
            let icon = build_battery_rgba_icon(Some(primary.battery_percent), is_charging);
            let _ = tray.set_icon(Some(icon));
            self.last_rendered_pct = Some(state_key);
        }

        let mut tooltip_lines = Vec::with_capacity(controllers.len() + 1);
        tooltip_lines.push(concat!("ControllerStats ", env!("CARGO_PKG_VERSION")).to_string());
        for c in controllers.iter().take(3) {
            tooltip_lines.push(format!(
                "{}: {}% ({})",
                c.name, c.battery_percent, c.eta_status
            ));
        }
        let tooltip = tooltip_lines.join("\n");
        let _ = tray.set_tooltip(Some(&tooltip));
    }

    /// Prüft, ob der Nutzer auf das Tray-Icon oder ein Menü-Element geklickt hat.
    pub fn poll_action(&self) -> Option<TrayAction> {
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { .. } | TrayIconEvent::DoubleClick { .. } = event {
                return Some(TrayAction::ShowWindow);
            }
        }

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == self.item_show_id {
                return Some(TrayAction::ShowWindow);
            } else if event.id == self.item_test_id {
                return Some(TrayAction::SendTestToast);
            } else if event.id == self.item_quit_id {
                return Some(TrayAction::Quit);
            }
        }
        None
    }
}

/// Erzeugt ein gestochen scharfes 32x32 RGBA-Batterie-Icon direkt im Arbeitsspeicher.
pub fn build_battery_rgba_icon(percent: Option<u8>, is_charging: bool) -> Icon {
    let width = 32usize;
    let height = 32usize;
    let mut rgba = vec![0u8; width * height * 4];

    let mut set_px = |x: usize, y: usize, r: u8, g: u8, b: u8, a: u8| {
        if x < width && y < height {
            let idx = (y * width + x) * 4;
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = a;
        }
    };

    // Abgerundeter dunkler Hintergrund (Obsidian)
    for y in 2..30 {
        for x in 2..30 {
            set_px(x, y, 15, 20, 28, 245);
        }
    }

    // Batterie-Gehäuse Rahmen (x: 5..25, y: 9..23) + Pluspol rechts (x: 25..28, y: 13..19)
    let border_col = (190, 205, 225);
    for x in 5..=24 {
        set_px(x, 9, border_col.0, border_col.1, border_col.2, 255);
        set_px(x, 10, border_col.0, border_col.1, border_col.2, 255);
        set_px(x, 21, border_col.0, border_col.1, border_col.2, 255);
        set_px(x, 22, border_col.0, border_col.1, border_col.2, 255);
    }
    for y in 9..=22 {
        set_px(5, y, border_col.0, border_col.1, border_col.2, 255);
        set_px(6, y, border_col.0, border_col.1, border_col.2, 255);
        set_px(23, y, border_col.0, border_col.1, border_col.2, 255);
        set_px(24, y, border_col.0, border_col.1, border_col.2, 255);
    }
    // Pluspol
    for y in 13..=18 {
        for x in 25..=27 {
            set_px(x, y, border_col.0, border_col.1, border_col.2, 255);
        }
    }

    // Füllung nach Akkustand (Innenbereich x: 8..=21 => 14 Pixel Breite, y: 12..=19)
    if let Some(pct) = percent {
        let fill_color = if is_charging {
            (0, 212, 255) // Cyan für Aufladen
        } else if pct > 35 {
            (34, 197, 94) // Grün
        } else if pct > 15 {
            (245, 158, 11) // Amber / Gelb
        } else {
            (239, 68, 68) // Kritisch Rot
        };

        let fill_width = ((pct.clamp(5, 100) as usize * 14) / 100).max(1);
        for y in 12..=19 {
            for x in 8..(8 + fill_width) {
                set_px(x, y, fill_color.0, fill_color.1, fill_color.2, 255);
            }
        }
    } else {
        // Standby-Strich in der Mitte
        for x in 11..=18 {
            set_px(x, 15, 100, 116, 139, 255);
            set_px(x, 16, 100, 116, 139, 255);
        }
    }

    Icon::from_rgba(rgba, width as u32, height as u32).expect("Valid 32x32 RGBA icon")
}
