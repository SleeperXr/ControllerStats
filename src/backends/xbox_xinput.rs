use crate::models::{ChargingState, ConnectionKind};
use std::time::{Duration, Instant};
use windows::Gaming::Input::RawGameController;
use windows::System::Power::BatteryStatus;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::UI::Input::XboxController::{
    XInputGetBatteryInformation, XInputGetState, XInputSetState, BATTERY_DEVTYPE_GAMEPAD,
    BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW, BATTERY_LEVEL_MEDIUM,
    BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_UNKNOWN, BATTERY_TYPE_WIRED,
    XINPUT_BATTERY_INFORMATION, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B,
    XINPUT_GAMEPAD_BACK, XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT,
    XINPUT_GAMEPAD_DPAD_RIGHT, XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER,
    XINPUT_GAMEPAD_LEFT_THUMB, XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB,
    XINPUT_GAMEPAD_START, XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION,
};

#[derive(Debug, Clone)]
pub struct XInputControllerReading {
    pub slot: u32,
    pub id: String,
    pub name: String,
    pub connection: ConnectionKind,
    pub battery_percent: u8,
    pub is_exact_percent: bool,
    pub charging_state: ChargingState,
    pub left_stick: (f32, f32),
    pub right_stick: (f32, f32),
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub active_buttons: String,
    pub pressed_buttons: Vec<String>,
}

#[derive(Clone, Copy)]
struct SlotCache {
    is_connected: bool,
    connection: ConnectionKind,
    battery_percent: u8,
    charging_state: ChargingState,
    last_battery_check: Option<Instant>,
}

impl Default for SlotCache {
    fn default() -> Self {
        Self {
            is_connected: false,
            connection: ConnectionKind::XboxWirelessAdapter,
            battery_percent: 60,
            charging_state: ChargingState::Discharging,
            last_battery_check: None,
        }
    }
}

/// Wertet die XInput-Akkuinfo aus. `None` heißt: keinen neuen Wert übernehmen.
///
/// XInput kennt nur vier grobe Stufen und liefert am Kabel gar keinen Akkustand,
/// nur „kabelgebunden“. Dann bleibt der letzte drahtlos gelesene Wert stehen und der
/// Status wird „Lädt“ – vorher wurde daraus fälschlich sofort 100 %.
/// Fehlgeschlagene Abfragen und „getrennt“/„unbekannt“ (typisch direkt nach dem
/// Einstecken) werden ignoriert, statt als leerer Akku (5 %) zu zählen.
fn interpret_battery(
    ok: bool,
    info: &XINPUT_BATTERY_INFORMATION,
    last_percent: u8,
) -> Option<(ConnectionKind, u8, ChargingState)> {
    if !ok || info.BatteryType == BATTERY_TYPE_DISCONNECTED || info.BatteryType == BATTERY_TYPE_UNKNOWN {
        return None;
    }
    if info.BatteryType == BATTERY_TYPE_WIRED {
        return Some((ConnectionKind::Usb, last_percent, ChargingState::Charging));
    }
    let pct = match info.BatteryLevel {
        BATTERY_LEVEL_EMPTY => 5,
        BATTERY_LEVEL_LOW => 25,
        BATTERY_LEVEL_MEDIUM => 60,
        BATTERY_LEVEL_FULL => 100,
        _ => return None,
    };
    Some((ConnectionKind::XboxWirelessAdapter, pct, ChargingState::Discharging))
}

/// Microsoft als Hersteller (Xbox-Controller) in Windows.Gaming.Input.
const MICROSOFT_VID: u16 = 0x045E;

