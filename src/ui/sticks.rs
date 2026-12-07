//! Stick-Drift-Tab: Kreis-Test (ausgemalt, je Grad ein Segment) und Kennzahlen pro Stick.

use controller_stats_core::app_state::{DiagnosticsDto, ReachDto};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, rgba, Bounds, FontWeight, PathBuilder, Pixels,
    Window,
};

use crate::theme::*;

const BINS: usize = 360;

#[derive(Clone)]
pub struct StickView {
    pub pos: (f32, f32),
    pub drift_pct: f32,
    pub bins: Vec<f32>,
    pub coverage: f32,
    pub reach: Option<ReachDto>,
}

impl StickView {
    pub fn left(d: &DiagnosticsDto) -> Self {
        Self {
            pos: d.left_stick,
            drift_pct: d.left_drift_pct,
            bins: d.left_circle.clone(),
            coverage: d.left_circle_coverage_pct,
            reach: d.left_reach,
        }
    }
    pub fn right(d: &DiagnosticsDto) -> Self {
        Self {
            pos: d.right_stick,
            drift_pct: d.right_drift_pct,
            bins: d.right_circle.clone(),
            coverage: d.right_circle_coverage_pct,
            reach: d.right_reach,
        }
    }
}

fn direction_label(deg: u16) -> &'static str {
    const NAMES: [&str; 8] = [
        "rechts",
        "rechts unten",
        "unten",
        "links unten",
        "links",
        "links oben",
        "oben",
        "rechts oben",
    ];
    NAMES[((deg as f32 / 45.0).round() as usize) % 8]
}

fn verdict(s: &StickView) -> (&'static str, u32) {
    match s.reach {
        Some(r) if s.coverage >= 90.0 => {
            if r.min_reach_pct >= 97.0 {
                ("Voller Ausschlag in alle Richtungen", GOOD)
            } else if r.min_reach_pct >= 92.0 {
                ("Leicht eingeschränkt", WARN)
            } else {
                ("Ausschlag eingeschränkt", BAD)
            }
        }
        _ => ("Stick am Rand kreisen lassen", MUTED),
    }
}

pub fn paint_stick(bounds: Bounds<Pixels>, s: &StickView, window: &mut Window) {
    let w = to_f(bounds.size.width);
    let h = to_f(bounds.size.height);
    let c = point(bounds.origin.x + px(w / 2.0), bounds.origin.y + px(h / 2.0));
    // Radius 1.0 = zwei Drittel der halben Kantenlänge, damit Ecken bis 1.45 sichtbar bleiben
    let unit = w.min(h) / 2.0 / 1.5;

    disc(window, c, unit * 1.48, rgb(0x020617));

    // Segmente nach Farbe gruppieren: grau = Überschuss, grün = voll, gelb/rot = zu kurz
    if s.bins.len() == BINS {
        let colors: [u32; 4] = [0x64748b59, 0x10b9818c, 0xf59e0b99, 0xef444499];
        let mut builders: Vec<PathBuilder> = (0..4).map(|_| PathBuilder::fill()).collect();
        let mut used = [false; 4];
        for (i, &r) in s.bins.iter().enumerate() {
            if r <= 0.0 {
                continue;
            }
            let g = if r > 1.03 {
                0
            } else if r >= 0.97 {
                1
            } else if r >= 0.92 {
                2
            } else {
                3
            };
            let rr = r.min(1.45) * unit;
            let a0 = (i as f32).to_radians();
            let a1 = ((i + 1) as f32).to_radians();
            let b = &mut builders[g];
            b.move_to(c);
            b.line_to(point(c.x + px(a0.cos() * rr), c.y + px(a0.sin() * rr)));
            b.line_to(point(c.x + px(a1.cos() * rr), c.y + px(a1.sin() * rr)));
            b.close();
            used[g] = true;
        }
        for (g, b) in builders.into_iter().enumerate() {
            if used[g] {
                if let Ok(path) = b.build() {
                    window.paint_path(path, rgba(colors[g]));
                }
            }
        }
    }

    ring(window, c, unit, 1.5, rgba(0x94a3b8cc));
    ring(window, c, unit / 2.0, 1.0, rgba(0x94a3b84d));
    let e = unit * 1.45;
    line(window, point(c.x - px(e), c.y), point(c.x + px(e), c.y), 1.0, rgba(0x94a3b84d));
    line(window, point(c.x, c.y - px(e)), point(c.x, c.y + px(e)), 1.0, rgba(0x94a3b84d));

    let p = point(c.x + px(s.pos.0 * unit), c.y + px(s.pos.1 * unit));
    line(window, c, p, 2.0, rgb(0x0ea5e9));
    disc(window, p, 6.0, rgb(ACCENT));
}

