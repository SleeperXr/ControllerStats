//! ControllerStats: Akku-, Stick- und Hardware-Monitor für DualSense, DualShock 4 und Xbox.
//!
//! Native GPUI-Oberfläche. Sie liest den App-Zustand (`SharedAppState`: Hardware-Abfrage,
//! Profile, ETA, Entlade-Zyklen) direkt aus dem Speicher.
//!
//! Schreibmodus (Standard): eine Instanz, Tray-Icon, speichert Config und CSV-Log.
//! Vorschau (nur lesen): mit `--preview`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "ui/battery.rs"]
mod battery;
#[path = "ui/history.rs"]
mod history;
#[path = "ui/lab.rs"]
mod lab;
#[path = "ui/setup.rs"]
mod setup;
#[path = "ui/sticks.rs"]
mod sticks;
#[path = "ui/theme.rs"]
mod theme;
#[path = "ui/win.rs"]
mod win;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use controller_stats_core::notifications::send_windows_toast;
use controller_stats_core::tray::{SystemTrayManager, TrayAction};
use controller_stats_core::installer;
use controller_stats_core::app_state::{
    ApiDiagnosticsResponse, ApiStateResponse, ControllerDto, SharedAppState,
};
use gpui::{
    div, prelude::*, px, rgb, size, App, Application, Bounds, Context, FontWeight,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use serde_json::json;

use theme::*;

type State = Arc<Mutex<SharedAppState>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Battery,
    History,
    Sticks,
    Lab,
    Setup,
}

static WRITABLE: AtomicBool = AtomicBool::new(false);
static DEMO: AtomicBool = AtomicBool::new(false);

/// Demo-Modus (`--demo`): simulierte Controller, eigener Datenordner, keine Systemänderungen.
pub(crate) fn demo() -> bool {
    DEMO.load(Ordering::Relaxed)
}
/// Grund für den Vorschau-Modus (nur gesetzt, wenn nicht geschrieben wird).
static PREVIEW_REASON: OnceLock<&'static str> = OnceLock::new();

/// Schreibmodus: Config, Registry (Autostart), Installation, Profile und CSV-Log.
/// Aus in der Vorschau (`--preview`), damit eine zweite Instanz nichts überschreibt.
pub(crate) fn writable() -> bool {
    WRITABLE.load(Ordering::Relaxed)
}

/// Hardware-Takt: 4 ms solange ein Live-Tab (Sticks, Testlabor) offen ist, sonst 400 ms.
fn spawn_hardware_thread(state: State) {
    std::thread::spawn(move || loop {
        let sleep = match state.lock() {
            Ok(mut s) => {
                s.poll_hardware(false);
                let fast = s
                    .last_fast_ui_request
                    .map(|t| t.elapsed() < Duration::from_millis(1200))
                    .unwrap_or(false);
                Duration::from_millis(if fast { 4 } else { 400 })
            }
            Err(_) => Duration::from_millis(250),
        };
        std::thread::sleep(sleep);
    });
}

pub(crate) struct NativeApp {
    state: State,
    pub(crate) lab: lab::LabState,
    /// Im Historie-Tab gewählte Sitzung (None = Live-Sitzung bzw. letzte Sitzung)
    pub(crate) history_session: Option<String>,
    pub(crate) setup: setup::SetupState,
    /// Zweistufiges Bestätigen für Löschaktionen ("erst klicken, dann nochmal klicken")
    pub(crate) confirm: Option<String>,
    tab: Tab,
    selected: Option<String>,
    api: Option<ApiStateResponse>,
    api_at: Option<Instant>,
    diag: Option<ApiDiagnosticsResponse>,
    frame_times: Vec<Instant>,
}

impl NativeApp {
    fn new(state: State, cx: &mut Context<Self>) -> Self {
        // Akku-Tab: alle 500 ms neu zeichnen (Stick-Tab zeichnet jedes Bild selbst)
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();

        Self {
            state,
            lab: lab::LabState::default(),
            history_session: None,
            setup: setup::SetupState::default(),
            confirm: None,
            tab: {
                let has = |f: &str| std::env::args().any(|a| a == f);
                if has("--lab") {
                    Tab::Lab
                } else if has("--sticks") {
                    Tab::Sticks
                } else if has("--history") {
                    Tab::History
                } else if has("--setup") {
                    Tab::Setup
                } else {
                    Tab::Battery
                }
            },
            selected: None,
            api: None,
            api_at: None,
            diag: None,
            frame_times: Vec::new(),
        }
    }

