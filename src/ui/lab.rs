//! Testlabor: Live-Eingaben & Tasten-Prüfung, Vibration, adaptive Trigger, Lightbar, IMU.

use std::collections::{BTreeSet, HashMap};

use controller_stats_core::app_state::{ControllerDto, DiagnosticsDto};
use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FontWeight, SharedString};
use serde_json::json;

use crate::theme::*;
use crate::NativeApp;

/// Einstellungen des Testlabors (bleiben beim Tab-Wechsel erhalten).
pub struct LabState {
    pub rumble_left: u8,
    pub rumble_right: u8,
    pub continuous: bool,
    pub trigger_target: &'static str,
    pub trigger_preset: &'static str,
    pub trigger_start: u8,
    pub trigger_force: u8,
    pub trigger_freq: u8,
    pub lightbar: u32,
    /// Bereits gedrückte Tasten je Controller (für die Prüfmatrix)
    pub tested: HashMap<String, BTreeSet<String>>,
}

impl Default for LabState {
    fn default() -> Self {
        Self {
            rumble_left: 75,
            rumble_right: 75,
            continuous: false,
            trigger_target: "both",
            trigger_preset: "off",
            trigger_start: 3,
            trigger_force: 7,
            trigger_freq: 30,
            lightbar: 0x0072ce,
            tested: HashMap::new(),
        }
    }
}

const LIGHTBAR_PRESETS: [(u32, &str); 8] = [
    (0x0072ce, "PlayStation Blau"),
    (0x00f0ff, "Cyan"),
    (0x10b981, "Smaragdgrün"),
    (0xef4444, "Rot"),
    (0xf59e0b, "Bernstein"),
    (0xa855f7, "Violett"),
    (0xffffff, "Weiß"),
    (0x000000, "Aus"),
];

/// (Modus, Anzeigename, Start, Kraft, Frequenz) – gleiche Werte wie im Web-Testlabor.
const TRIGGER_PRESETS: [(&str, &str, u8, u8, u8); 5] = [
    ("off", "Aus", 3, 7, 30),
    ("rigid", "Hair-Trigger", 4, 8, 30),
    ("feedback", "Bogen spannen", 1, 6, 30),
    ("weapon", "Schusswaffe", 2, 8, 30),
    ("vibration", "Maschinengewehr", 2, 8, 35),
];

fn chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2p5()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .border_1()
        .when(active, |d| {
            d.bg(rgb(PRIMARY))
                .border_color(rgb(PRIMARY))
                .text_color(rgb(0xffffff))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |d| {
            d.border_color(rgb(BORDER_STRONG))
                .text_color(rgb(0xcbd5e1))
                .hover(|s| s.bg(rgb(0x1e293b)))
        })
        .child(label.into())
}

fn section(title: &'static str, subtitle: &'static str) -> gpui::Div {
    card().p_5().flex().flex_col().gap_4().child(
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(div().font_weight(FontWeight::BOLD).child(title))
            .child(div().text_xs().text_color(rgb(MUTED)).child(subtitle)),
    )
}

fn label_row(label: &'static str, value: String) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .text_sm()
        .child(div().text_color(rgb(MUTED)).child(label))
        .child(div().font_weight(FontWeight::BOLD).child(value))
}

fn bar(fraction: f32, color: u32) -> impl IntoElement {
    div()
        .h(px(8.))
        .w_full()
        .rounded_full()
        .bg(rgb(0x1e293b))
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(rgb(color))
                .w(gpui::relative(fraction.clamp(0.0, 1.0))),
        )
}

fn caption(text: &'static str) -> impl IntoElement {
    div().text_sm().text_color(rgb(MUTED)).child(text)
}

