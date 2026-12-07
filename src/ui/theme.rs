//! Farben, kleine Bausteine (Badge, Button, Kennzahl-Zeile) und Zeichen-Helfer für GPU-Pfade.

use gpui::{
    div, point, prelude::*, px, rgb, rgba, FontWeight, PathBuilder, Pixels, Point, Rgba,
    SharedString, Window,
};

pub const BG: u32 = 0x0b1120;
pub const SIDEBAR: u32 = 0x0f172a;
pub const CARD: u32 = 0x111827;
pub const BORDER: u32 = 0x1f2937;
pub const BORDER_STRONG: u32 = 0x334155;
pub const TEXT: u32 = 0xf8fafc;
pub const MUTED: u32 = 0x94a3b8;
pub const ACCENT: u32 = 0x38bdf8;
pub const PRIMARY: u32 = 0x0284c7;
pub const GOOD: u32 = 0x10b981;
pub const WARN: u32 = 0xf59e0b;
pub const BAD: u32 = 0xef4444;

pub fn badge(text: impl Into<SharedString>, fg: u32, bg: u32) -> impl IntoElement {
    div()
        .px_2p5()
        .py_0p5()
        .rounded_md()
        .bg(rgba(bg))
        .text_color(rgb(fg))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_3()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .text_sm()
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x1e293b)))
        .child(label.into())
}

pub fn stat_row(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    color: u32,
) -> impl IntoElement {
    div()
        .flex()
        .justify_between()
        .gap_4()
        .py_1p5()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(div().text_color(rgb(MUTED)).child(label.into()))
        .child(
            div()
                .text_color(rgb(color))
                .font_weight(FontWeight::BOLD)
                .child(value.into()),
        )
}

pub fn card() -> gpui::Div {
    div()
        .rounded_xl()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(CARD))
}

/// Akkustand -> Farbe (rot unter 15 %, gelb unter 30 %).
pub fn battery_color(pct: u8) -> u32 {
    if pct < 15 {
        BAD
    } else if pct < 30 {
        WARN
    } else {
        GOOD
    }
}

/// 3 Std. 02 Min. / 45 Min.
pub fn hours_minutes(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h} Std. {m:02} Min.")
    } else {
        format!("{m} Min.")
    }
}

/// 01h 03m 44s
pub fn hms(secs: u64) -> String {
    format!("{:02}h {:02}m {:02}s", secs / 3600, (secs % 3600) / 60, secs % 60)
}

// ---------------------------------------------------------------------------------------
// Zeichnen
// ---------------------------------------------------------------------------------------

pub fn to_f(p: Pixels) -> f32 {
    f32::from(p)
}

pub fn polygon_fill(window: &mut Window, pts: &[Point<Pixels>], color: impl Into<Rgba>) {
    if pts.len() < 3 {
        return;
    }
    let mut b = PathBuilder::fill();
    b.move_to(pts[0]);
    for p in &pts[1..] {
        b.line_to(*p);
    }
    b.close();
    if let Ok(path) = b.build() {
        window.paint_path(path, color.into());
    }
}

pub fn polyline(window: &mut Window, pts: &[Point<Pixels>], width: f32, color: impl Into<Rgba>) {
    if pts.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(pts[0]);
    for p in &pts[1..] {
        b.line_to(*p);
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color.into());
    }
}

pub fn line(
    window: &mut Window,
    a: Point<Pixels>,
    b2: Point<Pixels>,
    width: f32,
    color: impl Into<Rgba>,
) {
    polyline(window, &[a, b2], width, color);
}

/// Gestrichelte Linie aus einzelnen Teilstücken (dash = Strich, gap = Lücke, in px).
pub fn dashed_line(
    window: &mut Window,
    a: Point<Pixels>,
    b2: Point<Pixels>,
    width: f32,
    dash: f32,
    gap: f32,
    color: Rgba,
) {
    let (ax, ay, bx, by) = (to_f(a.x), to_f(a.y), to_f(b2.x), to_f(b2.y));
    let len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
    if len < 0.5 {
        return;
    }
    let (ux, uy) = ((bx - ax) / len, (by - ay) / len);
    let mut b = PathBuilder::stroke(px(width));
    let mut t = 0.0;
    while t < len {
        let t2 = (t + dash).min(len);
        b.move_to(point(px(ax + ux * t), px(ay + uy * t)));
        b.line_to(point(px(ax + ux * t2), px(ay + uy * t2)));
        t += dash + gap;
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

pub fn ring(window: &mut Window, c: Point<Pixels>, r: f32, width: f32, color: impl Into<Rgba>) {
    let pts: Vec<_> = (0..=128)
        .map(|i| {
            let a = i as f32 / 128.0 * std::f32::consts::TAU;
            point(c.x + px(a.cos() * r), c.y + px(a.sin() * r))
        })
        .collect();
    polyline(window, &pts, width, color);
}

pub fn disc(window: &mut Window, c: Point<Pixels>, r: f32, color: impl Into<Rgba>) {
    let n = if r > 20.0 { 96 } else { 24 };
    let pts: Vec<_> = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            point(c.x + px(a.cos() * r), c.y + px(a.sin() * r))
        })
        .collect();
    polygon_fill(window, &pts, color);
}
