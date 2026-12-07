//! Gemeinsamer Kern von ControllerStats: Hardware-Abfrage, Modelle, ETA-Logik, Speicherung.
//! Die GPUI-Oberfläche (`main.rs`, `ui/`) liest den Zustand direkt aus `app_state`.

pub mod app_state;
pub mod autostart;
pub mod backends;
pub mod csv_logger;
pub mod eta_engine;
pub mod installer;
pub mod models;
pub mod notifications;
pub mod paths;
pub mod tray;