/// Wertet einen Akkubericht aus Windows.Gaming.Input aus.
///
/// XInput kennt bei drahtlosen Controllern keinen Ladezustand. Windows.Gaming.Input
/// meldet dagegen „Lädt“, „Entlädt“ oder „Idle“ (Kabel dran, lädt nicht mehr = voll).
/// Rückgabe: (Prozent, falls Kapazitäten bekannt; Ladezustand). `None` = kein Akku.
fn interpret_wgi(
    status: BatteryStatus,
    remaining: Option<i32>,
    full: Option<i32>,
) -> Option<(Option<u8>, ChargingState)> {
    let pct = match (remaining, full) {
        (Some(r), Some(f)) if f > 0 => Some(((r.max(0) as i64 * 100 / f as i64).min(100)) as u8),
        _ => None,
    };
    let state = if status == BatteryStatus::Charging {
        ChargingState::Charging
    } else if status == BatteryStatus::Discharging {
        ChargingState::Discharging
    } else if status == BatteryStatus::Idle {
        if pct.map_or(true, |p| p >= 100) {
            ChargingState::Full
        } else {
            ChargingState::Charging
        }
    } else {
        return None;
    };
    Some((pct, state))
}

/// Liest die Akkuberichte aller Microsoft-Controller über Windows.Gaming.Input.
fn wgi_xbox_batteries() -> Vec<(Option<u8>, ChargingState)> {
    let mut out = Vec::new();
    let Ok(list) = RawGameController::RawGameControllers() else {
        return out;
    };
    let count = list.Size().unwrap_or(0);
    for i in 0..count {
        let Ok(ctrl) = list.GetAt(i) else { continue };
        if ctrl.HardwareVendorId().unwrap_or(0) != MICROSOFT_VID {
            continue;
        }
        let Ok(report) = ctrl.TryGetBatteryReport() else { continue };
        let Ok(status) = report.Status() else { continue };
        let remaining = report
            .RemainingCapacityInMilliwattHours()
            .ok()
            .and_then(|v| v.Value().ok());
        let full = report
            .FullChargeCapacityInMilliwattHours()
            .ok()
            .and_then(|v| v.Value().ok());
        if let Some(r) = interpret_wgi(status, remaining, full) {
            out.push(r);
        }
    }
    out
}

/// Hochfrequenter XInput-Poller: Fragt verbundene Slots mit 250+ Hz (< 2 µs) ab
/// und prüft leere Slots sowie Batterie-Register nur alle 1–2 Sekunden.
#[derive(Default)]
pub struct XInputManager {
    slots: [SlotCache; 4],
    last_empty_slot_scan: Option<Instant>,
    wgi_cache: Vec<(Option<u8>, ChargingState)>,
    last_wgi_check: Option<Instant>,
}

impl XInputManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn poll(&mut self, force_rescan: bool) -> Vec<XInputControllerReading> {
        let now = Instant::now();
        let scan_empty_slots = force_rescan
            || self
                .last_empty_slot_scan
                .map(|t| now.duration_since(t) >= Duration::from_millis(1200))
                .unwrap_or(true);

        if scan_empty_slots {
            self.last_empty_slot_scan = Some(now);
        }

        let mut controllers = Vec::with_capacity(4);

        for slot in 0..4u32 {
            let slot_idx = slot as usize;
            if !self.slots[slot_idx].is_connected && !scan_empty_slots {
                continue;
            }

            let mut state = XINPUT_STATE::default();
            let res = unsafe { XInputGetState(slot, &mut state) };
            if res != ERROR_SUCCESS.0 {
                self.slots[slot_idx].is_connected = false;
                self.slots[slot_idx].last_battery_check = None;
                continue;
            }

            self.slots[slot_idx].is_connected = true;

            let need_batt = force_rescan
                || self.slots[slot_idx]
                    .last_battery_check
                    .map(|t| now.duration_since(t) >= Duration::from_secs(2))
                    .unwrap_or(true);

            if need_batt {
                let mut batt_info = XINPUT_BATTERY_INFORMATION::default();
                let res = unsafe {
                    XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut batt_info)
                };

                if let Some((connection, battery_percent, charging_state)) = interpret_battery(
                    res == ERROR_SUCCESS.0,
                    &batt_info,
                    self.slots[slot_idx].battery_percent,
                ) {
                    self.slots[slot_idx].connection = connection;
                    self.slots[slot_idx].battery_percent = battery_percent;
                    self.slots[slot_idx].charging_state = charging_state;
                }
                self.slots[slot_idx].last_battery_check = Some(now);
            }