    /// Holt den Zustand nur, wenn der Hardware-Thread die Sperre gerade nicht hält:
    /// so blockiert eine langsame Bluetooth-Abfrage nie ein Bild.
    fn refresh(&mut self) {
        let need_api = self
            .api_at
            .map(|t| t.elapsed() >= Duration::from_millis(450))
            .unwrap_or(true);
        if let Ok(mut s) = self.state.try_lock() {
            if matches!(self.tab, Tab::Sticks | Tab::Lab) {
                s.last_fast_ui_request = Some(Instant::now());
                self.diag = Some(s.to_diagnostics_response());
            }
            if need_api {
                self.api = Some(s.to_api_response());
                self.api_at = Some(Instant::now());
            }
        }
    }

    pub(crate) fn selected_id(&self) -> Option<String> {
        self.selected_controller().map(|c| c.id.clone())
    }

    /// Gedrückte Tasten aller Controller in die Prüfmatrix übernehmen.
    fn record_tested_buttons(&mut self) {
        if let Some(diag) = &self.diag {
            for item in &diag.items {
                if !item.diagnostics.pressed_buttons.is_empty() {
                    let set = self.lab.tested.entry(item.id.clone()).or_default();
                    set.extend(item.diagnostics.pressed_buttons.iter().cloned());
                }
            }
        }
    }

    pub(crate) fn action(&mut self, body: serde_json::Value) {
        self.confirm = None;
        if let Ok(mut s) = self.state.lock() {
            s.handle_action(&body);
        }
        self.api_at = None;
    }

    fn fps(&mut self) -> f32 {
        let now = Instant::now();
        self.frame_times.push(now);
        self.frame_times
            .retain(|t| now.duration_since(*t) <= Duration::from_secs(1));
        self.frame_times.len() as f32
    }