pub fn lab_tab(
    app: &NativeApp,
    c: &ControllerDto,
    d: &DiagnosticsDto,
    cx: &mut Context<NativeApp>,
) -> AnyElement {
    let lab = &app.lab;
    let id = c.id.clone();
    let is_dualsense = c.kind_label.contains("DualSense") || c.name.contains("DualSense");

    // ---------------- Live-Eingaben & Tasten-Prüfung ----------------
    let tested = lab.tested.get(&id).cloned().unwrap_or_default();
    let mut pressed_row = div().flex().flex_wrap().gap_1p5();
    if d.pressed_buttons.is_empty() {
        pressed_row = pressed_row.child(caption(
            "Keine Taste gedrückt – drück nacheinander alle Tasten.",
        ));
    }
    for b in &d.pressed_buttons {
        pressed_row = pressed_row.child(badge(b.clone(), 0xffffff, 0x0284c7ff));
    }
    let mut tested_row = div().flex().flex_wrap().gap_1p5();
    for b in &tested {
        tested_row = tested_row.child(badge(b.clone(), GOOD, 0x064e3b99));
    }
    let reset_id = id.clone();
    let inputs = section(
        "Tasten-Prüfmatrix & Live-Eingaben",
        "Jede gedrückte Taste wird grün abgehakt. Trigger-Weg live in Prozent.",
    )
    .child(
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(caption("Gerade gedrückt"))
            .child(pressed_row),
    )
    .child(
        div()
            .flex()
            .gap_6()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(label_row(
                        "L2 / LT",
                        format!("{:.0} %", d.left_trigger * 100.0),
                    ))
                    .child(bar(d.left_trigger, ACCENT)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(label_row(
                        "R2 / RT",
                        format!("{:.0} %", d.right_trigger * 100.0),
                    ))
                    .child(bar(d.right_trigger, ACCENT)),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child(format!("Bereits getestet: {} Tasten", tested.len())),
                    )
                    .child(
                        button("reset-tested", "Prüfung zurücksetzen").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.lab.tested.remove(&reset_id);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(tested_row),
    );

    // ---------------- Vibration ----------------
    let mut left_chips = div().flex().gap_1p5();
    let mut right_chips = div().flex().gap_1p5();
    for (side, current) in [("left", lab.rumble_left), ("right", lab.rumble_right)] {
        for v in [0u8, 25, 50, 75, 100] {
            let el = chip((side, v as usize), format!("{v} %"), current == v).on_click(
                cx.listener(move |this, _, _, cx| {
                    if side == "left" {
                        this.lab.rumble_left = v;
                    } else {
                        this.lab.rumble_right = v;
                    }
                    // Läuft Dauer-Vibration, neue Stärke sofort übernehmen
                    if this.lab.continuous {
                        let id = this.selected_id().unwrap_or_default();
                        let (l, r) = (this.lab.rumble_left, this.lab.rumble_right);
                        this.action(json!({
                            "action": "set_rumble", "controller_id": id, "left": l, "right": r
                        }));
                    }
                    cx.notify();
                }),
            );
            if side == "left" {
                left_chips = left_chips.child(el);
            } else {
                right_chips = right_chips.child(el);
            }
        }
    }
    let pulse_id = id.clone();
    let cont_id = id.clone();
    let stop_id = id.clone();
    let continuous = lab.continuous;
    let rumble = section(
        "Vibrationsmotoren (Rumble)",
        "Links = starkes Bass-Rumpeln, rechts = feiner Buzz.",
    )
    .child(
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(caption("Linker Motor (stark)"))
            .child(left_chips)
            .child(caption("Rechter Motor (fein)"))
            .child(right_chips),
    )
    .child(
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(button("rumble-pulse", "Impuls 0,6 s").on_click(cx.listener(
                move |this, _, _, cx| {
                    let (l, r) = (this.lab.rumble_left, this.lab.rumble_right);
                    this.action(json!({
                        "action": "test_rumble", "controller_id": pulse_id,
                        "left": l, "right": r, "duration_ms": 600
                    }));
                    cx.notify();
                },
            )))
            .child(
                chip(
                    "rumble-continuous",
                    if continuous {
                        "Dauer-Vibration läuft"
                    } else {
                        "Dauer-Vibration"
                    },
                    continuous,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (l, r) = (this.lab.rumble_left, this.lab.rumble_right);
                    if this.lab.continuous {
                        this.action(json!({"action": "stop_rumble", "controller_id": cont_id}));
                    } else {
                        this.action(json!({
                            "action": "set_rumble", "controller_id": cont_id, "left": l, "right": r
                        }));
                    }
                    this.lab.continuous = !this.lab.continuous;
                    cx.notify();
                })),
            )
            .child(button("rumble-stop", "Stopp").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.action(json!({"action": "stop_rumble", "controller_id": stop_id}));
                    this.lab.continuous = false;
                    cx.notify();
                },
            ))),
    );

    // ---------------- Adaptive Trigger ----------------
    let triggers: AnyElement = if is_dualsense {
        let mut targets = div().flex().gap_1p5();
        for (t, label) in [("left", "L2"), ("right", "R2"), ("both", "Beide")] {
            targets = targets.child(
                chip(gpui::SharedString::from(format!("target-{t}")), label, lab.trigger_target == t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.lab.trigger_target = t;
                        cx.notify();
                    },
                )),
            );
        }
        let mut presets = div().flex().flex_wrap().gap_1p5();
        for (mode, label, start, force, freq) in TRIGGER_PRESETS {
            let pid = id.clone();
            presets = presets.child(
                chip(gpui::SharedString::from(format!("preset-{mode}")), label, lab.trigger_preset == mode).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.lab.trigger_preset = mode;
                        this.lab.trigger_start = start;
                        this.lab.trigger_force = force;
                        this.lab.trigger_freq = freq;
                        let target = this.lab.trigger_target;
                        this.action(json!({
                            "action": "set_trigger_effect", "controller_id": pid,
                            "trigger": target, "mode": mode,
                            "start_pos": start, "force": force, "freq": freq
                        }));
                        cx.notify();
                    },
                )),
            );
        }
        let mut starts = div().flex().gap_1();
        for v in 0u8..=9 {
            starts = starts.child(
                chip(("start", v as usize), v.to_string(), lab.trigger_start == v).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.lab.trigger_start = v;
                        cx.notify();
                    }),
                ),
            );
        }
        let mut forces = div().flex().gap_1();
        for v in 1u8..=8 {
            forces = forces.child(
                chip(("force", v as usize), v.to_string(), lab.trigger_force == v).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.lab.trigger_force = v;
                        cx.notify();
                    }),
                ),
            );
        }
        let mut freqs = div().flex().gap_1();
        for v in [10u8, 20, 30, 40, 50] {
            freqs = freqs.child(
                chip(("freq", v as usize), format!("{v} Hz"), lab.trigger_freq == v).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.lab.trigger_freq = v;
                        cx.notify();
                    }),
                ),
            );
        }
        let apply_id = id.clone();
        let reset_trig_id = id.clone();
        section(
            "Adaptive Trigger (DualSense)",
            "Preset antippen, dann L2/R2 drücken. Feinwerte mit „Eigene Werte anwenden“.",
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(caption("Ziel"))
                .child(targets),
        )
        .child(presets)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(caption("Startpunkt (Zone 0–9)"))
                .child(starts)
                .child(caption("Kraft (1–8)"))
                .child(forces)
                .child(caption("Frequenz (nur Maschinengewehr)"))
                .child(freqs),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    button("trigger-apply", "Eigene Werte anwenden").on_click(cx.listener(
                        move |this, _, _, cx| {
                            let l = &this.lab;
                            let mode = if l.trigger_preset == "off" {
                                "rigid"
                            } else {
                                l.trigger_preset
                            };
                            let body = json!({
                                "action": "set_trigger_effect", "controller_id": apply_id,
                                "trigger": l.trigger_target, "mode": mode,
                                "start_pos": l.trigger_start, "force": l.trigger_force,
                                "freq": l.trigger_freq
                            });
                            this.lab.trigger_preset = mode;
                            this.action(body);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("trigger-reset", "Trigger zurücksetzen").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.action(json!({
                                "action": "reset_triggers", "controller_id": reset_trig_id
                            }));
                            this.lab.trigger_preset = "off";
                            cx.notify();
                        },
                    )),
                ),
        )
        .into_any_element()
    } else {
        section("Adaptive Trigger", "Nur beim DualSense verfügbar.")
            .child(caption("Dieser Controller hat keine adaptiven Trigger."))
            .into_any_element()
    };

    // ---------------- Lightbar ----------------
    let lightbar: AnyElement = if is_dualsense {
        let mut swatches = div().flex().flex_wrap().gap_2();
        for (color, name) in LIGHTBAR_PRESETS {
            let lid = id.clone();
            let active = lab.lightbar == color;
            swatches = swatches.child(
                div()
                    .id(("lightbar", color as usize))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { BORDER_STRONG }))
                    .hover(|s| s.bg(rgb(0x1e293b)))
                    .child(
                        div()
                            .size(px(16.))
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(0x475569))
                            .bg(rgb(color)),
                    )
                    .child(div().text_sm().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.lab.lightbar = color;
                        this.action(json!({
                            "action": "set_lightbar",
                            "controller_id": lid,
                            "red": (color >> 16) & 0xff,
                            "green": (color >> 8) & 0xff,
                            "blue": color & 0xff,
                        }));
                        cx.notify();
                    })),
            );
        }
        section(
            "Touchpad RGB-Lightbar",
            "Farbe antippen, sie wird sofort gesetzt.",
        )
        .child(swatches)
        .into_any_element()
    } else {
        section("Lightbar", "Nur beim DualSense verfügbar.").into_any_element()
    };

    // ---------------- IMU ----------------
    let imu = &d.imu;
    let imu_card = if imu.has_imu {
        section(
            "Gyroskop & Bewegungssensor (IMU)",
            "Rohwerte des 6-Achsen-Sensors.",
        )
        .child(stat_row("Neigung (Pitch)", format!("{:+.1}°", imu.pitch_deg), TEXT))
        .child(stat_row("Rollen (Roll)", format!("{:+.1}°", imu.roll_deg), TEXT))
        .child(stat_row("Drehrate (Yaw)", format!("{:+.1} °/s", imu.yaw_dps), TEXT))
        .child(stat_row(
            "Beschleunigung X / Y / Z",
            format!(
                "{:+.2} / {:+.2} / {:+.2} G",
                imu.accel_g.0, imu.accel_g.1, imu.accel_g.2
            ),
            TEXT,
        ))
        .child(stat_row(
            "Gyro X / Y / Z",
            format!(
                "{:+.0} / {:+.0} / {:+.0} °/s",
                imu.gyro_dps.0, imu.gyro_dps.1, imu.gyro_dps.2
            ),
            TEXT,
        ))
    } else {
        section(
            "Bewegungssensor (IMU)",
            "Dieser Controller liefert keine Bewegungsdaten.",
        )
    };

    div()
        .flex()
        .flex_col()
        .gap_5()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::EXTRA_BOLD)
                .child(format!("Testlabor — {}", c.name)),
        )
        .child(inputs)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_5()
                .child(div().flex_1().min_w(px(420.)).child(rumble))
                .child(div().flex_1().min_w(px(420.)).child(lightbar)),
        )
        .child(triggers)
        .child(imu_card)
        .into_any_element()
}
