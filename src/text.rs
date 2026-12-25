//! Text through DirectWrite: layout, font fallback and glyph shapes come from Windows, the
//! resulting coverage is blended by [`crate::gfx::Canvas`].

use std::{cell::RefCell, collections::HashMap, ffi::c_void, path::Path};
use windows::{
    core::{implement, Ref, Result, BOOL, HSTRING, IUnknown},
    Win32::{Foundation::RECT, Graphics::DirectWrite::*},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Display,
    Text,
    Mono,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub family: Family,
    pub size: f32,
    pub weight: i32,
}

impl Style {
    pub const fn new(family: Family, size: f32, weight: i32) -> Self {
        Self { family, size, weight }
    }
}

pub const NORMAL: i32 = 400;
pub const MEDIUM: i32 = 500;
pub const SEMIBOLD: i32 = 600;

/// How a piece of text is fitted into the width it is given.
#[derive(Clone, Copy, PartialEq)]
pub enum Fit {
    /// One line, cut off with an ellipsis if it is too long.
    Line,
    /// Wrapped, with this distance between lines.
    Wrap(f32),
    /// Wrapped and centred.
    WrapCentred(f32),
}

struct Fonts {
    factory: IDWriteFactory2,
    formats: RefCell<HashMap<(Family, u32, i32), IDWriteTextFormat>>,
    /// Windows 11's variable Segoe; Windows 10 only has the classic one.
    variable: bool,
}

thread_local! {
    static FONTS: Fonts = Fonts::new().expect("DirectWrite is part of Windows");
}

impl Fonts {
    fn new() -> Result<Self> {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        Ok(Self {
            factory: unsafe { DWriteCreateFactory::<IDWriteFactory2>(DWRITE_FACTORY_TYPE_SHARED)? },
            formats: RefCell::default(),
            variable: Path::new(&windows).join(r"Fonts\SegUIVar.ttf").exists(),
        })
    }

    fn format(&self, style: Style, scale: f32) -> Result<IDWriteTextFormat> {
        let size = style.size * scale;
        let key = (style.family, size.to_bits(), style.weight);
        if let Some(format) = self.formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        let family = match (style.family, self.variable) {
            (Family::Mono, _) => "Consolas",
            (Family::Display, true) => "Segoe UI Variable Display",
            (Family::Text, true) => "Segoe UI Variable Text",
            _ => "Segoe UI",
        };
        let format = unsafe {
            self.factory.CreateTextFormat(
                &HSTRING::from(family),
                None,
                DWRITE_FONT_WEIGHT(style.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &HSTRING::from("en-GB"),
            )?
        };
        self.formats.borrow_mut().insert(key, format.clone());
        Ok(format)
    }
}

/// A laid-out piece of text. `width` and `height` are in device-independent units.
pub struct Text {
    layout: Option<IDWriteTextLayout>,
    pub width: f32,
    pub height: f32,
}

impl Text {
    pub fn new(text: &str, style: Style, scale: f32, max_width: f32, fit: Fit) -> Self {
        FONTS
            .with(|fonts| Self::build(fonts, text, style, scale, max_width, fit))
            .unwrap_or(Self { layout: None, width: 0.0, height: 0.0 })
    }

    /// One line as wide as it needs to be.
    pub fn line(text: &str, style: Style, scale: f32) -> Self {
        Self::new(text, style, scale, 100_000.0, Fit::Line)
    }

    fn build(fonts: &Fonts, text: &str, style: Style, scale: f32, max_width: f32, fit: Fit) -> Result<Self> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let format = fonts.format(style, scale)?;
            let layout = fonts.factory.CreateTextLayout(&utf16, &format, max_width * scale, 100_000.0)?;
            match fit {
                Fit::Line => {
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    let sign = fonts.factory.CreateEllipsisTrimmingSign(&format)?;
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    };
                    layout.SetTrimming(&trimming, &sign)?;
                }
                Fit::Wrap(line) | Fit::WrapCentred(line) => {
                    let line = line * scale;
                    layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line * 0.8)?;
                    if matches!(fit, Fit::WrapCentred(_)) {
                        layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                    }
                }
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let width = if matches!(fit, Fit::WrapCentred(_)) {
                max_width
            } else {
                m.widthIncludingTrailingWhitespace.min(m.layoutWidth) / scale
            };
            Ok(Self { layout: Some(layout), width, height: m.height / scale })
        }
    }

    /// The coverage of the text with its top-left corner at a pixel position.
    pub fn mask(&self, x: f32, y: f32) -> Mask {
        let Some(layout) = &self.layout else { return Mask::default() };
        let glyphs: RefCell<Vec<Mask>> = RefCell::default();
        FONTS.with(|fonts| {
            let sink: IDWriteTextRenderer = GlyphSink { factory: fonts.factory.clone() }.into();
            // The sink only uses the context pointer during this call.
            let _ = unsafe { layout.Draw(Some((&raw const glyphs).cast()), &sink, x, y) };
        });
        Mask::merge(&glyphs.into_inner())
    }
}

/// 8-bit coverage placed at a pixel position.
#[derive(Default)]
pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub data: Vec<u8>,
}