    fn selected_controller(&self) -> Option<&ControllerDto> {
        let api = self.api.as_ref()?;
        self.selected
            .as_ref()
            .and_then(|id| api.controllers.iter().find(|c| &c.id == id))
            .or_else(|| api.controllers.first())
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let viewing_offline = self.tab == Tab::History
            && self.selected.as_ref().is_some_and(|id| {
                self.api
                    .as_ref()
                    .is_some_and(|a| !a.controllers.iter().any(|c| &c.id == id))
            });
        let selected_id = if viewing_offline {
            None
        } else {
            self.selected_controller().map(|c| c.id.clone())
        };
        let mut list = div().flex().flex_col().gap_2();
        let controllers = self
            .api
            .as_ref()
            .map(|a| a.controllers.as_slice())
            .unwrap_or(&[]);
        if controllers.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Suche nach Controllern …"),
            );
        }
        for (idx, c) in controllers.iter().enumerate() {
            let active = selected_id.as_deref() == Some(c.id.as_str());
            let id = c.id.clone();
            let pct = c.battery_percent;
            let bar_color = battery_color(pct);
            let status = if c.is_stabilizing {
                format!("Kalibriere ({}s)", c.warmup_remaining_secs)
            } else {
                format!("{} %", pct)
            };
            list = list.child(
                div()
                    .id(("controller", idx))
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(active, |d| d.border_color(rgb(PRIMARY)).bg(rgb(0x172554)))
                    .when(!active, |d| {
                        d.border_color(rgb(BORDER)).hover(|s| s.bg(rgb(0x1e293b)))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .overflow_hidden()
                                    .child(c.name.clone()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(if c.is_stabilizing { WARN } else { bar_color }))
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(rgb(0x1e293b))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(bar_color))
                                    .w(gpui::relative(pct.min(100) as f32 / 100.0)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(c.connection_badge.clone())
                            .child(c.charging_state.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id.clone());
                        this.history_session = None;
                        cx.notify();
                    })),
            );
        }

        let offline: Vec<_> = self
            .api
            .as_ref()
            .map(|a| a.all_profiles.iter().filter(|p| !p.is_connected).collect())
            .unwrap_or_default();
        let mut offline_list = div().flex().flex_col().gap_1();
        for (idx, p) in offline.iter().enumerate() {
            let active = self.tab == Tab::History && self.selected.as_deref() == Some(p.controller_id.as_str());
            let pid = p.controller_id.clone();
            let name = if p.custom_name.is_empty() { p.hardware_model.clone() } else { p.custom_name.clone() };
            offline_list = offline_list.child(
                div()
                    .id(("profile", idx))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .cursor_pointer()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .text_sm()
                    .when(active, |d| d.border_color(rgb(PRIMARY)).bg(rgb(0x172554)))
                    .when(!active, |d| {
                        d.border_color(rgb(BORDER)).hover(|s| s.bg(rgb(0x1e293b)))
                    })
                    .child(div().overflow_hidden().text_color(rgb(0xcbd5e1)).child(name))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("{} Sitz.", p.session_count)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(pid.clone());
                        this.history_session = None;
                        this.tab = Tab::History;
                        cx.notify();
                    })),
            );
        }

        div()
            .w(px(260.))
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Verbunden"),
            )
            .child(list)
            .when(!offline.is_empty(), |d| {
                d.child(
                    div()
                        .pt_3()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child("Archiv (offline)"),
                )
                .child(offline_list)
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("● Überwachung aktiv")
                    .child(if writable() {
                        "Speichert Verlauf & Einstellungen"
                    } else {
                        "Vorschau: speichert nichts"
                    }),
            )
    }

    fn topbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let version = self
            .api
            .as_ref()
            .map(|a| a.app_version)
            .unwrap_or(env!("CARGO_PKG_VERSION"));
        let count = self.api.as_ref().map(|a| a.controllers.len()).unwrap_or(0);

        let tab_button = |id: &'static str, label: &'static str, tab: Option<Tab>, current: Tab| {
            let active = tab == Some(current);
            div()
                .id(id)
                .px_3()
                .py_1p5()
                .rounded_md()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .when(active, |d| d.bg(rgb(PRIMARY)).text_color(rgb(0xffffff)))
                .when(!active && tab.is_some(), |d| {
                    d.cursor_pointer()
                        .text_color(rgb(0xcbd5e1))
                        .hover(|s| s.bg(rgb(0x1e293b)))
                })
                .when(tab.is_none(), |d| d.text_color(rgb(0x475569)))
                .child(label)
        };
        let current = self.tab;

        div()
            .h(px(56.))
            .flex()
            .items_center()
            .justify_between()
            .px_5()
            .bg(rgb(SIDEBAR))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child("ControllerStats"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("v{version}")),
                    )
                    .child(badge(format!("{count} aktiv"), GOOD, 0x064e3b99))
                    .when(demo(), |d| d.child(badge("Demo", ACCENT, 0x0c4a6e99)))
                    .when_some(PREVIEW_REASON.get(), |d, reason| {
                        d.child(badge(format!("Nur lesen · {reason}"), 0xfcd34d, 0x78350f66))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .p_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        tab_button("tab-battery", "Akku & ETA", Some(Tab::Battery), current)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tab = Tab::Battery;
                                cx.notify();
                            })),
                    )
                    .child(
                        tab_button("tab-history", "Historie", Some(Tab::History), current)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tab = Tab::History;
                                cx.notify();
                            })),
                    )
                    .child(
                        tab_button("tab-sticks", "Stick-Drift", Some(Tab::Sticks), current)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tab = Tab::Sticks;
                                cx.notify();
                            })),
                    )
                    .child(
                        tab_button("tab-lab", "Testlabor", Some(Tab::Lab), current).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.tab = Tab::Lab;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        tab_button("tab-setup", "Setup", Some(Tab::Setup), current).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.tab = Tab::Setup;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div().w(px(160.)).flex().justify_end().when(writable() && !demo(), |d| {
                    d.child(button("to-tray", "In den Tray").on_click(|_, _, _| {
                        win::hide_main_window();
                    }))
                }),
            )
    }

    fn sticks_tab(&mut self, fps: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(id) = self.selected_controller().map(|c| c.id.clone()) else {
            return empty_state().into_any_element();
        };
        let Some(d) = self
            .diag
            .as_ref()
            .and_then(|r| r.items.iter().find(|i| i.id == id))
            .map(|i| &i.diagnostics)
        else {
            return div()
                .text_color(rgb(MUTED))
                .child("Lese Stick-Daten …")
                .into_any_element();
        };

        let make_reset = |btn_id: &'static str, label: &'static str, stick: &'static str| {
            let id = id.clone();
            button(btn_id, label).on_click(cx.listener(move |this, _, _, cx| {
                this.action(json!({
                    "action": "reset_stick_test",
                    "controller_id": id,
                    "stick": stick,
                }));
                cx.notify();
            }))
        };
        let reset_both = make_reset("reset-both", "Kreis-Test neu starten", "both");
        let reset_left = make_reset("reset-left", "Nur diesen Stick zurücksetzen", "left");
        let reset_right = make_reset("reset-right", "Nur diesen Stick zurücksetzen", "right");

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child("Stick-Drift & Input-Diagnose"),
            )
            .child(sticks::header(d, fps, reset_both))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_5()
                    .child(sticks::stick_card(
                        "Linker Analog-Stick (LS / L3)",
                        sticks::StickView::left(d),
                        reset_left,
                    ))
                    .child(sticks::stick_card(
                        "Rechter Analog-Stick (RS / R3)",
                        sticks::StickView::right(d),
                        reset_right,
                    )),
            )
            .into_any_element()
    }
}

