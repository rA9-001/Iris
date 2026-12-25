//! Pieces of the interface that float over the video.
//!
//! Each is a layered child window: Windows blends it over whatever the video window shows,
//! and fading one is a single number, not a redraw. They are created disabled, so the mouse
//! goes straight through to the main window and all input is handled in one place.
//!
//! Hidden layers cost nothing. With the controls faded out only the video is left, which is
//! what lets Windows hand its frames to the display without composing them.

use crate::gfx::{Canvas, Rect};
use windows::{
    core::w,
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION},
        UI::WindowsAndMessaging::*,
    },
};

pub struct Layer {
    parent: HWND,
    /// The layer right above this one, or `HWND_TOP`.
    above: HWND,
    /// Null until the layer is first needed. Most launches never show most of them.
    hwnd: HWND,
    pub canvas: Option<Canvas>,
    /// 0-1, on top of the canvas's own transparency.
    opacity: f32,
    shown: bool,
    /// Something has been drawn since the canvas was made.
    drawn: bool,
}

impl Layer {
    pub fn new(parent: HWND, above: HWND) -> Self {
        let hwnd = HWND::default();
        Self { parent, above, hwnd, canvas: None, opacity: 0.0, shown: false, drawn: false }
    }

    /// The layer's window, made on first use.
    pub fn window(&mut self) -> HWND {
        if !self.hwnd.is_invalid() {
            return self.hwnd;
        }
        unsafe {
            self.hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY | WS_EX_TRANSPARENT,
                w!("Static"),
                None,
                WS_CHILD | WS_DISABLED,
                0,
                0,
                1,
                1,
                Some(self.parent),
                None,
                None,
                None,
            )
            .unwrap_or_default();
            // New children go to the bottom, which is behind the video.
            let _ = SetWindowPos(self.hwnd, Some(self.above), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        self.hwnd
    }

    /// Places the layer, in device-independent units, making a new canvas only when the
    /// size changes. Returns whether everything has to be drawn again.
    pub fn place(&mut self, r: Rect, scale: f32) -> bool {
        let px = |v: f32| (v * scale).round() as i32;
        let (width, height) = (px(r.w).max(1), px(r.h).max(1));
        unsafe {
            let _ = SetWindowPos(
                self.window(),
                None,
                px(r.x),
                px(r.y),
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW,
            );
        }
        if self.canvas.as_ref().is_some_and(|c| (c.width, c.height, c.scale) == (width, height, scale)) {
            return !self.drawn;
        }
        self.canvas = Canvas::new(width, height, scale);
        self.drawn = false;
        true
    }

    /// Hands the canvas to Windows. `rows` limits it to the pixel rows that changed.
    pub fn present(&mut self, rows: Option<(i32, i32)>) {
        let Some(canvas) = &self.canvas else { return };
        let dirty = rows.filter(|_| self.drawn).map(|(top, bottom)| RECT {
            left: 0,
            top: top.max(0),
            right: canvas.width,
            bottom: bottom.min(canvas.height),
        });
        self.update(dirty.as_ref(), true);
        self.drawn = true;
    }

    fn update(&self, dirty: Option<&RECT>, pixels: bool) {
        let Some(canvas) = &self.canvas else { return };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (self.opacity * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let (size, origin) = (SIZE { cx: canvas.width, cy: canvas.height }, POINT::default());
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &size,
            hdcSrc: if pixels { canvas.dc } else { Default::default() },
            pptSrc: &origin,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty.map_or(std::ptr::null(), |d| d),
            ..Default::default()
        };
        let _ = unsafe { UpdateLayeredWindowIndirect(self.hwnd, &info) };
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity != self.opacity {
            self.opacity = opacity;
            self.update(None, true);
        }
        let visible = opacity > 0.0;
        if visible != self.shown {
            self.shown = visible;
            let _ = unsafe { ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE }) };
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Hides the layer and gives its memory back.
    pub fn discard(&mut self) {
        self.set_opacity(0.0);
        self.canvas = None;
        self.drawn = false;
    }
}
