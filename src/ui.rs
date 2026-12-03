//! Speech bubble that follows the head, and the "no model loaded" hint.
//!
//! Both are drawn on the CPU (`tiny-skia` shapes, `ab_glyph` text) into small premultiplied
//! RGBA images whenever their text changes; the renderer draws them as textured quads
//! over the character. Metrics are logical pixels.

// Pixel maths: values are small, non-negative and rounded on purpose.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap)]

use crate::assets::FONT;
use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

const TEAL: [u8; 3] = [0x39, 0xc5, 0xbb];
const INK: [u8; 3] = [0x1b, 0x3b, 0x3f];

/// A premultiplied RGBA image and the logical size it represents.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Physical pixels per logical pixel it was drawn at.
    pub scale: f32,
    /// Anchor in logical px from the image's top-left (bubble: bottom centre of the body;
    /// hint: centre).
    pub anchor: (f32, f32),
    /// The opaque body in logical px from the top-left: (x, y, w, h).
    pub body: (f32, f32, f32, f32),
}

impl Image {
    #[must_use]
    pub fn logical_size(&self) -> (f32, f32) {
        (self.width as f32 / self.scale, self.height as f32 / self.scale)
    }
}

fn font() -> FontRef<'static> {
    FontRef::try_from_slice(FONT).expect("bundled font is valid")
}

/// `size` is the CSS-like font size (em) in physical px.
fn px_scale(f: &FontRef<'_>, size: f32) -> PxScale {
    let upem = f.units_per_em().unwrap_or(2048.0);
    PxScale::from(size * f.height_unscaled() / upem)
}

/// Greedy word wrap at `max` px.
fn wrap(text: &str, f: &FontRef<'_>, scale: PxScale, max: f32) -> Vec<(String, f32)> {
    let sf = f.as_scaled(scale);
    let width = |s: &str| {
        let mut w = 0.0;
        let mut prev = None;
        for c in s.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id);
            prev = Some(id);
        }
        w
    };
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if !line.is_empty() && width(&candidate) > max {
                lines.push(std::mem::take(&mut line));
                word.clone_into(&mut line);
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines.into_iter().map(|l| (width(&l), l)).map(|(w, l)| (l, w)).collect()
}

fn paint(rgb: [u8; 3], a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(rgb[0], rgb[1], rgb[2], (a * 255.0).round().clamp(0.0, 255.0) as u8));
    p.anti_alias = true;
    p
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Composite text coverage (premultiplied source-over).
fn draw_text(pm: &mut Pixmap, f: &FontRef<'_>, scale: PxScale, lines: &[(String, f32)], centre_x: f32, top: f32, rgb: [u8; 3]) {
    let sf = f.as_scaled(scale);
    let line_h = sf.height() + sf.line_gap();
    let (w, h) = (pm.width(), pm.height());
    let data = pm.data_mut();
    for (i, (line, lw)) in lines.iter().enumerate() {
        let mut x = centre_x - lw / 2.0;
        let baseline = top + sf.ascent() + i as f32 * line_h;
        let mut prev = None;
        for c in line.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            let g = id.with_scale_and_position(scale, point(x, baseline));
            x += sf.h_advance(id);
            prev = Some(id);
            let Some(og) = f.outline_glyph(g) else { continue };
            let b = og.px_bounds();
            og.draw(|gx, gy, cov| {
                let (px, py) = (b.min.x as i64 + i64::from(gx), b.min.y as i64 + i64::from(gy));
                if px < 0 || py < 0 || px >= i64::from(w) || py >= i64::from(h) {
                    return;
                }
                let idx = (py as usize * w as usize + px as usize) * 4;
                let a = cov.clamp(0.0, 1.0);
                for (k, ch) in rgb.iter().enumerate() {
                    let d = f32::from(data[idx + k]);
                    data[idx + k] = (f32::from(*ch) * a + d * (1.0 - a)).round() as u8;
                }
                let da = f32::from(data[idx + 3]);
                data[idx + 3] = (255.0 * a + da * (1.0 - a)).round() as u8;
            });
        }
    }
}

/// The speech bubble: white rounded box, teal border, soft shadow, tail below.
#[must_use]
pub fn bubble(text: &str, scale: f32) -> Option<Image> {
    let f = font();
    let s = scale;
    let fs = px_scale(&f, 15.0 * s);
    let (pad_x, pad_y, border, radius, max_w) = (14.0 * s, 8.0 * s, 2.0 * s, 16.0 * s, 240.0 * s);
    let lines = wrap(text, &f, fs, max_w - 2.0 * (pad_x + border));
    let sf = f.as_scaled(fs);
    let text_w = lines.iter().map(|l| l.1).fold(0.0, f32::max);
    let text_h = lines.len() as f32 * (sf.height() + sf.line_gap()) - sf.line_gap();
    let (bw, bh) = ((text_w + 2.0 * (pad_x + border)).ceil(), (text_h + 2.0 * (pad_y + border)).ceil());
    let margin = 14.0 * s; // shadow blur room
    let tail = 15.0 * s;
    let (w, h) = ((bw + 2.0 * margin).ceil(), (bh + margin + tail.max(margin) + 3.0 * s).ceil());
    let mut pm = Pixmap::new(w as u32, h as u32)?;
    let (x0, y0) = (margin, margin);
    // Shadow: a few widening translucent layers approximate the 10 px blur.
    for i in 0..6 {
        let g = i as f32 * 1.8 * s;
        if let Some(p) = rounded(x0 - g, y0 + 3.0 * s - g, bw + 2.0 * g, bh + 2.0 * g, radius + g) {
            pm.fill_path(&p, &paint([0, 0, 0], 0.18 / 6.0), FillRule::Winding, Transform::identity(), None);
        }
    }
    let body = rounded(x0, y0, bw, bh, radius)?;
    pm.fill_path(&body, &paint([255, 255, 255], 1.0), FillRule::Winding, Transform::identity(), None);
    let inset = rounded(x0 + border / 2.0, y0 + border / 2.0, bw - border, bh - border, radius - border / 2.0)?;
    pm.stroke_path(&inset, &paint(TEAL, 1.0), &Stroke { width: border, ..Stroke::default() }, Transform::identity(), None);
    // Tail: a small teal triangle under the middle (the "▼" glyph of the old UI).
    let cx = x0 + bw / 2.0;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 6.5 * s, y0 + bh + 1.0 * s);
    pb.line_to(cx + 6.5 * s, y0 + bh + 1.0 * s);
    pb.line_to(cx, y0 + bh + 11.0 * s);
    pb.close();
    if let Some(p) = pb.finish() {
        pm.fill_path(&p, &paint(TEAL, 1.0), FillRule::Winding, Transform::identity(), None);
    }
    draw_text(&mut pm, &f, fs, &lines, cx, y0 + border + pad_y, INK);
    Some(Image {
        width: pm.width(),
        height: pm.height(),
        rgba: pm.take(),
        scale,
        anchor: (cx / s, (y0 + bh) / s),
        body: (x0 / s, y0 / s, bw / s, bh / s),
    })
}