pub fn stick_card(
    title: &'static str,
    s: StickView,
    reset_button: gpui::Stateful<gpui::Div>,
) -> impl IntoElement {
    let (verdict_text, verdict_color) = verdict(&s);
    let drift_color = if s.drift_pct < 3.5 {
        GOOD
    } else if s.drift_pct < 8.0 {
        WARN
    } else {
        BAD
    };
    let dash = || "–".to_string();
    let weakest = s
        .reach
        .map(|r| format!("{:.0} % · {}", r.min_reach_pct, direction_label(r.min_reach_deg)))
        .unwrap_or_else(dash);
    let deficit = s
        .reach
        .map(|r| format!("{:.1} %", r.avg_deficit_pct))
        .unwrap_or_else(dash);
    let max_reach = s
        .reach
        .map(|r| format!("{:.0} %", r.max_reach_pct))
        .unwrap_or_else(dash);
    let coverage = format!("{:.0} %", s.coverage);
    let drift = format!("{:.2} %", s.drift_pct);
    let xy = format!("{:+.3} / {:+.3}", s.pos.0, s.pos.1);
    let drift_badge = format!("Ruhe-Abweichung {:.1} %", s.drift_pct);

    card()
        .flex_1()
        .min_w(px(440.))
        .p_5()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().font_weight(FontWeight::BOLD).child(title))
                .child(badge(drift_badge, drift_color, 0x0f172acc)),
        )
        .child(
            div()
                .flex()
                .gap_6()
                .items_center()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| paint_stick(bounds, &s, window),
                    )
                    .size(px(240.)),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .text_sm()
                        .child(
                            div()
                                .pb_2()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(verdict_color))
                                .child(verdict_text),
                        )
                        .child(stat_row("Schwächste Richtung", weakest, TEXT))
                        .child(stat_row("Defizit Ø", deficit, TEXT))
                        .child(stat_row("Max. Ausschlag", max_reach, TEXT))
                        .child(stat_row("Abgedeckt", coverage, TEXT))
                        .child(stat_row("Auslenkung (radial)", drift, ACCENT))
                        .child(stat_row("X / Y", xy, TEXT))
                        .child(div().pt_3().child(reset_button)),
                ),
        )
}

/// Kopfzeile des Tabs (Eingangsrate, Anzeige-fps, Deadzone) und Hinweisleiste.
pub fn header(
    d: &DiagnosticsDto,
    fps: f32,
    reset_both: gpui::Stateful<gpui::Div>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .gap_2()
                .flex_wrap()
                .child(badge(
                    format!("Eingang: {:.0} Hz · alle {:.1} ms", d.polling_hz, d.latency_ms),
                    0x7dd3fc,
                    0x0c4a6e99,
                ))
                .child(badge(
                    format!("Anzeige: direkt · {:.0} fps", fps),
                    0xe2e8f0,
                    0x33415599,
                ))
                .child(badge(
                    format!("Empfohlene Deadzone: {:.1} %", d.recommended_deadzone_pct),
                    0xfcd34d,
                    0x78350f66,
                )),
        )
        .child(
            card()
                .flex()
                .justify_between()
                .items_center()
                .gap_4()
                .p_4()
                .text_sm()
                .child(div().flex_1().min_w_0().text_color(rgb(MUTED)).child(format!(
                    "Kreis-Test: Stick ganz nach außen drücken und langsam kreisen. Jedes \
                     Eingabe-Paket wird erfasst ({} Messpunkte). Grün = voller Ausschlag, \
                     Grau = Überschuss in den Ecken (normal), Gelb/Rot = zu kurz.",
                    d.circle_samples
                )))
                .child(reset_both),
        )
}
