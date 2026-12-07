//! Setup-Tab: Benachrichtigungen, Prüfintervall, Autostart/Installation und CSV-Ereignisprotokoll.
//!
//! Alles, was in die Config, die Registry oder die Installation schreibt, läuft nur mit
//! dem Schreibmodus. In der Vorschau sind diese Bedienelemente sichtbar, aber gesperrt.
//! Ungefährliche Aktionen (Test-Toast, Ordner/CSV öffnen, Log neu laden, Suchen) gehen immer.

use controller_stats_core::app_state::ApiStateResponse;
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, FontWeight, SharedString};
use serde_json::json;

use crate::theme::*;
use crate::{demo, writable, NativeApp};

/// Pfad für die Anzeige. Im Demo-Modus wird der Benutzerordner durch die
/// Umgebungsvariable ersetzt, damit Screenshots keinen Benutzernamen zeigen.
fn shown_path(path: &str) -> String {
    if !demo() {
        return path.to_string();
    }
    for var in ["TEMP", "LOCALAPPDATA", "USERPROFILE"] {
        if let Ok(prefix) = std::env::var(var) {
            if !prefix.is_empty() && path.to_lowercase().starts_with(&prefix.to_lowercase()) {
                return format!("%{var}%{}", &path[prefix.len()..]);
            }
        }
    }
    path.to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Discharging,
    Charging,
    Events,
}

#[derive(Default)]
pub struct SetupState {
    pub log_controller: Option<String>,
    pub log_status: StatusFilter,
}

const MAX_ROWS: usize = 250;

fn status_matches(filter: StatusFilter, charging: &str) -> bool {
    let ch = charging.to_lowercase();
    match filter {
        StatusFilter::All => true,
        StatusFilter::Discharging => ch.contains("entlädt"),
        StatusFilter::Charging => ch.contains("lädt") || ch.contains("voll"),
        StatusFilter::Events => {
            !(ch.contains("entlädt") || ch.contains("lädt auf") || ch.contains("voll geladen"))
        }
    }
}

/// Schalter: Spur + Knopf. `enabled = false` zeigt ihn gesperrt.
fn switch(id: &'static str, on: bool, enabled: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(40.))
        .h(px(22.))
        .flex_shrink_0()
        .rounded_full()
        .p(px(2.))
        .flex()
        .when(on, |d| d.justify_end().bg(rgb(PRIMARY)))
        .when(!on, |d| d.justify_start().bg(rgb(BORDER_STRONG)))
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.45))
        .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)))
}

fn small_button(id: impl Into<gpui::ElementId>, label: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
    let b = button(id, label);
    if enabled {
        b
    } else {
        b.opacity(0.45).cursor_default()
    }
}

fn chip(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2p5()
        .py_1()
        .rounded_md()
        .border_1()
        .text_xs()
        .cursor_pointer()
        .when(active, |d| d.bg(rgb(PRIMARY)).border_color(rgb(PRIMARY)).text_color(rgb(0xffffff)))
        .when(!active, |d| {
            d.border_color(rgb(BORDER_STRONG))
                .text_color(rgb(0xcbd5e1))
                .hover(|s| s.bg(rgb(0x1e293b)))
        })
        .child(label.into())
}

