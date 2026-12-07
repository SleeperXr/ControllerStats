# PRODUCT.md — ControllerStats (Windows Gamepad Battery, ETA & Diagnostics Suite)

## 1. Produktvision & Zielgruppe
**ControllerStats** ist ein natives, extrem ressourcenschonendes Windows-Desktop- und System-Tray-Tool in **Rust**, das den Akkustand, die reale Restlaufzeit (ETA), 6-Achsen-Gyroskop-Bewegungssensoren und umfassende Hardware-Telemetrie (Stick-Drift, Trigger, Polling-Rate) von **Sony DualSense / DualSense Edge / DualShock 4**, **Microsoft Xbox Wireless Controllern (XInput + Bluetooth LE GATT)** sowie weiteren Bluetooth-Gamepads in Echtzeit überwacht, aufzeichnet, in persistenten Controller-Profilen archiviert und per Windows-Toast-Notifications meldet.

## 2. Kernprobleme, die gelöst werden
1. **Fragmentierte Windows-Schnittstellen & Eindeutige Hardware-IDs:**
   - Sony nutzt proprietäre HID-Input-Reports (`0x01` USB / `0x31` BT), während Xbox-Controller über `XInput` nur grobe Stufen (*Leer, Niedrig, Mittel, Voll*) und erst über den Windows Bluetooth LE GATT Battery Service (`0x180F`) exakte Prozente liefern.
   - ControllerStats fragt Sony Feature Reports (`0x09` DualSense / `0x12` DualShock 4) sowie Windows BLE-GATT-Knoten ab, um die **echte Bluetooth-MAC-Adresse des physischen Controllers** auszulesen (`DUALSENSE-XX:XX:XX:...`, `XBOX-XX:XX:...`). Dadurch bleibt ein Controller auch beim Wechsel zwischen USB-C-Kabel und Bluetooth stets dasselbe unverwechselbare physische Gerät.
2. **Fehlende & ungenaue ETA bei Akku-Umbauten (Battery Mods):**
   - Nachrüst-Akkus (z. B. 2500 mAh statt 1560 mAh im DualSense) entladen laut Controller-Chip von 100 % bis 10 % im normalen Tempo des Original-Akkus und verharren dann stundenlang auf der letzten 10-%-Stufe.
   - ControllerStats bietet eine **lernfähige ETA mit Akku-Mod-Reserve**, die sowohl die Kapazitäts-Differenz (mAh) als auch die gemessene Nachlaufzeit auf der 10-%-Stufe einrechnet.
3. **Einschalt-Stabilisierung ohne Fehlalarme:**
   - Da manche Controller-Chips in den ersten Sekunden nach dem Einschalten unkalibrierte ADC-Spikes (z. B. `4 %` oder `5 %`) senden, verhindert eine 5-Sekunden-Warmup-Stabilisierung verfrühte Low-Battery-Toasts und ungenaue Entladegraphen.
4. **Stick-Drift, 6-Achsen-Gyroskop (IMU) & Hardware-Testlabor:**
   - Integrierte 2D-Stick-Radare messen die Ruhe-Abweichung (Center Deviation), empfehlen die optimale Deadzone und visualisieren Bewegungsspuren.
   - Ein interaktiver **3D-Künstlicher-Horizont (Attitude Indicator)** rendert Pitch-, Roll- und Yaw-Winkel sowie G-Kräfte ($a_x, a_y, a_z$) und Drehraten ($g_x, g_y, g_z$) in Echtzeit bei bis zu 250 Hz mit 1-Klick-Nullpunktkalibrierung (Tare/Zero).
   - Prüftastenmatrix, Dual-Motor Rumble-Generatoren (Bass vs. Buzz) und Sony DualSense Adaptive Trigger Studio (Hair-Trigger, Bogen, Schusswaffe, ABS-Vibration).
5. **Persistentes Sitzungsarchiv & Akku-Wear-Tracking:**
   - Jede Spiel- und Ladesitzung wird automatisch mit Anfangs- und End-Akkustand, Entladerate (%/h), Latenz und Drift archiviert.
   - Eine Übersicht berechnet die kumulierte Gesamtlaufzeit, Ladezyklen und den Akku-Gesundheitszustand (Wear-Level) über die gesamte Lebensdauer des Controllers – auch für Offline-Geräte im Archiv.

## 3. Design- & UX-Prinzipien (Mode: Operate)
- **Hardware-Telemetrie-Ästhetik:** Dunkles, blendfreies Interface (`#0B0E14` / `#131822`) für Gaming-Setups bei gedimmtem Umgebungslicht mit feinen Neon-Akzenten (Cyber Cyan, Smaragdgrün, Amber).
- **Tabellarische Präzision & Live-Indikatoren:** Alle Messwerte (Prozente, Zeiten, mAh, Drift-Abweichung in %, Latenz in ms) nutzen proportionale Hierarchien und Monospace-Ziffern ohne visuelles Rauschen. Aktive Sitzungen pulsieren mit einem subtilen Live-Status-Indikator ganz oben im Archiv.
- **Konsistente Markenidentität:** Eigenes vektorisiertes ControllerStats-Logo und Windows-PE-Resource-Icon (`app.ico`, 16x16 bis 256x256 Pixel), eingebettet in die EXE, Startmenü-Verknüpfung und Systemsteuerung.
- **Zero-Bloat System-Tray-Betrieb:** Läuft auf Wunsch minimiert im Windows-Infobereich (inkl. dynamischem Akku-Icon und Windows-Autostart) bei minimalem RAM- und CPU-Bedarf.
