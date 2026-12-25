//! A small software canvas: rounded shapes, icons and text, drawn into a 32-bit bitmap.
//!
//! Creating a GPU device loads the graphics driver, which takes longer than everything else
//! in a launch put together. The controls are a few thousand pixels that rarely change, so
//! they are drawn on the CPU and the window never waits for a driver.
//!
//! All coordinates are in device-independent units; the canvas applies the display scale.

use crate::text::{Mask, Text};
use std::ffi::c_void;
use windows::Win32::Graphics::Gdi::*;

/// `0xAARRGGBB`, not premultiplied.
pub type Color = u32;

pub const BACKGROUND: Color = 0xFF07070A;
pub const ACCENT: Color = 0xFF4C8DFF;
pub const TEXT_PRIMARY: Color = 0xFFF3F4F6;
pub const TEXT_SECONDARY: Color = 0xFFC5CBD5;
pub const TEXT_TERTIARY: Color = 0xFF949BA7;
pub const TRACK: Color = 0x38FFFFFF;
pub const HOVER: Color = 0x1AFFFFFF;
pub const PRESSED: Color = 0x0DFFFFFF;
pub const WHITE: Color = 0xFFFFFFFF;

/// The same colour with its alpha scaled by `opacity`.
pub fn fade(color: Color, opacity: f32) -> Color {
    let alpha = ((color >> 24) as f32 * opacity.clamp(0.0, 1.0)).round() as u32;
    alpha << 24 | color & 0x00FF_FFFF
}

