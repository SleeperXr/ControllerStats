//! Akku & ETA-Tab: Kennzahlen, Entladeverlauf seit der letzten Ladung mit Projektion bis 0 %.

use chrono::{Duration as ChronoDuration, Local};
use controller_stats_core::app_state::ControllerDto;
use gpui::{
    canvas, div, point, prelude::*, px, rgb, rgba, Bounds, Context, FontWeight, Pixels, Window,
};
use serde_json::json;

use crate::theme::*;
use crate::{writable, NativeApp};

fn locked(b: gpui::Stateful<gpui::Div>, enabled: bool) -> gpui::Stateful<gpui::Div> {
    if enabled {
        b
    } else {
        b.opacity(0.45).cursor_default()
    }
}

fn select_button(id: impl Into<gpui::ElementId>, label: String, active: bool) -> gpui::Stateful<gpui::Div> {
    let b = button(id, label);
    if active {
        b.bg(rgb(PRIMARY)).border_color(rgb(PRIMARY))
    } else {
        b
    }
}

/// Verbaute Kapazität (Akku-Umbau) und Akku-Training.
fn calibration(c: &ControllerDto, cx: &mut Context<NativeApp>) -> impl IntoElement {
    let w = writable();
    let id = c.id.clone();
    let send = move |action: &'static str, extra: Option<(&'static str, u64)>| {
        let id = id.clone();
        move |this: &mut NativeApp, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<NativeApp>| {
            if !writable() {
                return;
            }
            let mut body = json!({ "action": action, "controller_id": id });
            if let Some((k, v)) = extra {
                body[k] = json!(v);
            }
            this.action(body);
            cx.notify();
        }
    };

    let cap = c.installed_capacity_mah as u64;
    let mut presets = div().flex().flex_wrap().items_center().gap_2();
    for (i, (mah, label)) in [
        (c.stock_capacity_mah as u64, format!("{} mAh (Original)", c.stock_capacity_mah)),
        (2000, "2000 mAh".into()),
        (2500, "2500 mAh".into()),
        (2600, "2600 mAh PAXO".into()),
        (3000, "3000 mAh".into()),
    ]
    .into_iter()
    .enumerate()
    {
        presets = presets.child(
            locked(select_button(("cap", i), label, cap == mah), w)
                .on_click(cx.listener(send("set_capacity", Some(("capacity_mah", mah))))),
        );
    }
    presets = presets
        .child(
            locked(button("cap-down", "– 50"), w && cap > 800)
                .on_click(cx.listener(send("set_capacity", Some(("capacity_mah", cap.saturating_sub(50).max(800)))))),
        )
        .child(
            div()
                .w(px(90.))
                .flex()
                .justify_center()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(ACCENT))
                .child(format!("{cap} mAh")),
        )
        .child(
            locked(button("cap-up", "+ 50"), w && cap < 4500)
                .on_click(cx.listener(send("set_capacity", Some(("capacity_mah", (cap + 50).min(4500)))))),
        );

    let calibrated = c.training_step >= 4;
    let offset_label = if c.cable_unplug_offset_pct > 0 {
        format!("100→80 % Drop aktiv (+{} %)", c.cable_unplug_offset_pct)
    } else {
        "100→80 % Kabel-Drop kompensieren".to_string()
    };
    let mut training_buttons = div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(
            locked(select_button("unplug", offset_label, c.cable_unplug_offset_pct > 0), w)
                .on_click(cx.listener(send("toggle_unplug_offset", None))),
        )
        .child(
            locked(button("training-reset", "Frischer Akku-Wechsel (Training neu)"), w)
                .on_click(cx.listener(send("start_battery_training", None))),
        );
    if !calibrated {
        training_buttons = training_buttons.child(
            locked(button("training-done", "Als kalibriert markieren"), w)
                .on_click(cx.listener(send("mark_training_calibrated", None))),
        );
    }

    card()
        .p_5()
        .flex()
        .flex_col()
        .gap_4()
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
                        .child(div().text_sm().font_weight(FontWeight::BOLD).child("Verbaute Akku-Kapazität (Umbau)"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("Nur für die Akku-Gesundheit. Die Laufzeit kommt ausschließlich aus echten Messungen."),
                        ),
                )
                .child(presets),
        )
        .child(div().h(px(1.)).bg(rgb(BORDER)))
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
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_sm().font_weight(FontWeight::BOLD).child("Akku-Training"))
                                .child(badge(
                                    format!("{} ({} %)", c.training_phase_label, c.training_progress_pct),
                                    if calibrated { GOOD } else { WARN },
                                    if calibrated { 0x064e3b99 } else { 0x78350f66 },
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(format!(
                                    "Gemessener Abfall gesamt: {} % · gemessene 10-%-Reserve: {}",
                                    c.observed_discharge_drop_pct,
                                    if c.learned_tail_reserve_secs > 0 {
                                        hours_minutes(c.learned_tail_reserve_secs)
                                    } else {
                                        "noch keine".into()
                                    }
                                )),
                        ),
                )
                .child(training_buttons),
        )
        .child(
            div()
                .h(px(8.))
                .w_full()
                .rounded_full()
                .bg(rgb(0x1e293b))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(rgb(if calibrated { GOOD } else { WARN }))
                        .w(gpui::relative(c.training_progress_pct.min(100) as f32 / 100.0)),
                ),
        )
}