pub fn setup_tab(app: &NativeApp, api: &ApiStateResponse, cx: &mut Context<NativeApp>) -> AnyElement {
    let cfg = &api.config;
    let cfg_json = serde_json::to_value(cfg).unwrap_or_default();

    // Ändert ein Config-Feld und schickt die komplette Config.
    let set_cfg = |field: &'static str, value: serde_json::Value| {
        let mut next = cfg_json.clone();
        next[field] = value;
        move |this: &mut NativeApp, _: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut Context<NativeApp>| {
            if writable() {
                this.action(json!({ "action": "update_config", "config": next }));
                cx.notify();
            }
        }
    };

    // ---- Kopf: Titel + sichere Aktionen ----
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .child("Windows-Benachrichtigungen, Prüfintervall & Autostart"),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(button("test-toast", "Test-Benachrichtigung senden").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.action(json!({ "action": "test_toast" }));
                        cx.notify();
                    },
                )))
                .child(button("open-csv", "CSV-Logdatei öffnen").on_click(cx.listener(
                    |this, _, _, _| this.action(json!({ "action": "open_csv" })),
                ))),
        );

    // ---- Installation ----
    let install_status = if api.is_installed {
        badge("In Windows fest installiert", GOOD, 0x064e3b99)
    } else {
        badge("Portabler Modus", MUTED, 0x33415599)
    };
    let install_sub: SharedString = if api.is_installed {
        format!("Installationsort: {}", shown_path(&api.installed_path)).into()
    } else {
        "Installiert ControllerStats fest in dein Benutzerprofil (Startmenü-Suche & zuverlässiger Autostart).".into()
    };
    let mut install_buttons = div().flex().gap_2();
    if api.is_installed {
        install_buttons = install_buttons
            .child(small_button("install", "Update / Neu verknüpfen", writable() && !demo()).on_click(cx.listener(
                |this, _, _, _| {
                    if writable() {
                        this.action(json!({ "action": "install_app" }));
                    }
                },
            )))
            .child(small_button("uninstall", "Deinstallieren", writable() && !demo()).on_click(cx.listener(
                |this, _, _, _| {
                    if writable() {
                        this.action(json!({ "action": "uninstall_app" }));
                    }
                },
            )));
    } else {
        install_buttons = install_buttons.child(
            small_button("install", "In Windows installieren & Autostart aktivieren", writable() && !demo()).on_click(
                cx.listener(|this, _, _, _| {
                    if writable() {
                        this.action(json!({ "action": "install_app" }));
                    }
                }),
            ),
        );
    }
    let install = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_4()
        .px_4()
        .py_3p5()
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgba(0x1e293b66))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::BOLD).child("Windows-Installation & Startmenü"))
                        .child(install_status)
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(format!("Version {}", api.app_version)),
                        ),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(install_sub)),
        )
        .child(install_buttons);

    // ---- Schalter ----
    let toggle_row = |id: &'static str, label: &'static str, field: &'static str, on: bool| {
        div()
            .flex_1()
            .min_w(px(300.))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().text_sm().child(label))
            .child(switch(id, on, writable()).on_click(cx.listener(set_cfg(field, json!(!on)))))
    };
    let toggles = div()
        .flex()
        .flex_wrap()
        .gap_x_8()
        .gap_y_4()
        .pt_5()
        .border_t_1()
        .border_color(rgb(BORDER))
        .child(toggle_row(
            "sw-connect",
            "Beim Einschalten/Verbinden informieren (inkl. ETA)",
            "notify_on_connect",
            cfg.notify_on_connect,
        ))
        .child(toggle_row(
            "sw-full",
            "Meldung bei vollständiger Ladung (100 %)",
            "notify_on_full",
            cfg.notify_on_full,
        ))
        .child(toggle_row(
            "sw-autostart",
            "Mit Windows starten (minimiert im System-Tray)",
            "autostart_minimized",
            cfg.autostart_minimized,
        ));

    // ---- Stufen-Regler (– Wert +) ----
    let stepper = |id: &'static str,
                   label: &'static str,
                   field: &'static str,
                   value: u64,
                   (min, max, step): (u64, u64, u64),
                   unit: &'static str,
                   color: u32| {
        let down = value.saturating_sub(step).max(min);
        let up = (value + step).min(max);
        let pos = (value.saturating_sub(min)) as f32 / (max - min).max(1) as f32;
        div()
            .flex_1()
            .min_w(px(260.))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_sm()
                    .child(div().text_color(rgb(MUTED)).child(label))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(format!("{value} {unit}")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        small_button((id, 0usize), "–", writable() && value > min)
                            .on_click(cx.listener(set_cfg(field, json!(down)))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.))
                            .rounded_full()
                            .bg(rgb(0x1e293b))
                            .child(div().h_full().rounded_full().bg(rgb(color)).w(gpui::relative(pos))),
                    )
                    .child(
                        small_button((id, 1usize), "+", writable() && value < max)
                            .on_click(cx.listener(set_cfg(field, json!(up)))),
                    ),
            )
    };
    let steppers = div()
        .flex()
        .flex_wrap()
        .gap_x_8()
        .gap_y_4()
        .pt_5()
        .border_t_1()
        .border_color(rgb(BORDER))
        .child(stepper(
            "low",
            "Warnung bei niedrigem Akku:",
            "notify_low_threshold",
            cfg.notify_low_threshold as u64,
            (15, 50, 5),
            "%",
            WARN,
        ))
        .child(stepper(
            "crit",
            "Kritische Akku-Warnung:",
            "notify_critical_threshold",
            cfg.notify_critical_threshold as u64,
            (5, 20, 5),
            "%",
            BAD,
        ))
        .child(stepper(
            "poll",
            "Aufzeichnungs-Intervall:",
            "poll_interval_secs",
            cfg.poll_interval_secs,
            (2, 60, 2),
            "Sek.",
            ACCENT,
        ));

    let settings = card()
        .p_6()
        .flex()
        .flex_col()
        .gap_5()
        .child(head)
        .child(install)
        .when(!writable(), |d| {
            d.child(
                div()
                    .px_4()
                    .py_2p5()
                    .rounded_lg()
                    .bg(rgba(0x78350f40))
                    .border_1()
                    .border_color(rgba(0xf59e0b55))
                    .text_xs()
                    .text_color(rgb(0xfcd34d))
                    .child(
                        "Vorschau: Schalter, Regler und Installation sind gesperrt, damit die native Oberfläche \
                         deine installierte App nicht verändert. Sie werden mit dem Schreibmodus aktiv.",
                    ),
            )
        })
        .child(toggles)
        .child(steppers);

    // ---- CSV-Protokoll ----
    let setup = &app.setup;
    let mut controllers: Vec<&str> = api.recent_logs.iter().map(|r| r.controller.as_str()).collect();
    controllers.sort_unstable();
    controllers.dedup();
    let filtered: Vec<_> = api
        .recent_logs
        .iter()
        .filter(|r| setup.log_controller.as_deref().is_none_or(|c| c == r.controller))
        .filter(|r| status_matches(setup.log_status, &r.charging))
        .collect();
    let shown = filtered.len().min(MAX_ROWS);

    let mut ctrl_chips = div().flex().flex_wrap().gap_1p5().child(
        chip("lc-all", "Alle Controller", setup.log_controller.is_none()).on_click(cx.listener(
            |this, _, _, cx| {
                this.setup.log_controller = None;
                cx.notify();
            },
        )),
    );
    for (i, name) in controllers.iter().enumerate() {
        let n = name.to_string();
        let active = setup.log_controller.as_deref() == Some(*name);
        ctrl_chips = ctrl_chips.child(chip(("lc", i), n.clone(), active).on_click(cx.listener(
            move |this, _, _, cx| {
                this.setup.log_controller = Some(n.clone());
                cx.notify();
            },
        )));
    }
    let mut status_chips = div().flex().flex_wrap().gap_1p5();
    for (i, (f, label)) in [
        (StatusFilter::All, "Alle Status"),
        (StatusFilter::Discharging, "Nur Entladen"),
        (StatusFilter::Charging, "Nur Laden / Voll"),
        (StatusFilter::Events, "Nur Ereignisse"),
    ]
    .into_iter()
    .enumerate()
    {
        status_chips = status_chips.child(chip(("ls", i), label, setup.log_status == f).on_click(
            cx.listener(move |this, _, _, cx| {
                this.setup.log_status = f;
                cx.notify();
            }),
        ));
    }

    const W: [f32; 4] = [170., 210., 80., 150.];
    let mut table = div().flex().flex_col().child(
        div()
            .flex()
            .px_5()
            .py_2()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(div().w(px(W[0])).flex_shrink_0().child("Zeitstempel"))
            .child(div().w(px(W[1])).flex_shrink_0().child("Controller"))
            .child(div().w(px(W[2])).flex_shrink_0().child("Akku"))
            .child(div().w(px(W[3])).flex_shrink_0().child("Status"))
            .child(div().flex_1().child("Berechnete ETA / Ereignis")),
    );
    if filtered.is_empty() {
        table = table.child(
            div()
                .py_10()
                .flex()
                .justify_center()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(if api.recent_logs.is_empty() {
                    "Noch keine Log-Einträge. Sobald ein Controller verbunden ist, wird im Aufzeichnungs-Intervall protokolliert."
                } else {
                    "Keine Einträge passen zu den Filtern."
                }),
        );
    }
    for row in filtered.iter().take(MAX_ROWS) {
        let ch = row.charging.to_lowercase();
        let charging = ch.contains("lädt") && !ch.contains("entlädt") || ch.contains("voll");
        let pct_color = if charging { ACCENT } else { battery_color(row.battery_percent) };
        let (sfg, sbg) = if charging {
            (TEXT, 0x0284c7cc)
        } else if ch.contains("entlädt") {
            (0xcbd5e1, 0x33415599)
        } else {
            (0xfcd34d, 0x78350f66)
        };
        table = table.child(
            div()
                .flex()
                .items_center()
                .px_5()
                .py_2()
                .text_xs()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(div().w(px(W[0])).flex_shrink_0().text_color(rgb(MUTED)).child(row.timestamp.clone()))
                .child(
                    div()
                        .w(px(W[1]))
                        .flex_shrink_0()
                        .pr_2()
                        .overflow_hidden()
                        .font_weight(FontWeight::BOLD)
                        .child(row.controller.clone()),
                )
                .child(
                    div()
                        .w(px(W[2]))
                        .flex_shrink_0()
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(rgb(pct_color))
                        .child(format!("{} %", row.battery_percent)),
                )
                .child(div().w(px(W[3])).flex_shrink_0().flex().child(badge(row.charging.clone(), sfg, sbg)))
                .child(div().flex_1().min_w_0().child(row.status_eta.clone())),
        );
    }

    let log_card = card()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .px_5()
                .py_4()
                .flex()
                .flex_col()
                .gap_3()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::BOLD).child("CSV-Protokoll & Ereignis-Log"))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(shown_path(&api.csv_log_full_path))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(badge(
                                    if shown < filtered.len() {
                                        format!("{shown} von {} / {} Einträge", filtered.len(), api.recent_logs.len())
                                    } else {
                                        format!("{} / {} Einträge", filtered.len(), api.recent_logs.len())
                                    },
                                    0xcbd5e1,
                                    0x33415599,
                                ))
                                .child(button("reload-logs", "Neu laden").on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.action(json!({ "action": "reload_logs" }));
                                        cx.notify();
                                    },
                                )))
                                .child(button("open-dir", "Ordner").on_click(cx.listener(
                                    |this, _, _, _| this.action(json!({ "action": "open_data_dir" })),
                                )))
                                .child(small_button("clear-logs", "Leeren", writable()).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if writable() {
                                            this.action(json!({ "action": "clear_csv_logs" }));
                                            cx.notify();
                                        }
                                    },
                                ))),
                        ),
                )
                .child(ctrl_chips)
                .child(status_chips),
        )
        .child(table);

    div()
        .flex()
        .flex_col()
        .gap_6()
        .child(settings)
        .child(log_card)
        .into_any_element()
}