impl NativeApp {
    /// Historie zeigt den gewählten Controller oder ein gewähltes Offline-Profil.
    fn history_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let api = self.api.take();
        let el = match api.as_ref() {
            None => empty_state().into_any_element(),
            Some(a) => {
                let wanted = self.selected.clone();
                let ctrl = wanted
                    .as_ref()
                    .and_then(|id| a.controllers.iter().find(|c| &c.id == id));
                let profile_hit = wanted
                    .as_ref()
                    .and_then(|id| a.all_profiles.iter().find(|p| &p.controller_id == id));
                let (ctrl, profile) = match (ctrl, profile_hit) {
                    (None, None) => {
                        let c = a.controllers.first();
                        let p = c
                            .and_then(|c| a.all_profiles.iter().find(|p| p.controller_id == c.id))
                            .or_else(|| if c.is_none() { a.all_profiles.first() } else { None });
                        (c, p)
                    }
                    (Some(c), _) => (
                        Some(c),
                        a.all_profiles.iter().find(|p| p.controller_id == c.id),
                    ),
                    (None, Some(p)) => (None, Some(p)),
                };
                if ctrl.is_none() && profile.is_none() {
                    empty_state().into_any_element()
                } else {
                    history::history_tab(self, ctrl, profile, cx)
                }
            }
        };
        self.api = api;
        el
    }

    fn lab_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(id) = self.selected_id() else {
            return empty_state().into_any_element();
        };
        let api = self.api.take();
        let diag = self.diag.take();
        let el = match (
            api.as_ref().and_then(|a| a.controllers.iter().find(|c| c.id == id)),
            diag.as_ref()
                .and_then(|r| r.items.iter().find(|i| i.id == id))
                .map(|i| &i.diagnostics),
        ) {
            (Some(c), Some(d)) => lab::lab_tab(self, c, d, cx),
            _ => div()
                .text_color(rgb(MUTED))
                .child("Lese Controller-Daten …")
                .into_any_element(),
        };
        self.api = api;
        self.diag = diag;
        el
    }
}

fn empty_state() -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .py_24()
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .child("Kein Controller verbunden"),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("Schalte einen DualSense, DualShock 4 oder Xbox-Controller ein. Er erscheint automatisch."),
        )
}

impl Render for NativeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.tab, Tab::Sticks | Tab::Lab) && win::main_window_visible() {
            // Jedes Bild neu zeichnen, solange Live-Werte laufen (nicht im Tray)
            window.request_animation_frame();
        }
        let fps = self.fps();
        self.refresh();
        self.record_tested_buttons();

        let content: gpui::AnyElement = match self.tab {
            Tab::Battery => {
                let id = self.selected_id();
                let api = self.api.take();
                let el = match api
                    .as_ref()
                    .and_then(|a| a.controllers.iter().find(|c| Some(&c.id) == id.as_ref()))
                {
                    Some(c) => battery::battery_tab(c, cx).into_any_element(),
                    None => empty_state().into_any_element(),
                };
                self.api = api;
                el
            }
            Tab::History => self.history_tab(cx),
            Tab::Sticks => self.sticks_tab(fps, cx),
            Tab::Lab => self.lab_tab(cx),
            Tab::Setup => {
                let api = self.api.take();
                let el = match api.as_ref() {
                    Some(a) => setup::setup_tab(self, a, cx),
                    None => div().text_color(rgb(MUTED)).child("Lade …").into_any_element(),
                };
                self.api = api;
                el
            }
        };

        let sidebar = self.sidebar(cx);
        let topbar = self.topbar(cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Segoe UI")
            .child(topbar)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .child(sidebar)
                    .child(
                        div()
                            .id("content")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .p_6()
                            .child(content),
                    ),
            )
    }
}