            let gp = state.Gamepad;
            // Y-Achse in XInput zeigt nach oben (+), für einheitliches 2D-Radar invertieren wir Y wie bei HID
            let lx = normalize_i16_axis(gp.sThumbLX);
            let ly = -normalize_i16_axis(gp.sThumbLY);
            let rx = normalize_i16_axis(gp.sThumbRX);
            let ry = -normalize_i16_axis(gp.sThumbRY);

            let lt = (gp.bLeftTrigger as f32 / 255.0).clamp(0.0, 1.0);
            let rt = (gp.bRightTrigger as f32 / 255.0).clamp(0.0, 1.0);

            let mut pressed_ids = Vec::new();
            let mut labels = Vec::new();
            let mask = gp.wButtons.0;

            if (mask & XINPUT_GAMEPAD_DPAD_UP.0) != 0 {
                pressed_ids.push("DPAD_UP".to_string());
                labels.push("Steuerkreuz Oben");
            }
            if (mask & XINPUT_GAMEPAD_DPAD_DOWN.0) != 0 {
                pressed_ids.push("DPAD_DOWN".to_string());
                labels.push("Steuerkreuz Unten");
            }
            if (mask & XINPUT_GAMEPAD_DPAD_LEFT.0) != 0 {
                pressed_ids.push("DPAD_LEFT".to_string());
                labels.push("Steuerkreuz Links");
            }
            if (mask & XINPUT_GAMEPAD_DPAD_RIGHT.0) != 0 {
                pressed_ids.push("DPAD_RIGHT".to_string());
                labels.push("Steuerkreuz Rechts");
            }
            if (mask & XINPUT_GAMEPAD_START.0) != 0 {
                pressed_ids.push("MENU".to_string());
                labels.push("Menü");
            }
            if (mask & XINPUT_GAMEPAD_BACK.0) != 0 {
                pressed_ids.push("VIEW".to_string());
                labels.push("Ansicht");
            }
            if (mask & XINPUT_GAMEPAD_LEFT_THUMB.0) != 0 {
                pressed_ids.push("LS".to_string());
                labels.push("LS (L3)");
            }
            if (mask & XINPUT_GAMEPAD_RIGHT_THUMB.0) != 0 {
                pressed_ids.push("RS".to_string());
                labels.push("RS (R3)");
            }
            if (mask & XINPUT_GAMEPAD_LEFT_SHOULDER.0) != 0 {
                pressed_ids.push("LB".to_string());
                labels.push("LB");
            }
            if (mask & XINPUT_GAMEPAD_RIGHT_SHOULDER.0) != 0 {
                pressed_ids.push("RB".to_string());
                labels.push("RB");
            }
            if (mask & XINPUT_GAMEPAD_A.0) != 0 {
                pressed_ids.push("A".to_string());
                labels.push("A");
            }
            if (mask & XINPUT_GAMEPAD_B.0) != 0 {
                pressed_ids.push("B".to_string());
                labels.push("B");
            }
            if (mask & XINPUT_GAMEPAD_X.0) != 0 {
                pressed_ids.push("X".to_string());
                labels.push("X");
            }
            if (mask & XINPUT_GAMEPAD_Y.0) != 0 {
                pressed_ids.push("Y".to_string());
                labels.push("Y");
            }
            if lt > 0.45 {
                pressed_ids.push("LT".to_string());
                labels.push("LT");
            }
            if rt > 0.45 {
                pressed_ids.push("RT".to_string());
                labels.push("RT");
            }

