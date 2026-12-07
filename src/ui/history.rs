//! Historie-Tab: Lebenszeit-Kennzahlen, Akku-Verlaufskurve und Sitzungsarchiv.
//!
//! Zeigt einen verbundenen Controller (mit Live-Sitzung) oder ein Offline-Profil aus dem Archiv.
//! Ein Klick auf eine Sitzung zeigt deren Kurve; "Aktive Sitzung" zeigt den Live-Verlauf.

use controller_stats_core::models::ControllerSessionRecord;
use controller_stats_core::app_state::{ControllerDto, ControllerProfileDto};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, FontWeight, Pixels,
    SharedString, Window,
};

use serde_json::json;

use crate::theme::*;
use crate::{writable, NativeApp};

/// Knopf mit Zwei-Klick-Bestätigung: erster Klick fragt nach, zweiter führt aus.
fn confirm_button(
    app: &NativeApp,
    id: impl Into<gpui::ElementId>,
    key: String,
    label: &'static str,
    ask: &'static str,
    body: serde_json::Value,
    cx: &mut Context<NativeApp>,
) -> gpui::Stateful<gpui::Div> {
    let armed = app.confirm.as_deref() == Some(key.as_str());
    let w = writable();
    let b = button(id, if armed { ask } else { label });
    let b = if armed {
        b.bg(rgba(0xef444433)).border_color(rgb(BAD)).text_color(rgb(0xfca5a5))
    } else if w {
        b
    } else {
        b.opacity(0.45).cursor_default()
    };
    b.on_click(cx.listener(move |this, _, _, cx| {
        cx.stop_propagation();
        if !writable() {
            return;
        }
        if this.confirm.as_deref() == Some(key.as_str()) {
            this.action(body.clone());
        } else {
            this.confirm = Some(key.clone());
        }
        cx.notify();
    }))
}

const CHARGE: u32 = 0x38bdf8;

fn minutes_label(min: f64) -> String {
    let total = min.max(0.0).round() as u64;
    if total >= 60 {
        format!("{} Std. {} Min.", total / 60, total % 60)
    } else {
        format!("{total} Min.")
    }
}

fn kpi(title: &'static str, value: String, color: u32, sub: String) -> impl IntoElement {
    card()
        .flex_1()
        .min_w(px(210.))
        .p_5()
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
                .text_color(rgb(color))
                .child(value),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).child(sub))
}

struct Curve {
    points: Vec<(f32, f32)>,
    charging: bool,
}

fn paint_curve(bounds: Bounds<Pixels>, curve: &Curve, window: &mut Window) {
    let x0 = to_f(bounds.origin.x);
    let y0 = to_f(bounds.origin.y);
    let w = to_f(bounds.size.width);
    let h = to_f(bounds.size.height);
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
    if curve.points.is_empty() {
        return;
    }
    let first = curve.points[0].0;
    let span = (curve.points.last().unwrap().0 - first).max(1.0);
    let xy = |m: f32, p: f32| point(px(x0 + (m - first) / span * w), px(y0 + (1.0 - p / 100.0) * h));
    let color = if curve.charging { CHARGE } else { GOOD };

    let pts: Vec<_> = curve.points.iter().map(|&(m, p)| xy(m, p)).collect();
    let mut area = pts.clone();
    area.push(xy(curve.points.last().unwrap().0, 0.0));
    area.push(xy(first, 0.0));
    polygon_fill(window, &area, rgba((color << 8) | 0x26));
    polyline(window, &pts, 2.5, rgb(color));
    if pts.len() <= 40 {
        for p in &pts {
            disc(window, *p, 3.0, rgb(color));
        }
    }
}

/// Spalten der Sitzungsliste (Breiten in px, letzte Spalte füllt den Rest).
const COLS: [f32; 6] = [225., 100., 175., 115., 135., 65.];

fn cell(width: f32, content: impl IntoElement) -> impl IntoElement {
    div().w(px(width)).flex_shrink_0().child(content)
}

