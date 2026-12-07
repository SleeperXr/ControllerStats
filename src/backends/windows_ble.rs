use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristicsResult, GattCommunicationStatus, GattDeviceService,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Storage::Streams::DataReader;

/// Standard Bluetooth SIG UUID für Battery Service (0x180F) und Battery Level Characteristic (0x2A19).
const GATT_BATTERY_SERVICE_UUID: windows::core::GUID =
    windows::core::GUID::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);
const GATT_BATTERY_LEVEL_CHAR_UUID: windows::core::GUID =
    windows::core::GUID::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);

#[derive(Debug, Clone)]
pub struct BleBatteryDevice {
    pub id: String,
    pub name: String,
    pub battery_percent: u8,
    pub is_xbox: bool,
    pub mac_address: Option<String>,
}

fn extract_ble_mac(id: &str) -> Option<String> {
    let upper = id.to_uppercase();
    // In Windows BLE-IDs ("BluetoothLE#BluetoothLE<AdapterMAC>-<DeviceMAC>") steht die
    // Geräte-MAC als LETZTER MAC-Block (der erste ist die MAC des PC-Bluetooth-Adapters).
    let mut last_mac: Option<String> = None;
    for chunk in upper.split(&['#', '_', '/', '\\', '-'][..]) {
        let trimmed = if chunk.starts_with("BLUETOOTHLE") && chunk.len() >= 28 {
            &chunk[11..28]
        } else if chunk.starts_with("BLUETOOTH") && chunk.len() >= 26 {
            &chunk[9..26]
        } else {
            chunk
        };
        if trimmed.len() == 17
            && trimmed.chars().filter(|&c| c == ':').count() == 5
            && trimmed
                .split(':')
                .all(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_hexdigit()))
        {
            last_mac = Some(trimmed.to_string());
        }
    }
    if last_mac.is_some() {
        return last_mac;
    }

    // Fallback: 12-stellige Hex-MAC ohne Doppelpunkte (z. B. "..._c87f54318a99#...")
    for chunk in upper.split(&['#', '_', '/', '\\', '-', '&'][..]) {
        if chunk.len() == 12 && chunk.chars().all(|c| c.is_ascii_hexdigit()) {
            let formatted = format!(
                "{}:{}:{}:{}:{}:{}",
                &chunk[0..2],
                &chunk[2..4],
                &chunk[4..6],
                &chunk[6..8],
                &chunk[8..10],
                &chunk[10..12]
            );
            last_mac = Some(formatted);
        }
    }
    last_mac
}

/// Prüft streng, ob ein BLE-Gerätename wirklich ein Gamepad/Controller ist.
/// Verhindert Fehl-Erkennungen wie "Logitech Wireless Mouse" oder "Sony Wireless Headset".
pub fn is_ble_controller_name(name: &str) -> (bool, bool) {
    let lower = name.to_lowercase();
    const EXCLUDE: &[&str] = &[
        "mouse",
        "maus",
        "keyboard",
        "tastatur",
        "headset",
        "headphone",
        "earbud",
        "airpod",
        "speaker",
        "audio",
        "pen",
        "stylus",
        "trackpad",
        "watch",
        "band",
        "scale",
    ];
    if EXCLUDE.iter().any(|word| lower.contains(word)) {
        return (false, false);
    }

    let is_xbox = lower.contains("xbox");
    const INCLUDE: &[&str] = &[
        "xbox",
        "controller",
        "gamepad",
        "8bitdo",
        "joy-con",
        "pro controller",
        "dualsense",
        "dualshock",
        "gamesir",
        "flydigi",
        "gulikit",
        "scuf",
        "victrix",
        "stadia",
        "luna",
        "nimbus",
    ];
    let is_controller = is_xbox || INCLUDE.iter().any(|word| lower.contains(word));
    (is_controller, is_xbox)
}