fn kpi(title: &'static str, value: String, value_color: u32, sub: String) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(200.))
        .px_5()
        .py_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(title),
        )
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(rgb(value_color))
                .child(value),
        )
        .child(div().text_sm().text_color(rgb(0xcbd5e1)).child(sub))
}

/// Verlauf (Minuten, Prozent) und Länge der Projektion bis 0 % in Minuten.
struct ChartData {
    points: Vec<(f32, f32)>,
    projection_min: Option<f32>,
}

fn paint_chart(bounds: Bounds<Pixels>, data: &ChartData, window: &mut Window) {
    let x0 = to_f(bounds.origin.x);
    let y0 = to_f(bounds.origin.y);
    let w = to_f(bounds.size.width);
    let h = to_f(bounds.size.height);
    let to_xy = |min: f32, pct: f32, max_min: f32| {
        point(px(x0 + min / max_min * w), px(y0 + (1.0 - pct / 100.0) * h))
    };

    for pct in [0.0f32, 25.0, 50.0, 75.0, 100.0] {
        let y = y0 + (1.0 - pct / 100.0) * h;
        line(
            window,
            point(px(x0), px(y)),
            point(px(x0 + w), px(y)),
            1.0,
            rgba(0x33415588),
        );
    }

    let Some(&(last_min, last_pct)) = data.points.last() else {
        return;
    };
    let max_min = (last_min + data.projection_min.unwrap_or(0.0)).max(1.0);

    // Fläche unter dem gemessenen Verlauf
    let mut area: Vec<_> = data
        .points
        .iter()
        .map(|&(m, p)| to_xy(m, p, max_min))
        .collect();
    area.push(to_xy(last_min, 0.0, max_min));
    area.push(to_xy(data.points[0].0, 0.0, max_min));
    polygon_fill(window, &area, rgba(0x10b98126));

    let pts: Vec<_> = data
        .points
        .iter()
        .map(|&(m, p)| to_xy(m, p, max_min))
        .collect();
    polyline(window, &pts, 2.5, rgb(GOOD));
    if data.points.len() <= 40 {
        for p in &pts {
            disc(window, *p, 3.0, rgb(GOOD));
        }
    }

    if let Some(proj) = data.projection_min {
        if proj > 0.0 {
            dashed_line(
                window,
                to_xy(last_min, last_pct, max_min),
                to_xy(last_min + proj, 0.0, max_min),
                2.0,
                7.0,
                5.0,
                rgb(ACCENT),
            );
        }
    }
    disc(window, to_xy(last_min, last_pct, max_min), 5.0, rgb(TEXT));
}

fn hours_label(min: f32) -> String {
    if min >= 120.0 {
        format!("{:.0} h", min / 60.0)
    } else if min >= 60.0 {
        format!("{:.1} h", min / 60.0)
    } else {
        format!("{:.0} min", min)
    }
}

