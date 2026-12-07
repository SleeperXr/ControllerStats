# ControllerStats

Windows-Monitor für **DualSense, DualShock 4 und Xbox-Controller**: Akku-Restlaufzeit (auch für Akku-Mods), Stick-Drift-Analyse und ein Hardware-Testlabor. Geschrieben in Rust mit einer nativen [GPUI](https://www.gpui.rs/)-Oberfläche – eine einzelne EXE, kein Browser, keine Laufzeitumgebung.

![Akku & Restlaufzeit](docs/screenshots/battery.png)

---

## Screenshots

| Historie | Stick-Drift |
|---|---|
| ![Historie](docs/screenshots/history.png) | ![Stick-Drift](docs/screenshots/sticks.png) |
| **Testlabor** | **Setup** |
| ![Testlabor](docs/screenshots/lab.png) | ![Setup](docs/screenshots/setup.png) |

*Aufgenommen mit `--demo`. Die Daten sind simuliert.*

---

## Funktionen

### Akku & Restlaufzeit
- Akkustand, Ladezustand und **Restlaufzeit-Prognose** aus echten Messungen, mit Uhrzeit „leer um …“.
- **Entlade-Zyklus über mehrere Sitzungen** seit der letzten Ladung, als Kurve mit gestrichelter Projektion bis 0 %.
- **Akku-Mods:** Der originale Ladechip des DualSense meldet bei größeren Akkus lange „10 %“. Die Reserve auf dieser letzten Stufe wird gemessen und zur Restlaufzeit addiert.
- Verbaute Kapazität (Presets oder ±50 mAh) und **Akku-Training** für frisch getauschte Akkus, inklusive Ausgleich des 100→80-%-Sprungs nach dem Abstecken.

### Historie
- Jede Spiel- und Ladesitzung wird beim Trennen, beim Wechsel Laden ↔ Entladen, beim Beenden oder per Klick archiviert – mit Verlaufskurve, Entladerate, Verbindung, Paketrate und Ruhe-Drift.
- Lebenszeit-Kennzahlen: Spielzeit, Ladezyklen, geschätzte Akku-Gesundheit, Ø Sitzungsdauer.
- **Offline-Archiv:** Profile gerade nicht verbundener Controller bleiben einsehbar.
- Controller werden über ihre **Bluetooth-MAC** wiedererkannt – USB und Bluetooth landen im selben Profil.

### Stick-Drift
- Live-Anzeige beider Sticks mit jeder empfangenen Eingabe (Bluetooth: ~600–700 Pakete/s), echte Paketrate und Abstand in ms.
- **Kreis-Test:** 360 Messrichtungen, die Fläche wird beim Kreisen ausgemalt. Gemessen wird nur die Unterschreitung des Kreises – eckige Übersteuerung (z. B. bei TMR-Sticks) zählt nicht als Fehler.
- Ruhe-Drift in % und empfohlene Deadzone.

### Testlabor
- **Tasten-Prüfmatrix:** jede gedrückte Taste wird dauerhaft abgehakt, L2/R2-Weg live in %.
- **Vibration:** linker/rechter Motor getrennt, Impuls oder Dauerbetrieb.
- **Adaptive Trigger (DualSense):** Presets (Widerstand, Abzug, Vibration) und eigene Werte für Start, Kraft und Frequenz.
- **Lightbar (DualSense):** 8 Farben. **IMU:** Gyroskop und Beschleunigung live.

### Windows-Integration
- **Tray-Icon** mit Akku-Grafik und Tooltip, Start im Hintergrund per Autostart.
- Windows-Benachrichtigungen beim Verbinden, bei niedrigem/kritischem Akku und bei voller Ladung.
- Installation ohne Administratorrechte nach `%LOCALAPPDATA%\Programs\ControllerStats` mit Startmenü-Eintrag und Eintrag unter *Installierte Apps*.
- Daten liegen in `%LOCALAPPDATA%\ControllerStats` (Profile als JSON, Verlauf als CSV) und bleiben bei einer Deinstallation erhalten.

---

## Bauen & Installieren

Fertige EXE: siehe [Releases](https://github.com/SleeperXr/ControllerStats/releases). Einfach starten oder mit `--install` fest einrichten.

Selbst bauen: Windows 10/11, [Rust](https://rustup.rs/) (MSVC-Toolchain).

```powershell
cargo build --release

# Starten
.\target\release\controller-stats.exe

# Fest installieren (Autostart + Startmenü)
.\target\release\controller-stats.exe --install
```

Oder alles in einem Schritt (bauen, installieren, optional starten):

```powershell
pwsh -ExecutionPolicy Bypass -File .\Install-ControllerStats.ps1 -StartAfterInstall
```

### Startoptionen

| Option | Wirkung |
|---|---|
| `--minimized` | Startet nur im Tray (so startet der Autostart) |
| `--preview` | Nur lesen: speichert nichts, kein Tray |
| `--demo` | Simulierte Controller mit Beispielverlauf, eigener Datenordner im Temp-Verzeichnis, ändert nichts am System |
| `--install` / `--uninstall` | Installation einrichten bzw. entfernen |

ControllerStats läuft nur einmal: ein zweiter Start holt das vorhandene Fenster nach vorne.

---

## Projektstruktur

- [`src/main.rs`](src/main.rs) — App-Start, Fenster, Tray, Einzelinstanz, Startoptionen
- [`src/ui/`](src/ui) — GPUI-Oberfläche: Akku, Historie, Stick-Drift, Testlabor, Setup
- [`src/app_state.rs`](src/app_state.rs) — App-Zustand, Aktionen, Profile, Speicherung
- [`src/backends/`](src/backends/mod.rs) — HID für Sony (`sony_hid.rs`), XInput (`xbox_xinput.rs`), Bluetooth LE (`windows_ble.rs`)
- [`src/eta_engine.rs`](src/eta_engine.rs) — Restlaufzeit-Berechnung und Reserve der 10-%-Stufe
- [`src/models.rs`](src/models.rs) — Datenmodelle, Sitzungen, Kreis-Test
- [`src/installer.rs`](src/installer.rs), [`src/autostart.rs`](src/autostart.rs) — Installation, Autostart, Registrierung
- [`src/tray.rs`](src/tray.rs), [`src/notifications.rs`](src/notifications.rs) — Tray-Icon und Windows-Benachrichtigungen
- [`assets/`](assets) — App-Icon (wird per `build.rs` in die EXE eingebettet)

## Lizenz

MIT – siehe [LICENSE](LICENSE).
