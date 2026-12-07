use crate::models::{ChargingState, ConnectionKind, ControllerKind, ImuReading};
use hidapi::{HidApi, HidDevice};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const SONY_VID: u16 = 0x054C;
pub const PID_DUALSENSE: u16 = 0x0CE6;
pub const PID_DUALSENSE_EDGE: u16 = 0x0DF2;
pub const PID_DUALSHOCK4_V1: u16 = 0x05C4;
pub const PID_DUALSHOCK4_V2: u16 = 0x09CC;

pub const NINTENDO_VID: u16 = 0x057E;
pub const PID_SWITCH_PRO: u16 = 0x2009;

#[derive(Debug, Clone)]
pub struct HidControllerReading {
    pub id: String,
    pub name: String,
    pub kind: ControllerKind,
    pub connection: ConnectionKind,
    pub battery_percent: u8,
    pub charging_state: ChargingState,
    pub left_stick: (f32, f32),
    pub right_stick: (f32, f32),
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub active_buttons: String,
    pub pressed_buttons: Vec<String>,
    pub imu: ImuReading,
    pub mac_address: Option<String>,
    pub polling_hz: f32,
    pub latency_ms: f32,
    /// Stick-Werte ALLER seit dem letzten Tick empfangenen Pakete (lx, ly, rx, ry).
    pub stick_samples: Vec<[f32; 4]>,
}

#[derive(Debug, Clone)]
pub struct DualSenseActuatorState {
    pub motor_left: u8,
    pub motor_right: u8,
    pub left_trigger_mode: u8,
    pub left_trigger_params: [u8; 10],
    pub right_trigger_mode: u8,
    pub right_trigger_params: [u8; 10],
    pub lightbar_rgb: (u8, u8, u8),
    pub player_leds: u8,
}