/// Liest alle **aktiv verbundenen** Bluetooth-LE-Controller mit GATT Battery Service (0x180F) aus.
/// Offline-gekoppelte Geräte werden über `BluetoothConnectionStatus::Connected` zuverlässig ausgefiltert,
/// und die Akkustufe wird via `BluetoothCacheMode::Uncached` frisch gelesen.
pub fn poll_ble_controller_batteries() -> Vec<BleBatteryDevice> {
    let mut results = Vec::new();

    let Ok(selector) = GattDeviceService::GetDeviceSelectorFromUuid(GATT_BATTERY_SERVICE_UUID)
    else {
        return results;
    };

    let Ok(async_op) = DeviceInformation::FindAllAsyncAqsFilter(&selector) else {
        return results;
    };
    let Ok(devices) = async_op.get() else {
        return results;
    };

    let count = devices.Size().unwrap_or(0);
    for i in 0..count {
        let Ok(dev_info) = devices.GetAt(i) else {
            continue;
        };

        let name = dev_info
            .Name()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let id = dev_info
            .Id()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();

        let (is_controller, is_xbox) = is_ble_controller_name(&name);
        if !is_controller {
            continue;
        }

        let Ok(id_hstring) = dev_info.Id() else {
            continue;
        };
        let Ok(service_op) = GattDeviceService::FromIdAsync(&id_hstring) else {
            continue;
        };
        let Ok(service) = service_op.get() else {
            continue;
        };

        // Nur tatsächlich verbundene BLE-Geräte melden (verhindert "Geister-Controller" aus dem Cache)
        let is_connected = service
            .DeviceId()
            .and_then(|ble_dev_id| BluetoothLEDevice::FromIdAsync(&ble_dev_id))
            .and_then(|op| op.get())
            .and_then(|dev| dev.ConnectionStatus())
            .map(|status| status == BluetoothConnectionStatus::Connected)
            .unwrap_or(false);
        if !is_connected {
            continue;
        }

        let Ok(chars_op) =
            service.GetCharacteristicsForUuidAsync(GATT_BATTERY_LEVEL_CHAR_UUID)
        else {
            continue;
        };
        let Ok(chars_result): Result<GattCharacteristicsResult, _> = chars_op.get() else {
            continue;
        };

        if chars_result.Status().ok() != Some(GattCommunicationStatus::Success) {
            continue;
        }

        let Ok(chars) = chars_result.Characteristics() else {
            continue;
        };
        if chars.Size().unwrap_or(0) == 0 {
            continue;
        }

        let Ok(characteristic) = chars.GetAt(0) else {
            continue;
        };

        // Uncached-Abfrage bevorzugen, Fallback auf Standard-Read falls Adapter Uncached ablehnt
        let read_res = characteristic
            .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
            .and_then(|op| op.get())
            .or_else(|_| characteristic.ReadValueAsync().and_then(|op| op.get()));

        let Ok(read_res) = read_res else {
            continue;
        };

        if read_res.Status().ok() != Some(GattCommunicationStatus::Success) {
            continue;
        }

        let Ok(buffer) = read_res.Value() else {
            continue;
        };
        let Ok(reader) = DataReader::FromBuffer(&buffer) else {
            continue;
        };

        if reader.UnconsumedBufferLength().unwrap_or(0) > 0 {
            if let Ok(level) = reader.ReadByte() {
                if level <= 100 {
                    let mac_opt = extract_ble_mac(&id);
                    let clean_id = if let Some(ref mac) = mac_opt {
                        if is_xbox {
                            format!("XBOX-{}", mac)
                        } else {
                            format!("BLE-{}", mac)
                        }
                    } else {
                        format!("BLE-{}", id)
                    };

                    results.push(BleBatteryDevice {
                        id: clean_id,
                        name: if name.is_empty() {
                            if is_xbox {
                                "Xbox Wireless Controller".to_string()
                            } else {
                                "Bluetooth LE Controller".to_string()
                            }
                        } else {
                            name
                        },
                        battery_percent: level,
                        is_xbox,
                        mac_address: mac_opt,
                    });
                }
            }
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble_name_filter_rejects_mice_and_headsets() {
        assert_eq!(is_ble_controller_name("Logitech MX Master Wireless Mouse"), (false, false));
        assert_eq!(is_ble_controller_name("Sony WH-1000XM5 Wireless Headset"), (false, false));
        assert_eq!(is_ble_controller_name("Keychron Wireless Keyboard"), (false, false));
        assert_eq!(is_ble_controller_name("Xbox Wireless Controller"), (true, true));
        assert_eq!(is_ble_controller_name("8BitDo Ultimate 2C Controller"), (true, false));
        assert_eq!(is_ble_controller_name("GameSir G7 Pro"), (true, false));
    }

    #[test]
    fn extract_ble_mac_parses_windows_device_id() {
        let sample_colon = "BluetoothLE#BluetoothLE11:22:33:44:55:66-aa:bb:cc:dd:ee:ff";
        assert_eq!(
            extract_ble_mac(sample_colon),
            Some("AA:BB:CC:DD:EE:FF".to_string())
        );
        let sample_hex = r"\\?\BTHLEDevice#{0000180f-0000-1000-8000-00805f9b34fb}_Dev_VID&02045e_PID&0b13_REV&0517_c87f54318a99#8&1234";
        assert_eq!(
            extract_ble_mac(sample_hex),
            Some("C8:7F:54:31:8A:99".to_string())
        );
    }
}