fn battery_span(start: u8, end: u8, charging: bool) -> impl IntoElement {
    let diff = end as i32 - start as i32;
    let pct_color = |p: u8| if charging { CHARGE } else { battery_color(p) };
    let (diff_text, diff_color) = match diff {
        0 => ("(±0 %)".to_string(), MUTED),
        d if d < 0 => (format!("(-{} %)", -d), WARN),
        d => (format!("(+{d} %)"), GOOD),
    };
    div()
        .flex()
        .gap_1p5()
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(pct_color(start)))
                .child(format!("{start} %")),
        )
        .child(div().text_color(rgb(MUTED)).child("→"))
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(pct_color(end)))
                .child(format!("{end} %")),
        )
        .child(div().text_xs().text_color(rgb(diff_color)).child(diff_text))
}

fn drift_span(left: f32, right: f32) -> impl IntoElement {
    let col = |v: f32| if v > 3.0 { WARN } else { GOOD };
    div()
        .flex()
        .gap_1()
        .text_xs()
        .child(div().text_color(rgb(col(left))).child(format!("LS {left:.1} %")))
        .child(div().text_color(rgb(MUTED)).child("|"))
        .child(div().text_color(rgb(col(right))).child(format!("RS {right:.1} %")))
}

fn header_row() -> impl IntoElement {
    let labels = ["Datum & Start", "Dauer", "Akkuverlauf", "Entladerate", "Verbindung", "Rate"];
    let mut row = div()
        .flex()
        .items_center()
        .px_5()
        .py_2()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .border_b_1()
        .border_color(rgb(BORDER));
    for (w, l) in COLS.iter().zip(labels) {
        row = row.child(cell(*w, l));
    }
    row.child(div().flex_1().child("Ruhe-Drift"))
        .child(div().w(px(110.)).flex_shrink_0())
}

fn session_row(
    id: impl Into<gpui::ElementId>,
    selected: bool,
    live: bool,
    cells: [AnyElement; 7],
    trailing: Option<AnyElement>,
) -> gpui::Stateful<gpui::Div> {
    let [c0, c1, c2, c3, c4, c5, c6] = cells;
    div()
        .id(id.into())
        .flex()
        .items_center()
        .px_5()
        .py_2p5()
        .text_sm()
        .cursor_pointer()
        .border_b_1()
        .border_color(rgb(BORDER))
        .when(selected, |d| d.bg(rgba(if live { 0x0284c740 } else { 0x10b98126 })))
        .when(!selected, |d| {
            d.when(live, |d| d.bg(rgba(0x0284c714)))
                .hover(|s| s.bg(rgb(0x1e293b)))
        })
        .child(cell(COLS[0], c0))
        .child(cell(COLS[1], c1))
        .child(cell(COLS[2], c2))
        .child(cell(COLS[3], c3))
        .child(cell(COLS[4], c4))
        .child(cell(COLS[5], c5))
        .child(div().flex_1().child(c6))
        .child(div().w(px(110.)).flex_shrink_0().flex().justify_end().children(trailing))
}

fn text(s: impl Into<SharedString>, color: u32) -> AnyElement {
    div().text_color(rgb(color)).child(s.into()).into_any_element()
}

/// Kurve einer archivierten Sitzung; ohne gespeicherte Punkte reicht Start → Ende.
fn session_curve(s: &ControllerSessionRecord) -> Vec<(f32, f32)> {
    if s.samples.len() >= 2 {
        s.samples
            .iter()
            .map(|p| (p.elapsed_minutes as f32, p.battery_percent as f32))
            .collect()
    } else {
        vec![
            (0.0, s.start_battery_pct as f32),
            (s.duration_minutes.max(1.0) as f32, s.end_battery_pct as f32),
        ]
    }
}