/// A heart that floats up from her head when she is patted (Desktop Mate's `heartEff`).
#[must_use]
pub fn heart(scale: f32) -> Option<Image> {
    let s = scale;
    let (w, h) = (34.0 * s, 32.0 * s);
    let mut pm = Pixmap::new(w.ceil() as u32, h.ceil() as u32)?;
    // Two lobes and a point, as cubic curves, inset for the outline.
    let (cx, top, bottom, m) = (w / 2.0, 9.0 * s, h - 3.0 * s, 3.0 * s);
    let mut pb = PathBuilder::new();
    pb.move_to(cx, bottom);
    pb.cubic_to(cx - 6.0 * s, bottom - 6.0 * s, m, h * 0.55, m, top + 1.0 * s);
    pb.cubic_to(m, m - 1.0 * s, cx - 2.0 * s, m - 2.0 * s, cx, top);
    pb.cubic_to(cx + 2.0 * s, m - 2.0 * s, w - m, m - 1.0 * s, w - m, top + 1.0 * s);
    pb.cubic_to(w - m, h * 0.55, cx + 6.0 * s, bottom - 6.0 * s, cx, bottom);
    pb.close();
    let path = pb.finish()?;
    pm.fill_path(&path, &paint([0xff, 0x5c, 0x9a], 1.0), FillRule::Winding, Transform::identity(), None);
    pm.stroke_path(&path, &paint([255, 255, 255], 1.0), &Stroke { width: 2.0 * s, ..Stroke::default() }, Transform::identity(), None);
    let (lw, lh) = (pm.width() as f32 / s, pm.height() as f32 / s);
    Some(Image { width: pm.width(), height: pm.height(), rgba: pm.take(), scale, anchor: (lw / 2.0, lh / 2.0), body: (0.0, 0.0, lw, lh) })
}

pub const HINT: &str =
    "No VRM model loaded yet.\nClick here to choose a Miku .vrm file\n(or put one in the \"models\" folder next to the app)";

/// The "no model" panel: dark translucent rounded box with a teal border.
#[must_use]
pub fn hint(scale: f32) -> Option<Image> {
    let f = font();
    let s = scale;
    let fs = px_scale(&f, 15.0 * s);
    let (pad_x, pad_y, border, radius) = (26.0 * s, 18.0 * s, 2.0 * s, 14.0 * s);
    let lines = wrap(HINT, &f, fs, f32::MAX);
    let sf = f.as_scaled(fs);
    let text_w = lines.iter().map(|l| l.1).fold(0.0, f32::max);
    let text_h = lines.len() as f32 * (sf.height() + sf.line_gap()) - sf.line_gap();
    let (bw, bh) = ((text_w + 2.0 * (pad_x + border)).ceil(), (text_h + 2.0 * (pad_y + border)).ceil());
    let mut pm = Pixmap::new(bw as u32, bh as u32)?;
    let body = rounded(0.0, 0.0, bw, bh, radius)?;
    pm.fill_path(&body, &paint([20, 40, 44], 0.92), FillRule::Winding, Transform::identity(), None);
    let inset = rounded(border / 2.0, border / 2.0, bw - border, bh - border, radius - border / 2.0)?;
    pm.stroke_path(&inset, &paint(TEAL, 1.0), &Stroke { width: border, ..Stroke::default() }, Transform::identity(), None);
    draw_text(&mut pm, &f, fs, &lines, bw / 2.0, border + pad_y, [255, 255, 255]);
    Some(Image {
        width: pm.width(),
        height: pm.height(),
        rgba: pm.take(),
        scale,
        anchor: (bw / 2.0 / s, bh / 2.0 / s),
        body: (0.0, 0.0, bw / s, bh / s),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn bubble_wraps_long_lines_and_keeps_its_width_limit() {
        let short = super::bubble("Hi there! ♪", 1.0).unwrap();
        let long = super::bubble("Don't forget to drink water! Take a little stretch break? La la la~", 1.0).unwrap();
        assert!(long.body.2 <= 240.5, "max width: {}", long.body.2);
        assert!(long.body.3 > short.body.3 * 1.5, "wrapped onto more lines");
        // Something was drawn: opaque white body pixels exist.
        assert!(short.rgba.chunks(4).any(|p| p == [255, 255, 255, 255]));
        let h = super::hint(2.0).unwrap();
        assert!((h.scale - 2.0).abs() < f32::EPSILON && h.width > 300);
    }
}