            controllers.push(XInputControllerReading {
                slot,
                id: format!("XINPUT-SLOT-{}", slot + 1),
                name: format!("Xbox Controller #{}", slot + 1),
                connection: self.slots[slot_idx].connection,
                battery_percent: self.slots[slot_idx].battery_percent,
                is_exact_percent: false,
                charging_state: self.slots[slot_idx].charging_state,
                left_stick: (lx, ly),
                right_stick: (rx, ry),
                left_trigger: lt,
                right_trigger: rt,
                active_buttons: if labels.is_empty() {
                    "Keine".to_string()
                } else {
                    labels.join(" + ")
                },
                pressed_buttons: pressed_ids,
            });
        }

        // Ladezustand aus Windows.Gaming.Input ergänzen. Eine sichere Zuordnung zum
        // XInput-Slot gibt es nicht, daher nur bei genau einem Xbox-Controller.
        if !controllers.is_empty() {
            let due = force_rescan
                || self
                    .last_wgi_check
                    .map_or(true, |t| now.duration_since(t) >= Duration::from_secs(2));
            if due {
                self.wgi_cache = wgi_xbox_batteries();
                self.last_wgi_check = Some(now);
            }
            if let ([reading], [(pct, state)]) = (controllers.as_mut_slice(), self.wgi_cache.as_slice()) {
                reading.charging_state = *state;
                if let Some(p) = pct {
                    reading.battery_percent = *p;
                    self.slots[reading.slot as usize].battery_percent = *p;
                }
            }
        }

        controllers
    }

    /// Setzt die Vibration der Rumble-Motoren über Win32 XInputSetState.
    /// left_speed: Schweres Bass-Rumpeln (0..65535)
    /// right_speed: Feiner Hochfrequenz-Buzz (0..65535)
    pub fn set_rumble(&mut self, slot: u32, left_speed: u16, right_speed: u16) -> Result<(), String> {
        let vib = XINPUT_VIBRATION {
            wLeftMotorSpeed: left_speed,
            wRightMotorSpeed: right_speed,
        };
        let res = unsafe { XInputSetState(slot, &vib) };
        if res == ERROR_SUCCESS.0 {
            Ok(())
        } else {
            Err(format!("XInputSetState fehlgeschlagen mit Fehlercode: {}", res))
        }
    }
}

fn normalize_i16_axis(val: i16) -> f32 {
    if val >= 0 {
        (val as f32 / 32767.0).clamp(-1.0, 1.0)
    } else {
        (val as f32 / 32768.0).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::XboxController::BATTERY_TYPE_NIMH;

    fn info(kind: windows::Win32::UI::Input::XboxController::BATTERY_TYPE, level: windows::Win32::UI::Input::XboxController::BATTERY_LEVEL) -> XINPUT_BATTERY_INFORMATION {
        XINPUT_BATTERY_INFORMATION { BatteryType: kind, BatteryLevel: level }
    }

    #[test]
    fn kabel_behaelt_letzten_wert_und_laedt() {
        let r = interpret_battery(true, &info(BATTERY_TYPE_WIRED, BATTERY_LEVEL_FULL), 60);
        assert_eq!(r, Some((ConnectionKind::Usb, 60, ChargingState::Charging)));
    }

    #[test]
    fn fehler_oder_getrennt_wird_ignoriert() {
        assert_eq!(interpret_battery(false, &info(BATTERY_TYPE_NIMH, BATTERY_LEVEL_EMPTY), 60), None);
        assert_eq!(interpret_battery(true, &info(BATTERY_TYPE_DISCONNECTED, BATTERY_LEVEL_EMPTY), 60), None);
        assert_eq!(interpret_battery(true, &info(BATTERY_TYPE_UNKNOWN, BATTERY_LEVEL_EMPTY), 60), None);
    }

    #[test]
    fn wgi_status_wird_uebernommen() {
        assert_eq!(interpret_wgi(BatteryStatus::Charging, Some(600), Some(1000)), Some((Some(60), ChargingState::Charging)));
        assert_eq!(interpret_wgi(BatteryStatus::Discharging, Some(250), Some(1000)), Some((Some(25), ChargingState::Discharging)));
        assert_eq!(interpret_wgi(BatteryStatus::Idle, Some(1000), Some(1000)), Some((Some(100), ChargingState::Full)));
        assert_eq!(interpret_wgi(BatteryStatus::Idle, Some(900), Some(1000)), Some((Some(90), ChargingState::Charging)));
        assert_eq!(interpret_wgi(BatteryStatus::Charging, None, None), Some((None, ChargingState::Charging)));
        assert_eq!(interpret_wgi(BatteryStatus::NotPresent, Some(1), Some(1)), None);
    }

    #[test]
    fn drahtlos_wird_in_stufen_gemeldet() {
        let r = interpret_battery(true, &info(BATTERY_TYPE_NIMH, BATTERY_LEVEL_MEDIUM), 100);
        assert_eq!(r, Some((ConnectionKind::XboxWirelessAdapter, 60, ChargingState::Discharging)));
    }
}