pub fn history_tab(
    app: &NativeApp,
    ctrl: Option<&ControllerDto>,
    profile: Option<&ControllerProfileDto>,
    cx: &mut Context<NativeApp>,
) -> AnyElement {
    let sessions: &[ControllerSessionRecord] = match (profile, ctrl) {
        (Some(p), _) => &p.sessions,
        (None, Some(c)) => &c.sessions,
        _ => &[],
    };
    let name = profile
        .map(|p| p.custom_name.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| ctrl.map(|c| c.name.clone()))
        .unwrap_or_else(|| "Controller".into());
    let id_label = match profile.and_then(|p| p.mac_address.clone()).or_else(|| ctrl.and_then(|c| c.mac_address.clone())) {
        Some(mac) => format!("MAC: {mac}"),
        None => format!(
            "ID: {}",
            profile
                .map(|p| p.controller_id.clone())
                .or_else(|| ctrl.map(|c| c.id.clone()))
                .unwrap_or_default()
        ),
    };

    // ---- Welche Kurve wird gezeigt? ----
    let picked = app
        .history_session
        .as_ref()
        .and_then(|sid| sessions.iter().find(|s| &s.session_id == sid));
    let live_samples = ctrl.map(|c| c.history.as_slice()).unwrap_or(&[]);
    let (label, curve, start_pct, end_pct, duration) = if let Some(s) = picked {
        (
            format!("Archivierte Sitzung: {} – {}", s.started_at, s.ended_at),
            Curve { points: session_curve(s), charging: s.was_charging },
            s.start_battery_pct,
            s.end_battery_pct,
            minutes_label(s.duration_minutes),
        )
    } else if let (Some(c), false) = (ctrl, live_samples.is_empty()) {
        (
            "Aktive Live-Sitzung".to_string(),
            Curve {
                points: live_samples
                    .iter()
                    .map(|p| (p.elapsed_minutes as f32, p.battery_percent as f32))
                    .collect(),
                charging: c.is_charging,
            },
            live_samples[0].battery_percent,
            live_samples[live_samples.len() - 1].battery_percent,
            hms(c.session_playtime_secs),
        )
    } else if let Some(s) = sessions.first() {
        (
            format!("Letzte Sitzung: {} – {}", s.started_at, s.ended_at),
            Curve { points: session_curve(s), charging: s.was_charging },
            s.start_battery_pct,
            s.end_battery_pct,
            minutes_label(s.duration_minutes),
        )
    } else if let Some(p) = profile.filter(|p| !p.historical_samples.is_empty()) {
        let hs = &p.historical_samples;
        (
            "Gespeicherter Verlauf".to_string(),
            Curve {
                points: hs
                    .iter()
                    .map(|s| (s.elapsed_minutes as f32, s.battery_percent as f32))
                    .collect(),
                charging: false,
            },
            hs[0].battery_percent,
            hs[hs.len() - 1].battery_percent,
            minutes_label(hs[hs.len() - 1].elapsed_minutes),
        )
    } else {
        (String::new(), Curve { points: vec![], charging: false }, 0, 0, String::new())
    };
    let has_curve = !curve.points.is_empty();
    let charging_curve = curve.charging;
    let span_min = curve
        .points
        .last()
        .zip(curve.points.first())
        .map(|(l, f)| (l.0 - f.0) as f64)
        .unwrap_or(0.0);

    // ---- Aktionen ----
    let owner_id = profile
        .map(|p| p.controller_id.clone())
        .or_else(|| ctrl.map(|c| c.id.clone()))
        .unwrap_or_default();
    let mut actions = div().flex().flex_wrap().items_center().gap_2();
    if let Some(c) = ctrl {
        let cid = c.id.clone();
        let b = button("archive-now", "Sitzung jetzt archivieren");
        let b = if writable() { b } else { b.opacity(0.45).cursor_default() };
        actions = actions.child(b.on_click(cx.listener(move |this, _, _, cx| {
            if writable() {
                this.action(json!({ "action": "archive_active_session", "controller_id": cid }));
                this.history_session = None;
                cx.notify();
            }
        })));
    }
    actions = actions.child(confirm_button(
        app,
        "reset-history",
        format!("reset:{owner_id}"),
        "Historie leeren",
        "Wirklich alles leeren?",
        json!({ "action": "reset_controller_history", "controller_id": owner_id }),
        cx,
    ));
    if ctrl.is_none() && profile.is_some() {
        actions = actions.child(confirm_button(
            app,
            "delete-profile",
            format!("profile:{owner_id}"),
            "Archiv löschen",
            "Profil wirklich löschen?",
            json!({ "action": "delete_controller_profile", "controller_id": owner_id }),
            cx,
        ));
    }
    if !writable() {
        actions = actions.child(div().text_xs().text_color(rgb(MUTED)).child("Nur lesen"));
    }

    // ---- Kopfzeile ----
    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(div().text_2xl().font_weight(FontWeight::EXTRA_BOLD).child(name))
                .child(badge(id_label, 0xcbd5e1, 0x33415599))
                .child(if ctrl.is_some() {
                    badge("Live verbunden", GOOD, 0x064e3b99).into_any_element()
                } else {
                    badge("Offline / Archiv", MUTED, 0x33415599).into_any_element()
                }),
        )
        .child(actions);

    // ---- Kennzahlen ----
    let playtime = profile
        .map(|p| p.total_playtime_secs)
        .or_else(|| ctrl.map(|c| c.session_playtime_secs))
        .unwrap_or(0);
    let first_seen = profile
        .map(|p| p.first_seen.clone())
        .or_else(|| ctrl.and_then(|c| c.first_seen.clone()))
        .unwrap_or_else(|| "Neu".into());
    let health = profile
        .map(|p| p.battery_health_pct)
        .or_else(|| ctrl.map(|c| c.battery_health_pct))
        .unwrap_or(100);
    let capacity = profile
        .map(|p| p.installed_capacity_mah)
        .or_else(|| ctrl.map(|c| c.installed_capacity_mah))
        .unwrap_or(0);
    let cycles = profile
        .map(|p| p.total_charge_cycles)
        .or_else(|| ctrl.map(|c| c.total_charge_cycles))
        .unwrap_or(0);
    let (avg_h, avg_rate) = profile
        .map(|p| (p.avg_session_hours, p.avg_discharge_rate))
        .or_else(|| ctrl.map(|c| (c.avg_session_hours, c.avg_discharge_rate)))
        .unwrap_or((0.0, 0.0));

    let kpis = div()
        .flex()
        .flex_wrap()
        .gap_4()
        .child(kpi(
            "Gesamte Spielzeit",
            hours_minutes(playtime),
            TEXT,
            format!("Seit Erstregistrierung ({first_seen})"),
        ))
        .child(kpi(
            "Akku-Gesundheit (Schätzung)",
            format!("{health} %"),
            GOOD,
            format!("Kapazitäts-Erhalt vs. {capacity} mAh"),
        ))
        .child(kpi(
            "Ladezyklen",
            cycles.to_string(),
            TEXT,
            "Äquivalente zu je 100 % Entladung".into(),
        ))
        .child(kpi(
            "Ø Sitzungsdauer",
            if avg_h > 0.0 { format!("{avg_h:.1} Std.") } else { "–".into() },
            TEXT,
            if avg_rate > 0.0 {
                format!("Ø Entladerate: {avg_rate:.1} %/Std.")
            } else {
                "Ø Entladerate: noch keine Messwerte".into()
            },
        ));

    // ---- Verlaufskurve ----
    let chart = card()
        .p_5()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::BOLD).child("Akku-Verlaufskurve"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(if has_curve { label } else { "Keine Daten".into() }),
                        ),
                )
                .when(has_curve, |d| {
                    d.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(badge(
                                format!("{start_pct} % → {end_pct} %"),
                                TEXT,
                                if charging_curve { 0x0284c7cc } else { 0x064e3bcc },
                            ))
                            .child(badge(format!("Dauer: {duration}"), 0xcbd5e1, 0x33415599)),
                    )
                }),
        )
        .child(if has_curve {
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .h(px(200.))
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
                            canvas(|_, _, _| {}, move |b, _, window, _| paint_curve(b, &curve, window))
                                .w_full()
                                .h(px(200.)),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("Start")
                                .child(minutes_label(span_min / 2.0))
                                .child(minutes_label(span_min)),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .py_12()
                .flex()
                .justify_center()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("Für diesen Controller wurde noch kein Verlauf aufgezeichnet.")
                .into_any_element()
        });

    // ---- Sitzungsliste ----
    let live_selected = picked.is_none();
    let mut rows = div().flex().flex_col();
    if let Some(c) = ctrl {
        let start = if c.session_start_battery > 0 { c.session_start_battery } else { c.battery_percent };
        let rate = if c.is_charging {
            text("Lädt gerade", CHARGE)
        } else if c.discharge_rate_pct_per_hour > 0.0 {
            text(format!("{:.1} %/Std.", c.discharge_rate_pct_per_hour), TEXT)
        } else {
            text("Wird ermittelt …", MUTED)
        };
        rows = rows.child(
            session_row(
                "session-live",
                live_selected,
                true,
                [
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().size(px(8.)).rounded_full().bg(rgb(GOOD)))
                        .child(div().font_weight(FontWeight::BOLD).text_color(rgb(ACCENT)).child("Aktive Sitzung"))
                        .child(badge("Live", GOOD, 0x064e3b99))
                        .into_any_element(),
                    div().font_weight(FontWeight::BOLD).child(hms(c.session_playtime_secs)).into_any_element(),
                    battery_span(start, c.battery_percent, c.is_charging).into_any_element(),
                    rate,
                    text(c.connection_badge.clone(), MUTED),
                    text(format!("{:.0} Hz", c.diagnostics.polling_hz), MUTED),
                    drift_span(c.diagnostics.left_drift_pct, c.diagnostics.right_drift_pct).into_any_element(),
                ],
                None,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.history_session = None;
                cx.notify();
            })),
        );
        if sessions.is_empty() {
            rows = rows.child(
                div()
                    .px_5()
                    .py_5()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Die aktuelle Sitzung läuft. Beim Trennen, Laden/Abstecken oder Beenden der App wird sie hier archiviert."),
            );
        }
    }
    for (idx, s) in sessions.iter().enumerate() {
        let sid = s.session_id.clone();
        let selected = picked.map(|p| p.session_id == s.session_id).unwrap_or(false);
        rows = rows.child(
            session_row(
                ("session", idx),
                selected,
                false,
                [
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().child(s.started_at.clone()))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!("– {}", s.ended_at)))
                        .when(s.was_charging, |d| d.child(badge("Laden", CHARGE, 0x0c4a6e99)))
                        .into_any_element(),
                    div().font_weight(FontWeight::BOLD).child(minutes_label(s.duration_minutes)).into_any_element(),
                    battery_span(s.start_battery_pct, s.end_battery_pct, s.was_charging).into_any_element(),
                    if s.was_charging {
                        text("Ladesitzung", MUTED)
                    } else if s.discharge_rate_pct_per_hour > 0.0 {
                        text(format!("{:.1} %/Std.", s.discharge_rate_pct_per_hour), MUTED)
                    } else {
                        text("–", MUTED)
                    },
                    text(s.connection_type.clone(), MUTED),
                    text(format!("{:.0} Hz", s.avg_polling_hz), MUTED),
                    drift_span(s.peak_left_drift_pct, s.peak_right_drift_pct).into_any_element(),
                ],
                Some(
                    confirm_button(
                        app,
                        ("delete-session", idx),
                        format!("session:{}", s.session_id),
                        "Löschen",
                        "Sicher?",
                        json!({
                            "action": "delete_session",
                            "controller_id": owner_id,
                            "session_id": s.session_id,
                        }),
                        cx,
                    )
                    .text_xs()
                    .px_2()
                    .py_1()
                    .into_any_element(),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.history_session = Some(sid.clone());
                cx.notify();
            })),
        );
    }
    if ctrl.is_none() && sessions.is_empty() {
        rows = rows.child(
            div()
                .p_8()
                .flex()
                .justify_center()
                .text_sm()
                .text_color(rgb(MUTED))
                .child("Noch keine abgeschlossenen Sitzungen aufgezeichnet."),
        );
    }

    let table = card()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .px_5()
                .py_4()
                .flex()
                .justify_between()
                .items_center()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::BOLD).child("Aufgezeichnete Sitzungen & Archiv"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("Sitzung anklicken, um ihre Kurve oben anzuzeigen."),
                        ),
                )
                .child(badge(format!("{} Einträge", sessions.len()), 0xcbd5e1, 0x33415599)),
        )
        .child(header_row())
        .child(rows);

    div()
        .flex()
        .flex_col()
        .gap_5()
        .child(header)
        .child(kpis)
        .child(chart)
        .child(table)
        .into_any_element()
}
