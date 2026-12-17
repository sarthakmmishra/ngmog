//! SVG export of what the plot painted: the shapes egui drew this frame,
//! written out as vector lines, circles and text.

use std::fmt::Write;

use eframe::egui::{Color32, Rect, Shape, epaint::ColorMode};

fn rgb(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// Colour and opacity attributes, or None for a transparent colour.
fn paint(attr: &str, c: Color32) -> Option<String> {
    (c.a() > 0).then(|| {
        let mut s = format!(r#" {attr}="{}""#, rgb(c));
        if c.a() < 255 {
            let _ = write!(s, r#" {attr}-opacity="{:.3}""#, c.a() as f32 / 255.0);
        }
        s
    })
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The shapes that lie inside `area`, as an SVG document with `bg` behind them.
pub fn from_shapes<'a>(shapes: impl Iterator<Item = &'a Shape>, area: Rect, bg: Color32) -> String {
    let (w, h) = (area.width(), area.height());
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="{:.1} {:.1} {w:.1} {h:.1}" font-family="monospace">
<rect x="{:.1}" y="{:.1}" width="{w:.1}" height="{h:.1}" fill="{}"/>
"#,
        area.left(),
        area.top(),
        area.left(),
        area.top(),
        rgb(bg)
    );
    let inside = area.expand(2.0);
    for s in shapes {
        shape(&mut out, s, inside);
    }
    out.push_str("</svg>\n");
    out
}

fn shape(out: &mut String, s: &Shape, area: Rect) {
    if !area.intersects(s.visual_bounding_rect()) || !area.contains_rect(s.visual_bounding_rect().shrink(0.5)) {
        // Only what lies inside the plot: panel backgrounds and other widgets are left out.
        if !matches!(s, Shape::Vec(_)) {
            return;
        }
    }
    let pts = |p: &[eframe::egui::Pos2]| p.iter().map(|p| format!("{:.1},{:.1}", p.x, p.y)).collect::<Vec<_>>().join(" ");
    match s {
        Shape::Vec(v) => v.iter().for_each(|s| shape(out, s, area)),
        Shape::LineSegment { points, stroke } => {
            if let Some(c) = paint("stroke", stroke.color) {
                let [a, b] = points;
                let _ = writeln!(out, r#"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"{c} stroke-width="{}"/>"#, a.x, a.y, b.x, b.y, stroke.width);
            }
        }
        Shape::Path(p) => {
            let stroke = match &p.stroke.color {
                ColorMode::Solid(c) if p.stroke.width > 0.0 => paint("stroke", *c).map(|c| format!(r#"{c} stroke-width="{}""#, p.stroke.width)),
                _ => None,
            };
            let fill = paint("fill", p.fill).unwrap_or_else(|| r#" fill="none""#.into());
            let tag = if p.closed { "polygon" } else { "polyline" };
            let _ = writeln!(out, r#"<{tag} points="{}"{fill}{} stroke-linejoin="round"/>"#, pts(&p.points), stroke.unwrap_or_default());
        }
        Shape::Circle(c) => {
            let fill = paint("fill", c.fill).unwrap_or_else(|| r#" fill="none""#.into());
            let stroke = paint("stroke", c.stroke.color).map(|s| format!(r#"{s} stroke-width="{}""#, c.stroke.width)).unwrap_or_default();
            let _ = writeln!(out, r#"<circle cx="{:.1}" cy="{:.1}" r="{:.1}"{fill}{stroke}/>"#, c.center.x, c.center.y, c.radius);
        }
        Shape::Rect(r) => {
            let fill = paint("fill", r.fill).unwrap_or_else(|| r#" fill="none""#.into());
            let stroke = paint("stroke", r.stroke.color).map(|s| format!(r#"{s} stroke-width="{}""#, r.stroke.width)).unwrap_or_default();
            let _ = writeln!(
                out,
                r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="{}"{fill}{stroke}/>"#,
                r.rect.left(),
                r.rect.top(),
                r.rect.width(),
                r.rect.height(),
                r.corner_radius.nw
            );
        }
        Shape::Text(t) => {
            let g = &t.galley;
            let fmt = g.job.sections.first().map(|s| &s.format);
            let size = fmt.map_or(12.0, |f| f.font_id.size);
            let color = t.override_text_color.or(fmt.map(|f| f.color)).filter(|c| *c != Color32::PLACEHOLDER).unwrap_or(t.fallback_color);
            for row in &g.rows {
                let Some(first) = row.row.glyphs.first() else { continue };
                let text: String = row.row.glyphs.iter().map(|g| g.chr).collect();
                let (x, y) = (t.pos.x + row.pos.x + first.pos.x, t.pos.y + row.pos.y + first.pos.y);
                let fill = paint("fill", color).unwrap_or_default();
                let _ = writeln!(out, r#"<text x="{x:.1}" y="{y:.1}" font-size="{size}"{fill} xml:space="preserve">{}</text>"#, esc(&text));
            }
        }
        _ => {} // meshes and callbacks: the plot draws none
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Stroke, pos2};

    #[test]
    fn keeps_only_shapes_inside() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
        let inside = Shape::line_segment([pos2(1.0, 1.0), pos2(90.0, 40.0)], Stroke::new(1.0, Color32::RED));
        let outside = Shape::line_segment([pos2(200.0, 1.0), pos2(300.0, 40.0)], Stroke::new(1.0, Color32::RED));
        let svg = from_shapes([inside, outside].iter(), area, Color32::BLACK);
        assert_eq!(svg.matches("<line").count(), 1);
        assert!(svg.contains(r##"stroke="#ff0000""##));
    }
}