fn toast_and_wait(title: &str, line1: &str, line2: &str) {
    send_windows_toast(title, line1, line2);
    // Der Toast läuft in einem eigenen Thread; kurz warten, damit er vor Prozessende erscheint
    std::thread::sleep(Duration::from_millis(1500));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |f: &str| args.iter().any(|a| a == f);

    if has("--install") {
        match installer::install_app(true) {
            Ok(path) => toast_and_wait(
                "ControllerStats installiert",
                &format!("Installiert nach: {}", path.display()),
                "Autostart und Startmenü-Verknüpfung sind eingerichtet.",
            ),
            Err(e) => toast_and_wait(
                "ControllerStats: Installation fehlgeschlagen",
                &e,
                "Läuft ControllerStats noch? Erst über das Tray-Menü beenden.",
            ),
        }
        return;
    }
    if has("--uninstall") {
        let _ = installer::uninstall_app();
        toast_and_wait(
            "ControllerStats deinstalliert",
            "Autostart und Startmenü-Verknüpfung wurden entfernt.",
            "Deine Daten in %LOCALAPPDATA%\\ControllerStats bleiben erhalten.",
        );
        return;
    }

    let start_minimized = has("--minimized") || has("--tray");
    let force_demo = has("--demo") || has("--simulate");

    // Schreibmodus nur, wenn nichts anderes in dieselben Dateien schreibt
    let mut _instance = None;
    if force_demo {
        // Eigener Datenordner: echte Profile und das echte CSV bleiben unberührt
        controller_stats_core::paths::set_data_dir_override(
            std::env::temp_dir().join("ControllerStats-Demo"),
        );
        DEMO.store(true, Ordering::Relaxed);
        WRITABLE.store(true, Ordering::Relaxed);
    } else if has("--preview") {
        let _ = PREVIEW_REASON.set("Vorschau-Modus");
    } else {
        match win::acquire_single_instance() {
            Some(guard) => {
                _instance = Some(guard);
                WRITABLE.store(true, Ordering::Relaxed);
            }
            None => {
                // Läuft schon: dessen Fenster nach vorn holen und selbst beenden
                win::show_main_window();
                return;
            }
        }
    }

    let mut app_state = SharedAppState::new(force_demo);
    app_state.set_read_only(!writable());
    if demo() {
        app_state.enable_demo_sandbox();
    }
    let state: State = Arc::new(Mutex::new(app_state));
    spawn_hardware_thread(Arc::clone(&state));

    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
        let close_state = Arc::clone(&state);
        let ui_state = Arc::clone(&state);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(win::WINDOW_TITLE.into()),
                    ..Default::default()
                }),
                show: !start_minimized,
                focus: !start_minimized,
                window_min_size: Some(size(px(960.), px(600.))),
                ..Default::default()
            },
            move |window, cx| {
                // Schließen-Knopf beendet die App wie bisher: laufende Sitzungen archivieren + speichern
                window.on_window_should_close(cx, move |_, _| {
                    if writable() {
                        if let Ok(mut s) = close_state.lock() {
                            s.shutdown();
                        }
                    }
                    true
                });
                cx.new(|cx| NativeApp::new(ui_state, cx))
            },
        )
        .expect("Fenster öffnen");
        if !start_minimized {
            cx.activate(true);
        }

        if writable() && !demo() {
            spawn_tray(Arc::clone(&state), cx);
        }
    });
}

/// Tray-Icon mit Akku-Grafik, Tooltip und Menü (Öffnen, Test-Meldung, Beenden).
/// Muss auf dem UI-Thread leben: GPUIs Nachrichtenschleife bedient auch das Tray-Fenster.
fn spawn_tray(state: State, cx: &mut App) {
    let tray = SystemTrayManager::new();
    cx.spawn(async move |cx| {
        let mut tray = tray;
        let mut last_icon: Option<Instant> = None;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            if let Some(action) = tray.poll_action() {
                match action {
                    TrayAction::ShowWindow => {
                        win::show_main_window();
                    }
                    TrayAction::SendTestToast => send_windows_toast(
                        "ControllerStats Test-Meldung",
                        "Windows-Benachrichtigungen funktionieren.",
                        "Tray & Hintergrund-Überwachung sind aktiv.",
                    ),
                    TrayAction::Quit => {
                        if let Ok(mut s) = state.lock() {
                            s.shutdown();
                        }
                        let _ = cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
            if let Ok(mut s) = state.try_lock() {
                if s.minimize_requested {
                    s.minimize_requested = false;
                    win::hide_main_window();
                }
                if last_icon.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                    tray.update_from_controllers(&s.controllers);
                    last_icon = Some(Instant::now());
                }
            }
        }
    })
    .detach();
}