impl Default for DualSenseActuatorState {
    fn default() -> Self {
        Self {
            motor_left: 0,
            motor_right: 0,
            left_trigger_mode: 0,
            left_trigger_params: [0u8; 10],
            right_trigger_mode: 0,
            right_trigger_params: [0u8; 10],
            lightbar_rgb: (0, 114, 206), // PlayStation Blue
            player_leds: 0x04,           // Player 1 (center LED)
        }
    }
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            if (c & 1) != 0 {
                c = 0xEDB8_8320 ^ (c >> 1);
            } else {
                c >>= 1;
            }
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

pub fn dualsense_bt_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    crc = CRC32_TABLE[((crc ^ 0xA2) & 0xFF) as usize] ^ (crc >> 8);
    for &byte in data {
        crc = CRC32_TABLE[((crc ^ (byte as u32)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

struct CachedHidController {
    id: String,
    kind: ControllerKind,
    is_bt_path: bool,
    device: HidDevice,
    actuator_state: DualSenseActuatorState,
    last_reading: HidControllerReading,
    last_packet_at: Instant,
    smoothed_ms: f32,
    /// Exakte Paketrate: Pakete im laufenden Messfenster
    rate_window_start: Instant,
    rate_window_packets: u32,
    measured_hz: Option<f32>,
    mac_address: Option<String>,
    /// Firmware 2.21+: Vibration über flag2-Bit "vibration v2" statt über flag0.
    vibration_v2: bool,
}

// Offsets innerhalb von `dualsense_output_report_common` (Linux hid-playstation).
// USB-Report 0x02: common beginnt bei Byte 1. BT-Report 0x31: common beginnt bei Byte 2
// (Byte 1 = 0x02, wie SDL/Steam).
const DS_COMMON_VALID_FLAG0: usize = 0;
const DS_COMMON_VALID_FLAG1: usize = 1;
const DS_COMMON_MOTOR_RIGHT: usize = 2;
const DS_COMMON_MOTOR_LEFT: usize = 3;
const DS_COMMON_RIGHT_TRIGGER: usize = 10; // Modus, danach 10 Parameter-Bytes
const DS_COMMON_LEFT_TRIGGER: usize = 21; // Modus, danach 10 Parameter-Bytes
const DS_COMMON_VALID_FLAG2: usize = 38;
const DS_COMMON_LED_BRIGHTNESS: usize = 42;
const DS_COMMON_PLAYER_LEDS: usize = 43;
const DS_COMMON_LIGHTBAR_RGB: usize = 44; // R, G, B

// valid_flag0: nur Vibration + Trigger. Bits 4..7 (Kopfhörer-/Lautsprecher-/Mikrofon-
// Lautstärke, Audio-Flags) bleiben bewusst aus – sonst würden sie mit 0 überschrieben.
const DS_FLAG0_COMPATIBLE_VIBRATION: u8 = 0x01;
const DS_FLAG0_HAPTICS_SELECT: u8 = 0x02;
const DS_FLAG0_RIGHT_TRIGGER: u8 = 0x04;
const DS_FLAG0_LEFT_TRIGGER: u8 = 0x08;
// valid_flag1: nur Lightbar-Farbe + Player-LEDs. Mute-LED und Power-Save bleiben unangetastet.
const DS_FLAG1_LIGHTBAR: u8 = 0x04;
const DS_FLAG1_PLAYER_INDICATOR: u8 = 0x10;
// valid_flag2: Firmware ab 2.21 nimmt Vibration nur noch über dieses Bit an ("vibration v2").
// Das Lightbar-Setup-Bit wird bewusst NICHT gesetzt: lightbar_setup 0x02 blendet die Lightbar aus.
const DS_FLAG2_COMPATIBLE_VIBRATION2: u8 = 0x04;
/// Ab dieser Firmware-Update-Version (2.21) gilt "vibration v2" (wie im Linux-Treiber).
const DS_VIBRATION_V2_MIN_UPDATE_VERSION: u16 = 0x0215;

/// Liest die Firmware-Update-Version (Feature-Report 0x20, LE16 an Byte 44) und entscheidet,
/// ob das Vibrations-Flag v2 nötig ist. Ohne Antwort wird von aktueller Firmware ausgegangen.
fn dualsense_uses_vibration_v2(device: &HidDevice) -> bool {
    let mut buf = [0u8; 64];
    buf[0] = 0x20;
    match device.get_feature_report(&mut buf) {
        Ok(n) if n >= 46 => {
            u16::from_le_bytes([buf[44], buf[45]]) >= DS_VIBRATION_V2_MIN_UPDATE_VERSION
        }
        _ => true,
    }
}

/// Baut den kompletten DualSense-Output-Report (USB 0x02 mit 64 Byte, BT 0x31 mit 78 Byte inkl. CRC).
pub fn build_dualsense_output_report(
    s: &DualSenseActuatorState,
    is_bt: bool,
    vibration_v2: bool,
) -> Vec<u8> {
    let (mut buf, base) = if is_bt {
        let mut b = vec![0u8; 78];
        // Wie SDL/Steam: Byte 1 = 0x02, der common-Block beginnt direkt bei Byte 2.
        // (Linux nutzt alternativ seq<<4 + Tag-Byte 0x10 und common ab Byte 3 – eine
        // Mischung aus beiden verschiebt alle Felder um ein Byte.)
        b[0] = 0x31;
        b[1] = 0x02;
        (b, 2usize)
    } else {
        let mut b = vec![0u8; 64];
        b[0] = 0x02;
        (b, 1usize)
    };

    // Wie Linux: alte Firmware -> Vibrations-Bit in flag0, ab 2.21 -> Bit in flag2
    let vib_v1 = if vibration_v2 { 0 } else { DS_FLAG0_COMPATIBLE_VIBRATION };
    buf[base + DS_COMMON_VALID_FLAG0] =
        vib_v1 | DS_FLAG0_HAPTICS_SELECT | DS_FLAG0_RIGHT_TRIGGER | DS_FLAG0_LEFT_TRIGGER;
    if vibration_v2 {
        buf[base + DS_COMMON_VALID_FLAG2] = DS_FLAG2_COMPATIBLE_VIBRATION2;
    }
    buf[base + DS_COMMON_VALID_FLAG1] = DS_FLAG1_LIGHTBAR | DS_FLAG1_PLAYER_INDICATOR;
    buf[base + DS_COMMON_MOTOR_RIGHT] = s.motor_right;
    buf[base + DS_COMMON_MOTOR_LEFT] = s.motor_left;

    let rt = base + DS_COMMON_RIGHT_TRIGGER;
    buf[rt] = s.right_trigger_mode;
    buf[rt + 1..rt + 11].copy_from_slice(&s.right_trigger_params);
    let lt = base + DS_COMMON_LEFT_TRIGGER;
    buf[lt] = s.left_trigger_mode;
    buf[lt + 1..lt + 11].copy_from_slice(&s.left_trigger_params);

    // lightbar_setup (Byte 41) bleibt 0: Wert 0x02 würde die Lightbar ausblenden.
    buf[base + DS_COMMON_LED_BRIGHTNESS] = 0x00;
    buf[base + DS_COMMON_PLAYER_LEDS] = s.player_leds;
    let rgb = base + DS_COMMON_LIGHTBAR_RGB;
    buf[rgb] = s.lightbar_rgb.0;
    buf[rgb + 1] = s.lightbar_rgb.1;
    buf[rgb + 2] = s.lightbar_rgb.2;

    if is_bt {
        let crc = dualsense_bt_crc32(&buf[0..74]);
        buf[74..78].copy_from_slice(&crc.to_le_bytes());
    }
    buf
}

// --- Adaptive Trigger: Zonenformat (10 Zonen à 10 % Weg, Kraft 1..8 als 3 Bit pro Zone) ---
pub const TRIGGER_MODE_OFF: u8 = 0x05;
pub const TRIGGER_MODE_FEEDBACK: u8 = 0x21;
pub const TRIGGER_MODE_WEAPON: u8 = 0x25;
pub const TRIGGER_MODE_VIBRATION: u8 = 0x26;

/// Aktive Zonen (16 Bit) und Kraft pro Zone (je 3 Bit, 32 Bit) ab `start` bis Zone 9.
fn trigger_zones(start: u8, strength_at: impl Fn(u8) -> u8) -> (u16, u32) {
    let mut active = 0u16;
    let mut forces = 0u32;
    for zone in start.min(9)..10 {
        let s = strength_at(zone).clamp(1, 8);
        forces |= ((s - 1) as u32 & 0x07) << (3 * zone as u32);
        active |= 1 << zone;
    }
    (active, forces)
}

fn zone_params(active: u16, forces: u32) -> [u8; 10] {
    let mut p = [0u8; 10];
    p[0..2].copy_from_slice(&active.to_le_bytes());
    p[2..6].copy_from_slice(&forces.to_le_bytes());
    p
}

/// Gleichmäßiger Widerstand ab Zone `start` (0..9) mit Kraft 1..8.
pub fn trigger_feedback(start: u8, strength: u8) -> (u8, [u8; 10]) {
    let (a, f) = trigger_zones(start, |_| strength);
    (TRIGGER_MODE_FEEDBACK, zone_params(a, f))
}

/// Ansteigender Widerstand (Bogen spannen): von Kraft 1 bei `start` bis `max` bei Zone 9.
pub fn trigger_slope(start: u8, max: u8) -> (u8, [u8; 10]) {
    let start = start.min(9);
    let span = (9 - start).max(1) as u16;
    let max = max.clamp(1, 8) as u16;
    let (a, f) = trigger_zones(start, |z| (1 + (max - 1) * (z - start) as u16 / span) as u8);
    (TRIGGER_MODE_FEEDBACK, zone_params(a, f))
}

/// Druckpunkt mit Snap: Widerstand zwischen Zone `start` (2..7) und `end` (start+1..8).
pub fn trigger_weapon(start: u8, end: u8, strength: u8) -> (u8, [u8; 10]) {
    let start = start.clamp(2, 7);
    let end = end.clamp(start + 1, 8);
    let zones: u16 = (1 << start) | (1 << end);
    let mut p = [0u8; 10];
    p[0..2].copy_from_slice(&zones.to_le_bytes());
    p[2] = strength.clamp(1, 8) - 1;
    (TRIGGER_MODE_WEAPON, p)
}

/// Rattern ab Zone `start` mit Stärke 1..8 und Frequenz in Hz.
pub fn trigger_vibration(start: u8, amplitude: u8, frequency_hz: u8) -> (u8, [u8; 10]) {
    let (a, f) = trigger_zones(start, |_| amplitude);
    let mut p = zone_params(a, f);
    p[8] = frequency_hz.max(1);
    (TRIGGER_MODE_VIBRATION, p)
}

impl CachedHidController {
    pub fn apply_actuator_state(&mut self) -> Result<(), String> {
        if !matches!(self.kind, ControllerKind::DualSense | ControllerKind::DualSenseEdge) {
            // DS4 / Switch Pro verwenden ein anderes Output-Format (DS4: 0x05 USB / 0x11 BT).
            return Err(format!(
                "Vibration/Trigger/Lightbar für {} noch nicht unterstützt",
                self.kind.label()
            ));
        }
        let buf =
            build_dualsense_output_report(&self.actuator_state, self.is_bt_path, self.vibration_v2);
        self.device.write(&buf).map_err(|e| {
            let path = if self.is_bt_path { "BT" } else { "USB" };
            format!("DualSense {path} write failed: {e}")
        })?;
        Ok(())
    }
}

/// Ermittelt eine persistente, eindeutige Hardware-Identifikations-ID für den Controller.
/// Fragt bevorzugt die physische Bluetooth-MAC-Adresse über Feature Reports (0x09 bei DualSense / 0x12 bei DS4)
/// ab, sodass der Controller sowohl per USB als auch per Bluetooth dieselbe Identität behält!
fn detect_unique_controller_id(
    device: &hidapi::HidDevice,
    dev_info: &hidapi::DeviceInfo,
    kind: ControllerKind,
    is_bt_path: bool,
) -> (String, Option<String>) {
    // 1. DualSense / Edge: Feature Report 0x09 liefert die physische Bluetooth-MAC-Adresse des Controllers
    if kind == ControllerKind::DualSense || kind == ControllerKind::DualSenseEdge {
        let mut buf = [0u8; 64];
        buf[0] = 0x09;
        if let Ok(len) = device.get_feature_report(&mut buf) {
            if len >= 7 && (buf[1] != 0 || buf[2] != 0 || buf[3] != 0 || buf[4] != 0) {
                let mac = format!(
                    "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    buf[6], buf[5], buf[4], buf[3], buf[2], buf[1]
                );
                let prefix = if kind == ControllerKind::DualSenseEdge {
                    "DUALSENSE-EDGE"
                } else {
                    "DUALSENSE"
                };
                return (format!("{}-{}", prefix, mac), Some(mac));
            }
        }
    }

    // 2. DualShock 4: Feature Report 0x12 liefert die MAC-Adresse
    if kind == ControllerKind::DualShock4 {
        let mut buf = [0u8; 64];
        buf[0] = 0x12;
        if let Ok(len) = device.get_feature_report(&mut buf) {
            if len >= 7 && (buf[1] != 0 || buf[2] != 0 || buf[3] != 0 || buf[4] != 0) {
                let mac = format!(
                    "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    buf[6], buf[5], buf[4], buf[3], buf[2], buf[1]
                );
                return (format!("DUALSHOCK4-{}", mac), Some(mac));
            }
        }
    }

    // 3. Seriennummer vom Windows HID-Treiber prüfen (oft 12 Hex-Zeichen der MAC)
    if let Some(serial) = dev_info.serial_number().filter(|s| !s.is_empty()) {
        let clean = serial.trim();
        if clean.len() == 12 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
            let mac = format!(
                "{}:{}:{}:{}:{}:{}",
                &clean[0..2].to_uppercase(),
                &clean[2..4].to_uppercase(),
                &clean[4..6].to_uppercase(),
                &clean[6..8].to_uppercase(),
                &clean[8..10].to_uppercase(),
                &clean[10..12].to_uppercase()
            );
            let prefix = match kind {
                ControllerKind::DualSense => "DUALSENSE",
                ControllerKind::DualSenseEdge => "DUALSENSE-EDGE",
                ControllerKind::DualShock4 => "DUALSHOCK4",
                ControllerKind::SwitchPro => "SWITCHPRO",
                _ => "HID",
            };
            return (format!("{}-{}", prefix, mac), Some(mac));
        } else if clean.contains(':') || clean.contains('-') {
            let mac = clean.replace('-', ":").to_uppercase();
            let prefix = match kind {
                ControllerKind::DualSense => "DUALSENSE",
                ControllerKind::DualSenseEdge => "DUALSENSE-EDGE",
                ControllerKind::DualShock4 => "DUALSHOCK4",
                ControllerKind::SwitchPro => "SWITCHPRO",
                _ => "HID",
            };
            return (format!("{}-{}", prefix, mac), Some(mac));
        }
    }

    // 4. Prüfen ob Bluetooth MAC im Pfad steht (z. B. DEV(C87F54318A99))
    let path_str = dev_info.path().to_string_lossy().to_uppercase();
    if let Some(pos) = path_str.find("DEV(") {
        let after = &path_str[pos + 4..];
        if let Some(end) = after.find(')') {
            let hex = &after[..end];
            if hex.len() == 12 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                let mac = format!(
                    "{}:{}:{}:{}:{}:{}",
                    &hex[0..2], &hex[2..4], &hex[4..6], &hex[6..8], &hex[8..10], &hex[10..12]
                );
                let prefix = match kind {
                    ControllerKind::DualSense => "DUALSENSE",
                    ControllerKind::DualSenseEdge => "DUALSENSE-EDGE",
                    ControllerKind::DualShock4 => "DUALSHOCK4",
                    _ => "HID",
                };
                return (format!("{}-{}", prefix, mac), Some(mac));
            }
        }
    }

    // 5. USB Device Instance ID aus Pfad extrahieren (zwischen den Rautenzeichen '#')
    let parts: Vec<&str> = path_str.split('#').collect();
    if parts.len() >= 3 && !parts[2].is_empty() {
        let inst = parts[2].replace('&', "-");
        let prefix = match kind {
            ControllerKind::DualSense => "DUALSENSE-USB",
            ControllerKind::DualSenseEdge => "DUALSENSE-EDGE-USB",
            ControllerKind::DualShock4 => "DUALSHOCK4-USB",
            ControllerKind::SwitchPro => "SWITCHPRO-USB",
            _ => "HID",
        };
        return (format!("{}-{}", prefix, inst), None);
    }

    let suffix = if is_bt_path { "BT" } else { "USB" };
    (
        format!(
            "HID-{:04X}-{:04X}-{}",
            dev_info.vendor_id(),
            dev_info.product_id(),
            suffix
        ),
        None,
    )
}

/// Persistenter, nicht-blockierender HID-Manager für 250+ Hz Echtzeit-Abfragen ohne SetupAPI-Overhead.
#[derive(Default)]
pub struct SonyHidManager {
    devices: HashMap<String, CachedHidController>,
    last_enumeration: Option<Instant>,
}

impl SonyHidManager {
    pub fn new() -> Self {
        Self {
            devices: HashMap::new(),
            last_enumeration: None,
        }
    }

    /// Liest alle geöffneten HID-Controller nicht-blockierend in Echtzeit (< 0.1 ms) aus
    /// und sucht nur alle 2.5 Sekunden (oder bei `force_rescan`) nach neu verbundenen Geräten.
    pub fn poll(&mut self, api: &mut HidApi, force_rescan: bool) -> Vec<HidControllerReading> {
        let now = Instant::now();
        let should_enumerate = force_rescan
            || self.devices.is_empty()
                && self
                    .last_enumeration
                    .map(|t| now.duration_since(t) >= Duration::from_millis(800))
                    .unwrap_or(true)
            || self
                .last_enumeration
                .map(|t| now.duration_since(t) >= Duration::from_millis(2500))
                .unwrap_or(true);

        if should_enumerate {
            self.enumerate_new_devices(api, now);
            self.last_enumeration = Some(now);
        }

        let mut disconnected_ids = Vec::new();
        let mut results = Vec::with_capacity(self.devices.len());
        let mut buf = [0u8; 128];

        for (id, entry) in &mut self.devices {
            let mut packets_in_tick = 0u32;
            let mut latest_len = 0usize;
            let mut latest_buf = [0u8; 128];
            let mut read_err = false;
            let mut stick_samples: Vec<[f32; 4]> = Vec::new();

            // Alle im Windows-HID-Ringpuffer liegenden Pakete nicht-blockierend leeren.
            // Angezeigt wird das neueste, die Stick-Werte ALLER Pakete gehen in den Kreis-Test.
            loop {
                match entry.device.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        packets_in_tick += 1;
                        latest_len = n;
                        latest_buf[..n].copy_from_slice(&buf[..n]);
                        if n >= 9 {
                            if let Some(r) = parse_controller_report(
                                &entry.id,
                                entry.kind,
                                entry.is_bt_path,
                                &buf[..n],
                            ) {
                                stick_samples.push([
                                    r.left_stick.0,
                                    r.left_stick.1,
                                    r.right_stick.0,
                                    r.right_stick.1,
                                ]);
                            }
                        }
                        // Sicherheits-Obergrenze pro Tick (Windows puffert standardmäßig 32 Pakete)
                        if packets_in_tick >= 64 {
                            break;
                        }
                    }
                    Err(_) => {
                        read_err = true;
                        break;
                    }
                }
            }

            if read_err || now.duration_since(entry.last_packet_at) > Duration::from_millis(2200) {
                disconnected_ids.push(id.clone());
                continue;
            }

            if latest_len >= 9 {
                let dt_ms = (now.duration_since(entry.last_packet_at).as_secs_f32() * 1000.0
                    / packets_in_tick.max(1) as f32)
                    .clamp(0.5, 250.0);
                entry.last_packet_at = now;
                entry.smoothed_ms = entry.smoothed_ms * 0.82 + dt_ms * 0.18;
                // Exakte Rate: gezählte Pakete pro Messfenster (>= 500 ms) statt Schätzung
                entry.rate_window_packets += packets_in_tick;
                let window = now.duration_since(entry.rate_window_start).as_secs_f32();
                if window >= 0.5 {
                    entry.measured_hz = Some(entry.rate_window_packets as f32 / window);
                    entry.rate_window_packets = 0;
                    entry.rate_window_start = now;
                }
                let hz = entry
                    .measured_hz
                    .unwrap_or(1000.0 / entry.smoothed_ms)
                    .clamp(1.0, 2000.0);

                // Falls der Bluetooth-Controller zwischendurch noch ein kurzes 0x01-Paket schickt,
                // einmalig Feature-Report 0x05 anfordern.
                if latest_buf[0] == 0x01 && (latest_len < 50 || entry.is_bt_path) {
                    unlock_bluetooth_extended_reports(&entry.device, entry.kind);
                }

                if let Some(mut reading) = parse_controller_report(
                    &entry.id,
                    entry.kind,
                    entry.is_bt_path,
                    &latest_buf[..latest_len],
                ) {
                    // Falls zwischendurch ein kurzes BT-0x01-Paket ohne Batterie-Byte ankam,
                    // letzten echten Akkustand beibehalten statt einen Fantasiewert einzutragen.
                    if latest_buf[0] == 0x01 && latest_len < 50 && entry.is_bt_path {
                        reading.battery_percent = entry.last_reading.battery_percent;
                        reading.charging_state = entry.last_reading.charging_state;
                    }
                    reading.polling_hz = hz;
                    reading.latency_ms = 1000.0 / hz;
                    reading.stick_samples = std::mem::take(&mut stick_samples);
                    reading.mac_address = entry.mac_address.clone();
                    entry.last_reading = reading;
                }
            }

            results.push(entry.last_reading.clone());
        }

        for id in disconnected_ids {
            self.devices.remove(&id);
        }

        results
    }

    fn enumerate_new_devices(&mut self, api: &mut HidApi, now: Instant) {
        let _ = api.refresh_devices();

        for dev_info in api.device_list() {
            let vid = dev_info.vendor_id();
            let pid = dev_info.product_id();

            let kind = match (vid, pid) {
                (SONY_VID, PID_DUALSENSE) => ControllerKind::DualSense,
                (SONY_VID, PID_DUALSENSE_EDGE) => ControllerKind::DualSenseEdge,
                (SONY_VID, PID_DUALSHOCK4_V1 | PID_DUALSHOCK4_V2) => ControllerKind::DualShock4,
                (NINTENDO_VID, PID_SWITCH_PRO) => ControllerKind::SwitchPro,
                _ => continue,
            };

            // Auf Windows meldet DualSense über USB mehrere HID-Interfaces (Audio, Vendor, Gamepad).
            // Nur das echte Gamepad-/Joystick-Interface (Usage Page 0x01, Usage 0x04/0x05) öffnen,
            // sofern der Treiber Usage-Infos liefert.
            let usage_page = dev_info.usage_page();
            let usage = dev_info.usage();
            if usage_page != 0 && usage_page != 0x01 {
                continue;
            }
            if usage != 0 && usage != 0x04 && usage != 0x05 {
                continue;
            }

            let path_str = dev_info.path().to_string_lossy().to_lowercase();
            let is_bt_path = path_str.contains("00001124") || path_str.contains("bth");

            let Ok(device) = dev_info.open_device(api) else {
                continue;
            };

            let (id, mac_address) = detect_unique_controller_id(&device, dev_info, kind, is_bt_path);

            // Falls dieser physische Controller bereits über denselben Pfad-Typ offen ist, überspringen.
            // Wechselt er jedoch zwischen Bluetooth und USB-Kabel (selbe MAC), übernehmen wir den neuen Pfad!
            if let Some(existing_entry) = self.devices.get(&id) {
                if existing_entry.is_bt_path == is_bt_path {
                    continue;
                }
                // USB hat bei gleichzeitigem Vorhandensein Vorrang (Kabel angesteckt)
                if !existing_entry.is_bt_path && is_bt_path {
                    continue;
                }
            }

            let mut buf = [0u8; 128];
            let Ok(mut bytes_read) = device.read_timeout(&mut buf, 30) else {
                continue;
            };

            if (bytes_read > 0 && buf[0] == 0x01 && (bytes_read < 50 || is_bt_path))
                || (bytes_read == 0 && is_bt_path)
            {
                unlock_bluetooth_extended_reports(&device, kind);
                if let Ok(n) = device.read_timeout(&mut buf, 45) {
                    bytes_read = n;
                }
            }

            if bytes_read < 9 {
                continue;
            }

            if let Some(mut initial_reading) =
                parse_controller_report(&id, kind, is_bt_path, &buf[..bytes_read])
            {
                let vibration_v2 = matches!(
                    kind,
                    ControllerKind::DualSense | ControllerKind::DualSenseEdge
                ) && dualsense_uses_vibration_v2(&device);
                let _ = device.set_blocking_mode(false);
                initial_reading.polling_hz = 250.0;
                initial_reading.latency_ms = 4.0;
                initial_reading.mac_address = mac_address.clone();

                self.devices.insert(
                    id.clone(),
                    CachedHidController {
                        id,
                        kind,
                        is_bt_path,
                        device,
                        actuator_state: DualSenseActuatorState::default(),
                        last_reading: initial_reading,
                        last_packet_at: now,
                        smoothed_ms: 4.0,
                        rate_window_start: now,
                        rate_window_packets: 0,
                        measured_hz: None,
                        mac_address,
                        vibration_v2,
                    },
                );
            }
        }
    }

    /// Setzt Vibration (Rumble) für DualSense / DualSense Edge Controller.
    /// left: Starkes Bass-Rumpeln (0..255)
    /// right: Feiner Hochfrequenz-Buzz (0..255)
    pub fn set_dualsense_rumble(&mut self, id: &str, left: u8, right: u8) -> Result<(), String> {
        let Some(entry) = self.devices.get_mut(id) else {
            return Err(format!("Controller {id} nicht gefunden"));
        };
        entry.actuator_state.motor_left = left;
        entry.actuator_state.motor_right = right;
        entry.apply_actuator_state()
    }

    /// Setzt Adaptive-Trigger-Effekte (Widerstand, Fester Anschlag, Schusswaffen-Klick, Vibration)
    /// trigger: "left", "right" oder "both"
    /// mode: 0x00 (Aus), 0x01 (Widerstand), 0x02 (Anschlag/Hair-Trigger), 0x25 (Waffe), 0x26/0x06 (Vibration)
    pub fn set_dualsense_trigger_effect(
        &mut self,
        id: &str,
        trigger: &str,
        mode: u8,
        params: [u8; 10],
    ) -> Result<(), String> {
        let Some(entry) = self.devices.get_mut(id) else {
            return Err(format!("Controller {id} nicht gefunden"));
        };
        if trigger == "left" || trigger == "both" {
            entry.actuator_state.left_trigger_mode = mode;
            entry.actuator_state.left_trigger_params = params;
        }
        if trigger == "right" || trigger == "both" {
            entry.actuator_state.right_trigger_mode = mode;
            entry.actuator_state.right_trigger_params = params;
        }
        entry.apply_actuator_state()
    }

    /// Setzt die RGB-Farbe der Touchpad-Lightbar beim DualSense.
    pub fn set_dualsense_lightbar(&mut self, id: &str, r: u8, g: u8, b: u8) -> Result<(), String> {
        let Some(entry) = self.devices.get_mut(id) else {
            return Err(format!("Controller {id} nicht gefunden"));
        };
        entry.actuator_state.lightbar_rgb = (r, g, b);
        entry.apply_actuator_state()
    }
}

fn parse_controller_report(
    id: &str,
    kind: ControllerKind,
    is_bt_path: bool,
    buf: &[u8],
) -> Option<HidControllerReading> {
    match kind {
        ControllerKind::DualSense | ControllerKind::DualSenseEdge => {
            parse_dualsense_report(id, kind, is_bt_path, buf)
        }
        ControllerKind::DualShock4 => parse_ds4_report(id, is_bt_path, buf),
        ControllerKind::SwitchPro => parse_switch_pro_report(id, buf),
        _ => None,
    }
}

/// Einmalige Hilfsfunktion für Unit-Tests.
pub fn poll_hid_controllers(api: &mut HidApi) -> Vec<HidControllerReading> {
    let mut mgr = SonyHidManager::new();
    mgr.poll(api, true)
}

/// Schaltet Sony Bluetooth-Controller vom 10-Byte-Simple-Mode (0x01) in den 78-Byte-Extended-Mode (0x31 / 0x11).
fn unlock_bluetooth_extended_reports(device: &HidDevice, kind: ControllerKind) {
    match kind {
        ControllerKind::DualSense | ControllerKind::DualSenseEdge => {
            let mut feat = [0u8; 41];
            feat[0] = 0x05;
            let _ = device.get_feature_report(&mut feat);
        }
        ControllerKind::DualShock4 => {
            let mut feat = [0u8; 37];
            feat[0] = 0x02;
            let _ = device.get_feature_report(&mut feat);
        }
        _ => {}
    }
}

fn normalize_u8_axis(raw: u8) -> f32 {
    ((raw as f32 - 127.5) / 127.5).clamp(-1.0, 1.0)
}

/// Parst den DualSense / DualSense Edge Input Report (USB 0x01 / Bluetooth 0x31 / Fallback BT 0x01).
fn parse_dualsense_report(
    id: &str,
    kind: ControllerKind,
    is_bt_path: bool,
    buf: &[u8],
) -> Option<HidControllerReading> {
    let report_id = buf[0];
    let (connection, offset, has_battery_byte) = if report_id == 0x01 && buf.len() >= 55 {
        (ConnectionKind::Usb, 0usize, true)
    } else if report_id == 0x31 && buf.len() >= 56 {
        // Bei BT-Report 0x31 liegt ein zusätzliches Header-Byte vor den Nutzdaten
        (ConnectionKind::BluetoothClassic, 1usize, true)
    } else if report_id == 0x01 && buf.len() >= 10 {
        // Fallback falls der erste Bluetooth-Paket-Frame noch im kurzen 0x01-Format ankam
        (
            if is_bt_path {
                ConnectionKind::BluetoothClassic
            } else {
                ConnectionKind::Usb
            },
            0usize,
            false,
        )
    } else {
        return None;
    };

    let lx = normalize_u8_axis(buf[1 + offset]);
    let ly = normalize_u8_axis(buf[2 + offset]);
    let rx = normalize_u8_axis(buf[3 + offset]);
    let ry = normalize_u8_axis(buf[4 + offset]);

    let l2 = (buf[5 + offset] as f32 / 255.0).clamp(0.0, 1.0);
    let r2 = (buf[6 + offset] as f32 / 255.0).clamp(0.0, 1.0);

    let btn_byte1 = buf.get(8 + offset).copied().unwrap_or(0);
    let btn_byte2 = buf.get(9 + offset).copied().unwrap_or(0);
    let btn_byte3 = buf.get(10 + offset).copied().unwrap_or(0);

    let mut pressed_ids = Vec::new();
    let mut labels = Vec::new();

    // D-Pad / Steuerkreuz (Bits 0..3 von btn_byte1)
    let dpad = btn_byte1 & 0x0F;
    match dpad {
        0 => {
            pressed_ids.push("DPAD_UP".to_string());
            labels.push("Steuerkreuz Oben");
        }
        1 => {
            pressed_ids.push("DPAD_UP".to_string());
            pressed_ids.push("DPAD_RIGHT".to_string());
            labels.push("Steuerkreuz Oben-Rechts");
        }
        2 => {
            pressed_ids.push("DPAD_RIGHT".to_string());
            labels.push("Steuerkreuz Rechts");
        }
        3 => {
            pressed_ids.push("DPAD_DOWN".to_string());
            pressed_ids.push("DPAD_RIGHT".to_string());
            labels.push("Steuerkreuz Unten-Rechts");
        }
        4 => {
            pressed_ids.push("DPAD_DOWN".to_string());
            labels.push("Steuerkreuz Unten");
        }
        5 => {
            pressed_ids.push("DPAD_DOWN".to_string());
            pressed_ids.push("DPAD_LEFT".to_string());
            labels.push("Steuerkreuz Unten-Links");
        }
        6 => {
            pressed_ids.push("DPAD_LEFT".to_string());
            labels.push("Steuerkreuz Links");
        }
        7 => {
            pressed_ids.push("DPAD_UP".to_string());
            pressed_ids.push("DPAD_LEFT".to_string());
            labels.push("Steuerkreuz Oben-Links");
        }
        _ => {}
    }

    // Aktionstasten (Bits 4..7 von btn_byte1)
    if (btn_byte1 & 0x10) != 0 {
        pressed_ids.push("SQUARE".to_string());
        labels.push("Quadrat");
    }
    if (btn_byte1 & 0x20) != 0 {
        pressed_ids.push("CROSS".to_string());
        labels.push("Kreuz");
    }
    if (btn_byte1 & 0x40) != 0 {
        pressed_ids.push("CIRCLE".to_string());
        labels.push("Kreis");
    }
    if (btn_byte1 & 0x80) != 0 {
        pressed_ids.push("TRIANGLE".to_string());
        labels.push("Dreieck");
    }

    // Schultertasten, Menü & Stick-Clicks (btn_byte2)
    if (btn_byte2 & 0x01) != 0 {
        pressed_ids.push("L1".to_string());
        labels.push("L1");
    }
    if (btn_byte2 & 0x02) != 0 {
        pressed_ids.push("R1".to_string());
        labels.push("R1");
    }
    if (btn_byte2 & 0x04) != 0 || l2 > 0.45 {
        pressed_ids.push("L2".to_string());
        labels.push("L2");
    }
    if (btn_byte2 & 0x08) != 0 || r2 > 0.45 {
        pressed_ids.push("R2".to_string());
        labels.push("R2");
    }
    if (btn_byte2 & 0x10) != 0 {
        pressed_ids.push("CREATE".to_string());
        labels.push("Create");
    }
    if (btn_byte2 & 0x20) != 0 {
        pressed_ids.push("OPTIONS".to_string());
        labels.push("Options");
    }
    if (btn_byte2 & 0x40) != 0 {
        pressed_ids.push("L3".to_string());
        labels.push("L3");
    }
    if (btn_byte2 & 0x80) != 0 {
        pressed_ids.push("R3".to_string());
        labels.push("R3");
    }

    // PlayStation-, Touchpad- und Mute-Taste (btn_byte3)
    if (btn_byte3 & 0x01) != 0 {
        pressed_ids.push("PS".to_string());
        labels.push("PS");
    }
    if (btn_byte3 & 0x02) != 0 {
        pressed_ids.push("TOUCHPAD".to_string());
        labels.push("Touchpad");
    }
    if (btn_byte3 & 0x04) != 0 {
        pressed_ids.push("MUTE".to_string());
        labels.push("Mute");
    }

    let (battery_percent, charging_state) = if has_battery_byte {
        let batt_byte = buf[53 + offset];
        let raw_level = batt_byte & 0x0F;
        let raw_status = (batt_byte >> 4) & 0x0F;

        let state = match raw_status {
            0x0 => ChargingState::Discharging,
            0x1 => ChargingState::Charging,
            0x2 => ChargingState::Full,
            _ => ChargingState::Error,
        };

        let pct = if state == ChargingState::Full {
            100
        } else {
            (raw_level.min(10) * 10).max(if raw_level == 0 { 5 } else { 0 })
        };
        (pct, state)
    } else {
        (80, ChargingState::Discharging)
    };

    // 6-Achsen IMU Telemetrie (Gyroskop + Beschleunigungsmesser)
    let imu = if buf.len() >= 28 + offset {
        let gx_raw = i16::from_le_bytes([buf[16 + offset], buf[17 + offset]]);
        let gy_raw = i16::from_le_bytes([buf[18 + offset], buf[19 + offset]]);
        let gz_raw = i16::from_le_bytes([buf[20 + offset], buf[21 + offset]]);

        let ax_raw = i16::from_le_bytes([buf[22 + offset], buf[23 + offset]]);
        let ay_raw = i16::from_le_bytes([buf[24 + offset], buf[25 + offset]]);
        let az_raw = i16::from_le_bytes([buf[26 + offset], buf[27 + offset]]);

        let gx = (gx_raw as f32) / 1024.0;
        let gy = (gy_raw as f32) / 1024.0;
        let gz = (gz_raw as f32) / 1024.0;

        let ax = (ax_raw as f32) / 8192.0;
        let ay = (ay_raw as f32) / 8192.0;
        let az = (az_raw as f32) / 8192.0;

        let rad_to_deg = 180.0 / std::f32::consts::PI;
        // DualSense IMU Koordinatensystem:
        // Y = Vertikal (Normal zur Controlleroberfläche / Touchpad, +1G in Ruhe)
        // Z = Longitudinal (Längsachse / Triggers vs. Griffe, +Z zeigt zu L2/R2 Triggern)
        // X = Lateral (Querachse / Links-Rechts, +X zeigt zu den Aktionstasten)
        let pitch = az.atan2((ax * ax + ay * ay).sqrt().max(0.0001)) * rad_to_deg;
        let roll = (-ax).atan2(ay) * rad_to_deg;

        ImuReading {
            has_imu: true,
            pitch_deg: pitch.clamp(-90.0, 90.0),
            roll_deg: roll.clamp(-180.0, 180.0),
            yaw_dps: gy,
            accel_g: (ax, ay, az),
            gyro_dps: (gx, gy, gz),
        }
    } else {
        ImuReading::default()
    };

    Some(HidControllerReading {
        id: id.to_string(),
        name: kind.label().to_string(),
        kind,
        connection,
        battery_percent,
        charging_state,
        left_stick: (lx, ly),
        right_stick: (rx, ry),
        left_trigger: l2,
        right_trigger: r2,
        active_buttons: if labels.is_empty() {
            "Keine".to_string()
        } else {
            labels.join(" + ")
        },
        pressed_buttons: pressed_ids,
        imu,
        mac_address: None,
        polling_hz: 250.0,
        latency_ms: 4.0,
        stick_samples: Vec::new(),
    })
}

/// Parst den DualShock 4 Input Report (USB 0x01 / Bluetooth 0x11).
fn parse_ds4_report(id: &str, is_bt_path: bool, buf: &[u8]) -> Option<HidControllerReading> {
    let report_id = buf[0];
    let (connection, offset, has_batt) = if report_id == 0x01 && buf.len() >= 32 {
        (ConnectionKind::Usb, 0usize, true)
    } else if report_id == 0x11 && buf.len() >= 34 {
        (ConnectionKind::BluetoothClassic, 2usize, true)
    } else if report_id == 0x01 && buf.len() >= 10 {
        (
            if is_bt_path {
                ConnectionKind::BluetoothClassic
            } else {
                ConnectionKind::Usb
            },
            0usize,
            false,
        )
    } else {
        return None;
    };

    let lx = normalize_u8_axis(buf[1 + offset]);
    let ly = normalize_u8_axis(buf[2 + offset]);
    let rx = normalize_u8_axis(buf[3 + offset]);
    let ry = normalize_u8_axis(buf[4 + offset]);
    let l2 = (buf.get(8 + offset).copied().unwrap_or(0) as f32 / 255.0).clamp(0.0, 1.0);
    let r2 = (buf.get(9 + offset).copied().unwrap_or(0) as f32 / 255.0).clamp(0.0, 1.0);

    let btn_byte1 = buf.get(5 + offset).copied().unwrap_or(0);
    let btn_byte2 = buf.get(6 + offset).copied().unwrap_or(0);
    let btn_byte3 = buf.get(7 + offset).copied().unwrap_or(0);

    let mut pressed_ids = Vec::new();
    let mut labels = Vec::new();

    let dpad = btn_byte1 & 0x0F;
    match dpad {
        0 => { pressed_ids.push("DPAD_UP".to_string()); labels.push("Steuerkreuz Oben"); }
        1 => { pressed_ids.push("DPAD_UP".to_string()); pressed_ids.push("DPAD_RIGHT".to_string()); labels.push("Steuerkreuz Oben-Rechts"); }
        2 => { pressed_ids.push("DPAD_RIGHT".to_string()); labels.push("Steuerkreuz Rechts"); }
        3 => { pressed_ids.push("DPAD_DOWN".to_string()); pressed_ids.push("DPAD_RIGHT".to_string()); labels.push("Steuerkreuz Unten-Rechts"); }
        4 => { pressed_ids.push("DPAD_DOWN".to_string()); labels.push("Steuerkreuz Unten"); }
        5 => { pressed_ids.push("DPAD_DOWN".to_string()); pressed_ids.push("DPAD_LEFT".to_string()); labels.push("Steuerkreuz Unten-Links"); }
        6 => { pressed_ids.push("DPAD_LEFT".to_string()); labels.push("Steuerkreuz Links"); }
        7 => { pressed_ids.push("DPAD_UP".to_string()); pressed_ids.push("DPAD_LEFT".to_string()); labels.push("Steuerkreuz Oben-Links"); }
        _ => {}
    }

    if (btn_byte1 & 0x10) != 0 { pressed_ids.push("SQUARE".to_string()); labels.push("Quadrat"); }
    if (btn_byte1 & 0x20) != 0 { pressed_ids.push("CROSS".to_string()); labels.push("Kreuz"); }
    if (btn_byte1 & 0x40) != 0 { pressed_ids.push("CIRCLE".to_string()); labels.push("Kreis"); }
    if (btn_byte1 & 0x80) != 0 { pressed_ids.push("TRIANGLE".to_string()); labels.push("Dreieck"); }

    if (btn_byte2 & 0x01) != 0 { pressed_ids.push("L1".to_string()); labels.push("L1"); }
    if (btn_byte2 & 0x02) != 0 { pressed_ids.push("R1".to_string()); labels.push("R1"); }
    if (btn_byte2 & 0x04) != 0 || l2 > 0.45 { pressed_ids.push("L2".to_string()); labels.push("L2"); }
    if (btn_byte2 & 0x08) != 0 || r2 > 0.45 { pressed_ids.push("R2".to_string()); labels.push("R2"); }
    if (btn_byte2 & 0x10) != 0 { pressed_ids.push("CREATE".to_string()); labels.push("Share"); }
    if (btn_byte2 & 0x20) != 0 { pressed_ids.push("OPTIONS".to_string()); labels.push("Options"); }
    if (btn_byte2 & 0x40) != 0 { pressed_ids.push("L3".to_string()); labels.push("L3"); }
    if (btn_byte2 & 0x80) != 0 { pressed_ids.push("R3".to_string()); labels.push("R3"); }

    if (btn_byte3 & 0x01) != 0 { pressed_ids.push("PS".to_string()); labels.push("PS"); }
    if (btn_byte3 & 0x02) != 0 { pressed_ids.push("TOUCHPAD".to_string()); labels.push("Touchpad"); }

    let (battery_percent, charging_state) = if has_batt {
        let batt_byte = buf[30 + offset];
        let cable_connected = (batt_byte & 0x10) != 0;
        let raw_level = batt_byte & 0x0F;

        if cable_connected {
            let pct = (raw_level.min(10) * 10).min(100);
            let state = if raw_level >= 10 {
                ChargingState::Full
            } else {
                ChargingState::Charging
            };
            (pct, state)
        } else {
            let pct = (raw_level.min(10) * 10).max(5);
            (pct, ChargingState::Discharging)
        }
    } else {
        (80, ChargingState::Discharging)
    };

    let imu = if buf.len() >= 25 + offset {
        let gx_raw = i16::from_le_bytes([buf[13 + offset], buf[14 + offset]]);
        let gy_raw = i16::from_le_bytes([buf[15 + offset], buf[16 + offset]]);
        let gz_raw = i16::from_le_bytes([buf[17 + offset], buf[18 + offset]]);

        let ax_raw = i16::from_le_bytes([buf[19 + offset], buf[20 + offset]]);
        let ay_raw = i16::from_le_bytes([buf[21 + offset], buf[22 + offset]]);
        let az_raw = i16::from_le_bytes([buf[23 + offset], buf[24 + offset]]);

        let gx = (gx_raw as f32) / 1024.0;
        let gy = (gy_raw as f32) / 1024.0;
        let gz = (gz_raw as f32) / 1024.0;

        let ax = (ax_raw as f32) / 8192.0;
        let ay = (ay_raw as f32) / 8192.0;
        let az = (az_raw as f32) / 8192.0;

        let rad_to_deg = 180.0 / std::f32::consts::PI;
        // DualSense IMU Koordinatensystem:
        // Y = Vertikal (Normal zur Controlleroberfläche / Touchpad, +1G in Ruhe)
        // Z = Longitudinal (Längsachse / Triggers vs. Griffe, +Z zeigt zu L2/R2 Triggern)
        // X = Lateral (Querachse / Links-Rechts, +X zeigt zu den Aktionstasten)
        let pitch = az.atan2((ax * ax + ay * ay).sqrt().max(0.0001)) * rad_to_deg;
        let roll = (-ax).atan2(ay) * rad_to_deg;

        ImuReading {
            has_imu: true,
            pitch_deg: pitch.clamp(-90.0, 90.0),
            roll_deg: roll.clamp(-180.0, 180.0),
            yaw_dps: gy,
            accel_g: (ax, ay, az),
            gyro_dps: (gx, gy, gz),
        }
    } else {
        ImuReading::default()
    };

    Some(HidControllerReading {
        id: id.to_string(),
        name: ControllerKind::DualShock4.label().to_string(),
        kind: ControllerKind::DualShock4,
        connection,
        battery_percent,
        charging_state,
        left_stick: (lx, ly),
        right_stick: (rx, ry),
        left_trigger: l2,
        right_trigger: r2,
        active_buttons: if labels.is_empty() {
            "Keine".to_string()
        } else {
            labels.join(" + ")
        },
        pressed_buttons: pressed_ids,
        imu,
        mac_address: None,
        polling_hz: 250.0,
        latency_ms: 4.0,
        stick_samples: Vec::new(),
    })
}

/// Parst den Nintendo Switch Pro Input Report (0x30 Standard Full Report).
fn parse_switch_pro_report(id: &str, buf: &[u8]) -> Option<HidControllerReading> {
    if buf.len() < 12 {
        return None;
    }
    let batt_nibble = (buf[2] >> 4) & 0x0F;
    let is_charging = (batt_nibble & 0x01) != 0;
    let level_bits = (batt_nibble >> 1) & 0x07;

    let battery_percent = match level_bits {
        4 => 100,
        3 => 75,
        2 => 50,
        1 => 25,
        _ => 10,
    };

    let charging_state = if is_charging {
        if battery_percent >= 100 {
            ChargingState::Full
        } else {
            ChargingState::Charging
        }
    } else {
        ChargingState::Discharging
    };

    Some(HidControllerReading {
        id: id.to_string(),
        name: ControllerKind::SwitchPro.label().to_string(),
        kind: ControllerKind::SwitchPro,
        connection: ConnectionKind::BluetoothClassic,
        battery_percent,
        charging_state,
        left_stick: (0.0, 0.0),
        right_stick: (0.0, 0.0),
        left_trigger: 0.0,
        right_trigger: 0.0,
        active_buttons: "Bereit".to_string(),
        pressed_buttons: Vec::new(),
        imu: ImuReading::default(),
        mac_address: None,
        polling_hz: 125.0,
        latency_ms: 8.0,
        stick_samples: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_live_hid_enumeration() {
        let mut api = HidApi::new().expect("HidApi init");
        for dev in api.device_list() {
            if dev.vendor_id() == SONY_VID {
                println!(
                    "Found Sony HID: VID={:04X} PID={:04X} Path={:?} Serial={:?}",
                    dev.vendor_id(),
                    dev.product_id(),
                    dev.path(),
                    dev.serial_number()
                );
                if let Ok(d) = dev.open_device(&api) {
                    for sz in [41usize, 45, 64, 128] {
                        let mut f = vec![0u8; sz];
                        f[0] = 0x05;
                        let res = d.get_feature_report(&mut f);
                        println!("get_feature_report(0x05, len={sz}) => {:?}", res);
                    }
                    let mut buf = [0u8; 128];
                    if let Ok(n) = d.read_timeout(&mut buf, 100) {
                        println!(
                            "Input report: len={} id=0x{:02X} bytes[52..57]={:02X?}",
                            n,
                            buf[0],
                            &buf[52..57.min(n)]
                        );
                    }
                }
            }
        }
        let readings = poll_hid_controllers(&mut api);
        println!("Live HID Controller Readings: {:#?}", readings);
    }

    fn sample_state() -> DualSenseActuatorState {
        DualSenseActuatorState {
            motor_left: 0x11,
            motor_right: 0x22,
            left_trigger_mode: 0x01,
            left_trigger_params: [0xA0; 10],
            right_trigger_mode: 0x02,
            right_trigger_params: [0xB0; 10],
            lightbar_rgb: (0xFF, 0x00, 0x00),
            player_leds: 0x04,
        }
    }

    #[test]
    fn usb_output_report_matches_kernel_layout() {
        let buf = build_dualsense_output_report(&sample_state(), false, true);
        assert_eq!(buf.len(), 64);
        assert_eq!(buf[0], 0x02);
        // Keine Audio-Bits (4..7) in valid_flag0, keine Mute-LED/Power-Save-Bits in valid_flag1
        assert_eq!(buf[1] & 0xF0, 0);
        assert_eq!(buf[2] & 0x03, 0);
        assert_eq!((buf[3], buf[4]), (0x22, 0x11)); // motor_right, motor_left
        assert_eq!(buf[11], 0x02); // rechter Trigger-Modus
        assert_eq!(buf[22], 0x01); // linker Trigger-Modus
        assert_eq!(buf[39], 0x04); // valid_flag2: Vibration v2
        assert_eq!(buf[42], 0x00); // lightbar_setup: kein Fade-out
        assert_eq!(buf[44], 0x04); // Player-LEDs
        assert_eq!(&buf[45..48], &[0xFF, 0x00, 0x00]); // Rot bleibt Rot
    }

    #[test]
    fn bt_output_report_matches_kernel_layout_and_crc() {
        let buf = build_dualsense_output_report(&sample_state(), true, false);
        assert_eq!(buf.len(), 78);
        assert_eq!((buf[0], buf[1]), (0x31, 0x02));
        // common-Block ab Byte 2: flag0 enthält Vibration (v1) und beide Trigger
        assert_eq!(buf[2], 0x01 | 0x02 | 0x04 | 0x08);
        assert_eq!(buf[3], 0x04 | 0x10); // flag1: Lightbar + Player-LEDs
        assert_eq!((buf[4], buf[5]), (0x22, 0x11));
        assert_eq!(buf[12], 0x02);
        assert_eq!(buf[23], 0x01);
        assert_eq!(buf[40], 0x00); // ohne v2 bleibt flag2 leer
        assert_eq!(buf[43], 0x00); // lightbar_setup: kein Fade-out
        assert_eq!(buf[45], 0x04);
        assert_eq!(&buf[46..49], &[0xFF, 0x00, 0x00]);
        let crc = dualsense_bt_crc32(&buf[0..74]);
        assert_eq!(&buf[74..78], &crc.to_le_bytes());
    }

    #[test]
    fn trigger_zone_encoding() {
        // Fester Anschlag ab Zone 4, volle Kraft: Zonen 4..9 aktiv, je Kraftwert 7 (8-1)
        let (mode, p) = trigger_feedback(4, 8);
        assert_eq!(mode, TRIGGER_MODE_FEEDBACK);
        assert_eq!(u16::from_le_bytes([p[0], p[1]]), 0b11_1111_0000);
        let forces = u32::from_le_bytes([p[2], p[3], p[4], p[5]]);
        for zone in 4..10 {
            assert_eq!((forces >> (3 * zone)) & 7, 7);
        }
        // Waffe: Start- und Endzone als Bits, Kraft-1 in Byte 2
        let (mode, p) = trigger_weapon(2, 5, 8);
        assert_eq!(mode, TRIGGER_MODE_WEAPON);
        assert_eq!(u16::from_le_bytes([p[0], p[1]]), (1 << 2) | (1 << 5));
        assert_eq!(p[2], 7);
        // Vibration: Frequenz in Byte 8
        let (_, p) = trigger_vibration(2, 8, 35);
        assert_eq!(p[8], 35);
        // Bogen: Kraft steigt an
        let (_, p) = trigger_slope(0, 8);
        let forces = u32::from_le_bytes([p[2], p[3], p[4], p[5]]);
        assert!((forces & 7) < ((forces >> 27) & 7));
    }

    /// Diagnose am echten Gerät: Welche Output-Report-Längen nimmt Windows an?
    /// Alle Gültigkeits-Flags sind 0, der Controller ändert also nichts (kein Rumble, keine LED).
    /// Aufruf: cargo test probe_output_report_lengths -- --ignored --nocapture
    #[test]
    #[ignore]
    fn probe_output_report_lengths() {
        let api = HidApi::new().expect("HidApi init");
        for info in api.device_list() {
            if info.vendor_id() != SONY_VID
                || !matches!(info.product_id(), PID_DUALSENSE | PID_DUALSENSE_EDGE)
            {
                continue;
            }
            let path = info.path().to_string_lossy().to_lowercase();
            let is_bt = path.contains("00001124") || path.contains("bth");
            let Ok(dev) = info.open_device(&api) else {
                println!("open failed: {path}");
                continue;
            };
            println!("DualSense {} | usage_page={:#x}", if is_bt { "BT" } else { "USB" }, info.usage_page());
            for len in [48usize, 63, 64, 78] {
                let mut buf = vec![0u8; len];
                if is_bt {
                    buf[0] = 0x31;
                    buf[1] = 0x02;
                    if len >= 78 {
                        let crc = dualsense_bt_crc32(&buf[0..len - 4]);
                        buf[len - 4..len].copy_from_slice(&crc.to_le_bytes());
                    }
                } else {
                    buf[0] = 0x02;
                }
                println!("  write len {len}: {:?}", dev.write(&buf));
            }
        }
    }

    #[test]
    fn test_dualsense_bt_crc32() {
        let dummy_data = [0x31u8, 0x02, 0xFF, 0x1F, 0x00, 0x00];
        let crc = dualsense_bt_crc32(&dummy_data);
        assert_ne!(crc, 0);
        assert_ne!(crc, 0xFFFF_FFFF);
    }
}