pub fn battery_tab(c: &ControllerDto, cx: &mut Context<NativeApp>) -> impl IntoElement {
    let pct_color = battery_color(c.battery_percent);
    let status = format!("Status: {}", c.charging_state);

    let (eta_value, eta_sub) = match c.eta_remaining_secs {
        Some(secs) if !c.is_charging => {
            let empty_at = Local::now() + ChronoDuration::seconds(secs as i64);
            (
                hours_minutes(secs),
                format!("Leer um ~{} Uhr", empty_at.format("%H:%M")),
            )
        }
        _ => ("–".to_string(), c.eta_status.clone()),
    };

    // Kurze Werte in der großen Zeile, Erklärung darunter (sonst bricht die Kachel um)
    let (reserve_value, reserve_color) = if c.mod_reserve_secs >= 60 {
        (format!("+{}", hours_minutes(c.mod_reserve_secs)), ACCENT)
    } else if c.learned_tail_reserve_secs > 0 {
        ("+0 Min.".to_string(), TEXT)
    } else {
        ("–".to_string(), MUTED)
    };
    let reserve_sub = if c.learned_tail_reserve_secs > 0 {
        format!(
            "Gemessen: {} auf ≤ 10 %",
            hours_minutes(c.learned_tail_reserve_secs)
        )
    } else {
        "Noch nicht gemessen".to_string()
    };

    let (cycle_title, cycle_value, cycle_sub) = match &c.discharge_cycle {
        Some(cy) => (
            if cy.completed {
                "Letzter Entlade-Zyklus"
            } else {
                "Laufzeit seit Ladung"
            },
            hms(cy.runtime_secs),
            format!(
                "{} % → {} % · {} Sitzungen",
                cy.start_battery_pct, cy.current_battery_pct, cy.session_count
            ),
        ),
        None => (
            "Diese Sitzung",
            hms(c.session_playtime_secs),
            format!("seit Start bei {} %", c.session_start_battery),
        ),
    };

    let (source_label, samples) = match &c.discharge_cycle {
        Some(cy) if cy.samples.len() >= 2 => ("Seit Ladung", &cy.samples),
        _ => ("Diese Sitzung", &c.history),
    };
    let chart = ChartData {
        points: samples
            .iter()
            .map(|s| (s.elapsed_minutes as f32, s.battery_percent as f32))
            .collect(),
        projection_min: c
            .eta_remaining_secs
            .filter(|_| !c.is_charging)
            .map(|s| s as f32 / 60.0),
    };
    let total_min =
        chart.points.last().map(|p| p.0).unwrap_or(0.0) + chart.projection_min.unwrap_or(0.0);

    let header = div()
        .flex()
        .items_center()
        .gap_3()
        .flex_wrap()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::EXTRA_BOLD)
                .child(c.name.clone()),
        )
        .child(badge(c.connection_badge.clone(), 0x7dd3fc, 0x0c4a6e99))
        .when_some(c.mac_address.clone(), |d, mac| {
            d.child(badge(format!("MAC: {mac}"), 0xcbd5e1, 0x33415599))
        });

    let kpis = card()
        .flex()
        .flex_wrap()
        .child(kpi(
            "Akkustand & Status",
            format!("{} %", c.battery_percent),
            pct_color,
            status,
        ))
        .child(kpi("Berechnete Restlaufzeit", eta_value, TEXT, eta_sub))
        .child(kpi(
            "Reserve letzte 10-%-Stufe",
            reserve_value,
            reserve_color,
            reserve_sub,
        ))
        .child(kpi(cycle_title, cycle_value, TEXT, cycle_sub));

    let chart_card = card()
        .p_5()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child("Entladeverlauf & Restlaufzeit-Projektion"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(badge(source_label, TEXT, 0x0284c7cc))
                        .child(div().text_color(rgb(GOOD)).child("● Gemessen"))
                        .child(div().text_color(rgb(ACCENT)).child("- - Projektion bis 0 %")),
                ),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .h(px(260.))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .children(["100 %", "75 %", "50 %", "25 %", "0 %"]),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| paint_chart(bounds, &chart, window),
                            )
                            .w_full()
                            .h(px(260.)),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("0")
                                .child(hours_label(total_min / 2.0))
                                .child(hours_label(total_min)),
                        ),
                ),
        );

    let stats = card()
        .p_5()
        .flex()
        .flex_col()
        .text_sm()
        .child(div().pb_2().font_weight(FontWeight::BOLD).child("Akku-Statistik"))
        .child(stat_row(
            "Akku-Gesundheit (Schätzung)",
            format!("{} %", c.battery_health_pct),
            TEXT,
        ))
        .child(stat_row("Ladezyklen", c.total_charge_cycles.to_string(), TEXT))
        .child(stat_row(
            "Gespeicherte Sitzungen",
            c.session_count.to_string(),
            TEXT,
        ))
        .child(stat_row(
            "Ø Sitzungsdauer",
            format!("{:.1} Std.", c.avg_session_hours),
            TEXT,
        ))
        .child(stat_row(
            "Ø Entladerate",
            format!("{:.1} %/Std.", c.avg_discharge_rate),
            TEXT,
        ))
        .child(stat_row(
            "Verbaute Kapazität",
            format!(
                "{} mAh (Original {} mAh)",
                c.installed_capacity_mah, c.stock_capacity_mah
            ),
            TEXT,
        ));

    div()
        .flex()
        .flex_col()
        .gap_5()
        .child(header)
        .child(kpis)
        .child(chart_card)
        .child(calibration(c, cx))
        .child(stats)
}
