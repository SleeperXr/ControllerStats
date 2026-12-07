"""Controller Battery & ETA Logger (DualSense + Xbox XInput).

Liest den Akkustand von Sony DualSense (via pydualsense/HID) und
Microsoft Xbox Controllern (via XInput) aus, berechnet live die
Restlaufzeit (ETA) und protokolliert den Verlauf in einer CSV-Datei.
"""

from __future__ import annotations

import csv
import time
from datetime import datetime, timedelta
from pathlib import Path
from typing import Final

import XInput

try:
    from pydualsense import pydualsense

    DUALSENSE_SUPPORT: bool = True
except Exception as exc:  # noqa: BLE001
    print(f"Hinweis: pydualsense nicht geladen ({exc})")
    DUALSENSE_SUPPORT = False

LOG_FILE: Final[Path] = Path("controller_battery_log.csv")
POLL_INTERVAL: Final[int] = 30  # Prüf-Intervall in Sekunden
XINPUT_LEVEL_MAP: Final[dict[str, int]] = {
    "EMPTY": 5,
    "LOW": 25,
    "MEDIUM": 60,
    "FULL": 100,
}


class BatteryTracker:
    """Verfolgt den Akku-Abfall eines Controllers und berechnet die Restlaufzeit (ETA)."""

    def __init__(self, name: str) -> None:
        self.name: str = name
        self.start_time: datetime | None = None
        self.start_level: int | None = None
        self.last_level: int | None = None
        self.eta_str: str = "Berechne... (warte auf ersten %-Abfall)"

    def update(self, current_level: int, is_charging: bool = False) -> str:
        """Aktualisiert den Tracker mit dem aktuellen Akkustand und liefert die ETA."""
        now = datetime.now()

        if is_charging:
            self.start_time = None
            self.start_level = None
            self.last_level = current_level
            self.eta_str = "Lädt auf..."
            return self.eta_str

        # Initialisierung oder Reset, falls Akku zwischendurch geladen wurde
        if (
            self.start_level is None
            or self.last_level is None
            or current_level > self.last_level
        ):
            self.start_time = now
            self.start_level = current_level
            self.last_level = current_level
            self.eta_str = "Berechne... (warte auf ersten %-Abfall)"
            return self.eta_str

        self.last_level = current_level
        dropped_percent = self.start_level - current_level

        # Sobald der Akku um mindestens 1 Stufe gefallen ist, ETA berechnen
        if dropped_percent > 0 and self.start_time is not None:
            elapsed_seconds = (now - self.start_time).total_seconds()
            seconds_per_percent = elapsed_seconds / dropped_percent
            remaining_seconds = seconds_per_percent * current_level

            eta_time = now + timedelta(seconds=remaining_seconds)
            hours, remainder = divmod(int(remaining_seconds), 3600)
            minutes, _ = divmod(remainder, 60)

            self.eta_str = (
                f"ca. {hours}h {minutes}m übrig "
                f"(Leer um ~{eta_time.strftime('%H:%M')} Uhr)"
            )

        return self.eta_str


def get_xbox_battery() -> tuple[int | None, bool]:
    """Liest den ersten verbundenen Xbox-Controller über XInput aus."""
    connected = XInput.get_connected()
    for index, is_conn in enumerate(connected):
        if is_conn:
            batt_info = XInput.get_battery_information(index)
            batt_type, level_str = batt_info[0], batt_info[1]
            if batt_type == "WIRED":
                return 100, True
            return XINPUT_LEVEL_MAP.get(level_str, 0), False
    return None, False


def ensure_csv_header(log_path: Path) -> None:
    """Erstellt die CSV-Datei mit Kopfzeile, falls sie noch leer oder nicht vorhanden ist."""
    if not log_path.exists() or log_path.stat().st_size == 0:
        with log_path.open(mode="a", newline="", encoding="utf-8") as file:
            writer = csv.writer(file, delimiter=";")
            writer.writerow(["Zeitstempel", "Controller", "Akku_Prozent", "Status_ETA"])


def append_csv_row(
    log_path: Path,
    timestamp: str,
    controller: str,
    level: int,
    eta: str,
) -> None:
    """Schreibt eine einzelne Messzeile in die CSV-Datei."""
    with log_path.open(mode="a", newline="", encoding="utf-8") as file:
        csv.writer(file, delimiter=";").writerow([timestamp, controller, level, eta])


def main() -> None:
    """Hauptschleife für das periodische Auslesen von DualSense und Xbox Controllern."""
    ds_tracker = BatteryTracker("DualSense")
    xbox_tracker = BatteryTracker("Xbox")

    ds = None
    if DUALSENSE_SUPPORT:
        try:
            ds = pydualsense()
            ds.init()
            print("DualSense erfolgreich verbunden!")
        except Exception:  # noqa: BLE001
            ds = None
            print("Kein DualSense gefunden (wird im Hintergrund weiter gesucht).")

    ensure_csv_header(LOG_FILE)
    print(
        f"Starte Logging in '{LOG_FILE}' (Intervall: {POLL_INTERVAL}s)... "
        "Drücke STRG+C zum Beenden.\n"
    )

    try:
        while True:
            timestamp = datetime.now().strftime("%Y-%m-%d %H:%M:%S")

            # 1. DualSense abfragen (inkl. Auto-Reconnect falls später eingeschaltet)
            if DUALSENSE_SUPPORT and (ds is None or ds.conType is None):
                try:
                    ds = pydualsense()
                    ds.init()
                except Exception:  # noqa: BLE001
                    ds = None

            if ds is not None and ds.conType is not None:
                ds_level = int(ds.battery.Level)
                ds_charging = ds.battery.State.name == "CHARGING"
                eta = ds_tracker.update(ds_level, ds_charging)
                print(f"[{timestamp}] 🎮 DualSense: {ds_level}% | ETA: {eta}")
                append_csv_row(LOG_FILE, timestamp, "DualSense", ds_level, eta)

            # 2. Xbox Controller abfragen
            xb_level, xb_charging = get_xbox_battery()
            if xb_level is not None:
                eta = xbox_tracker.update(xb_level, xb_charging)
                print(f"[{timestamp}] 🟢 Xbox:      ~{xb_level}% | ETA: {eta}")
                append_csv_row(LOG_FILE, timestamp, "Xbox", xb_level, eta)

            time.sleep(POLL_INTERVAL)

    except KeyboardInterrupt:
        print("\nLogging beendet.")
    finally:
        if ds is not None:
            try:
                ds.close()
            except Exception:  # noqa: BLE001
                pass


if __name__ == "__main__":
    main()