impl Mask {
    fn merge(parts: &[Mask]) -> Self {
        let Some(first) = parts.first() else { return Self::default() };
        let edges = parts.iter().fold(
            (first.left, first.top, first.left + first.width, first.top + first.height),
            |(l, t, r, b), m| {
                (l.min(m.left), t.min(m.top), r.max(m.left + m.width), b.max(m.top + m.height))
            },
        );
        let (width, height) = (edges.2 - edges.0, edges.3 - edges.1);
        let mut data = vec![0u8; (width * height) as usize];
        for m in parts {
            for y in 0..m.height {
                let to = ((m.top - edges.1 + y) * width + m.left - edges.0) as usize;
                let from = &m.data[(y * m.width) as usize..][..m.width as usize];
                for (d, s) in data[to..].iter_mut().zip(from) {
                    *d = d.saturating_add(*s);
                }
            }
        }
        Self { left: edges.0, top: edges.1, width, height, data }
    }

    /// The mask blurred outwards by about `2 * radius` pixels and strengthened, so it reads
    /// as a tight dark edge rather than a haze.
    pub fn halo(&self, radius: i32) -> Self {
        let pad = radius * 2;
        let (width, height) = (self.width + pad * 2, self.height + pad * 2);
        if self.data.is_empty() {
            return Self::default();
        }
        let mut data = vec![0u8; (width * height) as usize];
        for y in 0..self.height {
            let to = ((y + pad) * width + pad) as usize;
            data[to..to + self.width as usize]
                .copy_from_slice(&self.data[(y * self.width) as usize..][..self.width as usize]);
        }
        for _ in 0..2 {
            data = blur_rows(&data, width as usize, height as usize, radius);
        }
        for c in &mut data {
            *c = (*c as u32 * 7 / 4).min(255) as u8;
        }
        Self { left: self.left - pad, top: self.top - pad, width, height, data }
    }
}

/// One box blur in each direction.
fn blur_rows(data: &[u8], width: usize, height: usize, radius: i32) -> Vec<u8> {
    let span = (radius * 2 + 1) as u32;
    let pass = |src: &[u8], count: usize, len: usize, step: usize, line: usize| {
        let mut out = vec![0u8; src.len()];
        for n in 0..count {
            let at = |i: i32| if i < 0 || i as usize >= len { 0 } else { src[n * line + i as usize * step] as u32 };
            let mut sum: u32 = (0..radius).map(at).sum();
            for i in 0..len as i32 {
                sum += at(i + radius);
                out[n * line + i as usize * step] = (sum / span) as u8;
                sum -= at(i - radius);
            }
        }
        out
    };
    let across = pass(data, height, width, 1, width);
    pass(&across, width, height, width, 1)
}

#[implement(IDWriteTextRenderer)]
struct GlyphSink {
    factory: IDWriteFactory2,
}

impl IDWritePixelSnapping_Impl for GlyphSink_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
        Ok(false.into())
    }
    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *transform = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for GlyphSink_Impl {
    fn DrawGlyphRun(
        &self,
        context: *const c_void,
        x: f32,
        y: f32,
        _: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        unsafe {
            let analysis = self.factory.CreateGlyphRunAnalysis(
                run,
                None,
                DWRITE_RENDERING_MODE_CLEARTYPE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_DEFAULT,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                x,
                y,
            )?;
            // With greyscale antialiasing this is the one-byte-per-pixel texture.
            let bounds: RECT = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)?;
            let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
            if width > 0 && height > 0 {
                let mut data = vec![0u8; (width * height) as usize];
                analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &bounds, &mut data)?;
                (*context.cast::<RefCell<Vec<Mask>>>()).borrow_mut().push(Mask {
                    left: bounds.left,
                    top: bounds.top,
                    width,
                    height,
                    data,
                });
            }
        }
        Ok(())
    }

    fn DrawUnderline(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }

    fn DrawStrikethrough(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }

    /// Only ever called for the ellipsis, which draws itself back through this sink.
    fn DrawInlineObject(
        &self,
        context: *const c_void,
        x: f32,
        y: f32,
        object: Ref<IDWriteInlineObject>,
        sideways: BOOL,
        rtl: BOOL,
        effect: Ref<IUnknown>,
    ) -> Result<()> {
        let sink: IDWriteTextRenderer = GlyphSink { factory: self.factory.clone() }.into();
        unsafe { object.ok()?.Draw(Some(context), &sink, x, y, sideways.as_bool(), rtl.as_bool(), effect.as_ref()) }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: Style = Style::new(Family::Text, 14.0, NORMAL);

    #[test]
    fn text_has_size_and_ink() {
        let text = Text::line("Iris 0:42", STYLE, 1.0);
        assert!(text.width > 30.0 && text.width < 120.0, "{}", text.width);
        let mask = text.mask(10.0, 5.0);
        assert!(mask.data.iter().any(|c| *c > 200));
        assert!(mask.left >= 9 && mask.top >= 5);
    }

    #[test]
    fn long_lines_are_cut_to_the_width() {
        let text = Text::new(&"wide ".repeat(50), STYLE, 1.0, 100.0, Fit::Line);
        assert!(text.width <= 100.0);
        let mask = text.mask(0.0, 0.0);
        assert!(mask.width <= 101 && mask.width > 60, "{}", mask.width);
    }

    #[test]
    fn names_in_other_scripts_fall_back_to_a_font_that_has_them() {
        for name in ["動画", "видео", "🎬"] {
            assert!(Text::line(name, STYLE, 1.0).mask(0.0, 0.0).data.iter().any(|c| *c > 100), "{name}");
        }
    }
}