/// GDI's `0x00BBGGRR` form of a colour.
pub fn colorref(color: Color) -> u32 {
    (color & 0xFF) << 16 | color & 0xFF00 | color >> 16 & 0xFF
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn centred(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self::new(cx - w / 2.0, cy - h / 2.0, w, h)
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn offset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

fn mul(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

/// Source-over onto a premultiplied pixel. `coverage` is 0-255.
fn blend(dst: &mut u32, color: Color, coverage: u32) {
    let alpha = mul(color >> 24, coverage);
    if alpha == 0 {
        return;
    }
    if alpha == 255 {
        *dst = color;
        return;
    }
    let (d, keep) = (*dst, 255 - alpha);
    let channel = |shift: u32| mul(color >> shift & 0xFF, alpha) + mul(d >> shift & 0xFF, keep);
    *dst = (alpha + mul(d >> 24, keep)) << 24 | channel(16) << 16 | channel(8) << 8 | channel(0);
}

/// Turns a signed distance in pixels into antialiased coverage.
fn coverage(distance: f32) -> u32 {
    ((0.5 - distance).clamp(0.0, 1.0) * 255.0) as u32
}

/// A piece of an icon, in the icon's own grid.
pub enum Seg {
    Line(f32, f32, f32, f32),
    /// Start, radius, large-arc and sweep flags, end: an SVG arc with equal radii.
    Arc(f32, f32, f32, bool, bool, f32, f32),
    Circle(f32, f32, f32),
}

pub struct Icon {
    /// Side of the square the coordinates live in.
    pub grid: f32,
    pub stroke: f32,
    pub lines: &'static [Seg],
    pub fills: &'static [&'static [(f32, f32)]],
}

/// A segment with the arc's centre and angles worked out once instead of per pixel.
enum Prepared {
    Line(f32, f32, f32, f32),
    Arc { cx: f32, cy: f32, r: f32, start: f32, sweep: f32, ends: [(f32, f32); 2] },
    Circle(f32, f32, f32),
}

impl Prepared {
    fn new(seg: &Seg) -> Self {
        match *seg {
            Seg::Line(a, b, c, d) => Self::Line(a, b, c, d),
            Seg::Circle(x, y, r) => Self::Circle(x, y, r),
            Seg::Arc(x0, y0, r, large, clockwise, x1, y1) => {
                let (dx, dy) = ((x0 - x1) / 2.0, (y0 - y1) / 2.0);
                let half = dx * dx + dy * dy;
                let r = r.max(half.sqrt());
                let mut k = ((r * r - half) / half).max(0.0).sqrt();
                if large == clockwise {
                    k = -k;
                }
                let (cx, cy) = (k * dy + (x0 + x1) / 2.0, -k * dx + (y0 + y1) / 2.0);
                let start = (y0 - cy).atan2(x0 - cx);
                let mut sweep = (y1 - cy).atan2(x1 - cx) - start;
                let turn = std::f32::consts::TAU;
                if clockwise && sweep < 0.0 {
                    sweep += turn;
                } else if !clockwise && sweep > 0.0 {
                    sweep -= turn;
                }
                Self::Arc { cx, cy, r, start, sweep, ends: [(x0, y0), (x1, y1)] }
            }
        }
    }

    fn distance(&self, x: f32, y: f32) -> f32 {
        match *self {
            Self::Line(x0, y0, x1, y1) => {
                let (vx, vy, px, py) = (x1 - x0, y1 - y0, x - x0, y - y0);
                let t = ((px * vx + py * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
                (px - t * vx).hypot(py - t * vy)
            }
            Self::Circle(cx, cy, r) => ((x - cx).hypot(y - cy) - r).abs(),
            Self::Arc { cx, cy, r, start, sweep, ends } => {
                let angle = (y - cy).atan2(x - cx) - start;
                let along = if sweep > 0.0 { angle } else { -angle };
                if along.rem_euclid(std::f32::consts::TAU) <= sweep.abs() {
                    ((x - cx).hypot(y - cy) - r).abs()
                } else {
                    let [a, b] = ends.map(|(ex, ey)| (x - ex).hypot(y - ey));
                    a.min(b)
                }
            }
        }
    }
}

/// Signed distance to a closed polygon, negative inside.
fn polygon_distance(points: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let mut nearest = f32::MAX;
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for &(bx, by) in points {
        let (ax, ay) = previous;
        let (ex, ey, wx, wy) = (bx - ax, by - ay, x - ax, y - ay);
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        nearest = nearest.min((wx - ex * t).hypot(wy - ey * t));
        if (ay > y) != (by > y) && x < ex * (y - ay) / ey + ax {
            inside = !inside;
        }
        previous = (bx, by);
    }
    if inside { -nearest } else { nearest }
}

/// A premultiplied top-down bitmap with a device context, ready for GDI and layered windows.
pub struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u32,
    /// Size in pixels.
    pub width: i32,
    pub height: i32,
    pub scale: f32,
}

impl Canvas {
    pub fn new(width: i32, height: i32, scale: f32) -> Option<Self> {
        let (width, height) = (width.max(1), height.max(1));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        unsafe {
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let previous = SelectObject(dc, bitmap.into());
            Some(Self { dc, bitmap, previous, pixels: bits.cast(), width, height, scale })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // The section holds exactly width * height 32-bit pixels and lives as long as self.
        unsafe { std::slice::from_raw_parts_mut(self.pixels, (self.width * self.height) as usize) }
    }

    fn row(&mut self, y: i32) -> &mut [u32] {
        let width = self.width as usize;
        &mut self.pixels()[y as usize * width..][..width]
    }

    pub fn clear(&mut self, premultiplied: u32) {
        self.pixels().fill(premultiplied);
    }

    pub fn clear_rows(&mut self, top: i32, bottom: i32, premultiplied: u32) {
        for y in top.max(0)..bottom.min(self.height) {
            self.row(y).fill(premultiplied);
        }
    }

    /// Copies whole pixel rows from a canvas of the same width.
    pub fn copy_rows(&mut self, from: &mut Canvas, top: i32, bottom: i32) {
        let (top, bottom) = (top.max(0), bottom.min(self.height).min(from.height));
        if top >= bottom || self.width != from.width {
            return;
        }
        let range = (top * self.width) as usize..(bottom * self.width) as usize;
        self.pixels()[range.clone()].copy_from_slice(&from.pixels()[range]);
    }

    fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    pub fn fill(&mut self, r: Rect, radius: f32, color: Color) {
        self.fill_corners(r, [radius; 4], color);
    }

    /// Radii run clockwise from the top left.
    pub fn fill_corners(&mut self, r: Rect, radii: [f32; 4], color: Color) {
        self.rounded(r, radii, 0.0, color, coverage);
    }

    /// An outline that stays inside the rectangle.
    pub fn outline(&mut self, r: Rect, radius: f32, thickness: f32, color: Color) {
        let half = (thickness * self.scale).max(1.0) / 2.0;
        self.rounded(r, [radius; 4], half * 2.0, color, move |d| coverage((d + half).abs() - half));
    }

    fn rounded(&mut self, r: Rect, radii: [f32; 4], border: f32, color: Color, cover: impl Fn(f32) -> u32) {
        let (x0, y0) = (self.snap(r.x), self.snap(r.y));
        let (x1, y1) = (self.snap(r.right()), self.snap(r.bottom()));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (hw, hh) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
        let (cx, cy) = (x0 + hw, y0 + hh);
        let radii = radii.map(|v| (v * self.scale).min(hw).min(hh));
        let distance = |x: f32, y: f32| {
            let radius = match (x > cx, y > cy) {
                (false, false) => radii[0],
                (true, false) => radii[1],
                (true, true) => radii[2],
                (false, true) => radii[3],
            };
            let (qx, qy) = ((x - cx).abs() - hw + radius, (y - cy).abs() - hh + radius);
            qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - radius
        };

        let (left, right) = ((x0 as i32).max(0), (x1 as i32).min(self.width));
        // Between the corners a row has one coverage, so it is worked out once.
        let edge = radii.iter().fold(border, |a, &b| a.max(b)).ceil() + 1.0;
        let middle_start = ((x0 + edge) as i32).clamp(left, right.max(left));
        let middle_end = ((x1 - edge) as i32).clamp(middle_start, right.max(middle_start));

        for y in (y0 as i32).max(0)..(y1 as i32).min(self.height) {
            let fy = y as f32 + 0.5;
            let row = self.row(y);
            for x in (left..middle_start).chain(middle_end..right) {
                blend(&mut row[x as usize], color, cover(distance(x as f32 + 0.5, fy)));
            }
            if middle_end > middle_start {
                let c = cover(distance((middle_start + middle_end) as f32 / 2.0, fy));
                if c > 0 {
                    for px in &mut row[middle_start as usize..middle_end as usize] {
                        blend(px, color, c);
                    }
                }
            }
        }
    }

    /// Black fading vertically through `stops` of (position 0-1, opacity 0-1). Replaces
    /// what is there, so it is meant to be the first thing drawn.
    pub fn scrim(&mut self, top: f32, height: f32, stops: &[(f32, f32)]) {
        let (y0, y1) = (self.snap(top), self.snap(top + height));
        for y in (y0 as i32).max(0)..(y1 as i32).min(self.height) {
            let at = (y as f32 + 0.5 - y0) / (y1 - y0);
            let next = stops.iter().position(|s| s.0 >= at).unwrap_or(stops.len() - 1).max(1);
            let ((p0, a0), (p1, a1)) = (stops[next - 1], stops[next]);
            let alpha = a0 + (a1 - a0) * ((at - p0) / (p1 - p0)).clamp(0.0, 1.0);
            self.row(y).fill(((alpha * 255.0).round() as u32) << 24);
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color) {
        self.disc(cx, cy, radius, 0.0, color);
    }

    /// A disc with a soft black halo `shadow` units wide.
    pub fn disc(&mut self, cx: f32, cy: f32, radius: f32, shadow: f32, color: Color) {
        let s = self.scale;
        let (cx, cy, radius, shadow) = (cx * s, cy * s, radius * s, shadow * s);
        self.area(cx - radius - shadow, cy - radius - shadow, cx + radius + shadow, cy + radius + shadow, |px, x, y| {
            let d = (x - cx).hypot(y - cy) - radius;
            if shadow > 0.0 && d < shadow {
                let t = 1.0 - d.max(0.0) / shadow;
                blend(px, 0xFF000000, (t * t * 0.45 * 255.0) as u32);
            }
            blend(px, color, coverage(d));
        });
    }

    pub fn ring(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, color: Color) {
        let s = self.scale;
        let (cx, cy, radius, half) = (cx * s, cy * s, radius * s, thickness * s / 2.0);
        let reach = radius + half + 1.0;
        self.area(cx - reach, cy - reach, cx + reach, cy + reach, |px, x, y| {
            blend(px, color, coverage(((x - cx).hypot(y - cy) - radius).abs() - half));
        });
    }

    /// Runs `paint` over every pixel centre of a pixel-space rectangle.
    fn area(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, mut paint: impl FnMut(&mut u32, f32, f32)) {
        let (left, right) = ((x0.floor() as i32).max(0), (x1.ceil() as i32).min(self.width));
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(self.height) {
            let row = self.row(y);
            for x in left..right {
                paint(&mut row[x as usize], x as f32 + 0.5, y as f32 + 0.5);
            }
        }
    }

    /// Draws an icon so its grid spans `size` units, centred on a point.
    pub fn icon(&mut self, icon: &Icon, cx: f32, cy: f32, size: f32, color: Color) {
        let unit = size * self.scale / icon.grid;
        // Whole-pixel origin, so the same icon looks the same wherever it lands.
        let left = ((cx - size / 2.0) * self.scale).round();
        let top = ((cy - size / 2.0) * self.scale).round();
        let span = size * self.scale;
        let half = icon.stroke / 2.0;
        let lines: Vec<Prepared> = icon.lines.iter().map(Prepared::new).collect();

        self.area(left, top, left + span, top + span, |px, x, y| {
            let (gx, gy) = ((x - left) / unit, (y - top) / unit);
            let stroke = lines.iter().map(|l| l.distance(gx, gy)).fold(f32::MAX, f32::min) - half;
            let fill = icon.fills.iter().map(|p| polygon_distance(p, gx, gy)).fold(f32::MAX, f32::min);
            blend(px, color, coverage(stroke.min(fill) * unit));
        });
    }

    /// Draws text with its top-left corner at a point. A halo keeps it legible over video,
    /// where no fixed colour is safe.
    pub fn text(&mut self, text: &Text, x: f32, y: f32, color: Color, halo: bool) {
        let mask = text.mask(self.snap(x), self.snap(y));
        if halo {
            self.mask(&mask.halo((2.0 * self.scale).round() as i32), 0xE6000000);
        }
        self.mask(&mask, color);
    }

    fn mask(&mut self, mask: &Mask, color: Color) {
        for y in 0..mask.height {
            let ty = mask.top + y;
            if ty < 0 || ty >= self.height {
                continue;
            }
            let width = self.width;
            let row = self.row(ty);
            for x in 0..mask.width {
                let (tx, c) = (mask.left + x, mask.data[(y * mask.width + x) as usize]);
                if c > 0 && tx >= 0 && tx < width {
                    blend(&mut row[tx as usize], color, c as u32);
                }
            }
        }
    }

    /// Draws `from` shrunk about its centre, for the flash that pops in the middle.
    pub fn scaled(&mut self, from: &mut Canvas, factor: f32) {
        let (w, h) = (self.width as f32, self.height as f32);
        let (sw, sh) = (from.width, from.height);
        let source = from.pixels();
        self.area(0.0, 0.0, w, h, |px, x, y| {
            let sx = (x - w / 2.0) / factor + sw as f32 / 2.0 - 0.5;
            let sy = (y - h / 2.0) / factor + sh as f32 / 2.0 - 0.5;
            let (ix, iy) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - ix, sy - iy);
            let at = |dx: i32, dy: i32| {
                let (x, y) = (ix as i32 + dx, iy as i32 + dy);
                if x < 0 || y < 0 || x >= sw || y >= sh { 0 } else { source[(y * sw + x) as usize] }
            };
            let samples = [
                (at(0, 0), (1.0 - fx) * (1.0 - fy)),
                (at(1, 0), fx * (1.0 - fy)),
                (at(0, 1), (1.0 - fx) * fy),
                (at(1, 1), fx * fy),
            ];
            *px = [0u32, 8, 16, 24].into_iter().fold(0, |out, shift| {
                let sum: f32 = samples.iter().map(|(p, k)| (p >> shift & 0xFF) as f32 * k).sum();
                out | ((sum + 0.5) as u32) << shift
            });
        });
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_cover_exactly_their_rectangle() {
        let mut c = Canvas::new(20, 10, 1.0).unwrap();
        c.clear(0);
        c.fill(Rect::new(2.0, 3.0, 10.0, 4.0), 0.0, WHITE);
        assert_eq!(c.pixels().iter().filter(|p| **p == WHITE).count(), 40);
        assert_eq!(c.pixels()[3 * 20 + 2], WHITE);
        assert_eq!(c.pixels()[3 * 20 + 1], 0);
    }

    #[test]
    fn outlines_leave_the_inside_alone() {
        let mut c = Canvas::new(20, 20, 1.0).unwrap();
        c.clear(0);
        c.outline(Rect::new(0.0, 0.0, 20.0, 20.0), 0.0, 1.0, WHITE);
        assert_eq!(c.pixels()[10 * 20 + 10], 0);
        assert_eq!(c.pixels()[10 * 20], WHITE);
        assert_eq!(c.pixels()[10], WHITE);
    }

    #[test]
    fn arcs_pass_through_their_ends_and_bulge_the_right_way() {
        // The skip ring: from upper left round the bottom to upper right.
        let ring = Prepared::new(&Seg::Arc(7.26, 3.8, 9.47, true, false, 16.74, 3.8));
        assert!(ring.distance(7.26, 3.8) < 0.01);
        assert!(ring.distance(16.74, 3.8) < 0.01);
        assert!(ring.distance(12.0, 12.0 + 9.47) < 0.05, "runs along the bottom");
        assert!(ring.distance(12.0, 12.0 - 9.47) > 4.0, "is open at the top");
    }

    #[test]
    fn blending_is_exact_at_the_ends() {
        let mut px = 0xFF102030;
        blend(&mut px, 0xFFABCDEF, 0);
        assert_eq!(px, 0xFF102030);
        blend(&mut px, 0xFFABCDEF, 255);
        assert_eq!(px, 0xFFABCDEF);
    }
}
