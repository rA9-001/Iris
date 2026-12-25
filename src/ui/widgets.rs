//! The buttons and lettering shared by the player and the dialogs.

use crate::{
    gfx::*,
    icons,
    text::{Family::*, Style, Text, MEDIUM, NORMAL, SEMIBOLD},
};

pub const TIME_TEXT: Style = Style::new(Text, 12.5, MEDIUM);
pub const TRIM_TITLE: Style = Style::new(Text, 12.5, SEMIBOLD);
pub const HINT: Style = Style::new(Text, 12.0, NORMAL);
pub const BUTTON: Style = Style::new(Text, 13.5, SEMIBOLD);
pub const GHOST: Style = Style::new(Text, 13.5, NORMAL);
pub const LINK: Style = Style::new(Text, 12.5, NORMAL);
pub const SKIP: Style = Style::new(Text, 10.5, SEMIBOLD);
pub const SPEED: Style = Style::new(Text, 12.0, SEMIBOLD);
pub const HEADING: Style = Style::new(Display, 18.0, SEMIBOLD);
pub const TITLE: Style = Style::new(Display, 14.0, NORMAL);

/// What the mouse is doing to a control.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Touch {
    pub hot: bool,
    pub down: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pill {
    /// The accent-filled one: the thing to do.
    Primary,
    /// Outlined, for the choice that commits to nothing.
    Ghost,
    /// Outlined on a dark ground, for use over video.
    OverVideo,
    /// Text only.
    Link,
}

impl Pill {
    fn padding(self) -> (f32, f32) {
        match self {
            Self::Primary | Self::OverVideo => (20.0, 10.0),
            Self::Ghost => (18.0, 9.0),
            Self::Link => (2.0, 6.0),
        }
    }

    fn style(self) -> Style {
        match self {
            Self::Primary | Self::OverVideo => BUTTON,
            Self::Ghost => GHOST,
            Self::Link => LINK,
        }
    }

    pub fn size(self, label: &str, scale: f32) -> (f32, f32) {
        let text = Text::line(label, self.style(), scale);
        let (x, y) = self.padding();
        ((text.width + x * 2.0).ceil(), (text.height + y * 2.0).ceil())
    }

    pub fn draw(self, c: &mut Canvas, r: Rect, label: &str, touch: Touch) {
        let ground = if touch.down { PRESSED } else if touch.hot { HOVER } else { 0 };
        let color = match self {
            Self::Primary => {
                let opacity = if touch.down { 0.72 } else if touch.hot { 0.88 } else { 1.0 };
                c.fill(r, 9.0, fade(ACCENT, opacity));
                fade(TEXT_PRIMARY, opacity)
            }
            Self::Ghost => {
                c.fill(r, 9.0, ground);
                c.outline(r, 9.0, 1.0, TRACK);
                TEXT_SECONDARY
            }
            Self::OverVideo => {
                c.fill(r, 9.0, if touch.down { 0x14FFFFFF } else if touch.hot { 0x26FFFFFF } else { 0x4D000000 });
                c.outline(r, 9.0, 1.0, if touch.hot { 0x8CFFFFFF } else { 0x59FFFFFF });
                TEXT_PRIMARY
            }
            Self::Link if touch.hot => TEXT_PRIMARY,
            Self::Link => TEXT_SECONDARY,
        };
        let text = Text::line(label, self.style(), c.scale);
        let (x, y) = (r.cx() - text.width / 2.0, r.cy() - text.height / 2.0);
        c.text(&text, x, y, color, false);
        if self == Self::Link && touch.hot {
            c.fill(Rect::new(x, y + text.height - 2.0, text.width, 1.0), 0.0, color);
        }
    }
}

/// The hover ground of an icon button. Returns the size its 24 unit icon is drawn at.
pub fn icon_button(c: &mut Canvas, r: Rect, touch: Touch) -> f32 {
    if touch.down {
        c.fill(r, 10.0, PRESSED);
        24.0 * 0.86
    } else {
        if touch.hot {
            c.fill(r, 10.0, HOVER);
        }
        24.0
    }
}

/// The seconds inside a skip ring, or anything else centred on a point.
pub fn centred_text(c: &mut Canvas, label: &str, style: Style, cx: f32, cy: f32, color: Color) {
    let text = Text::line(label, style, c.scale);
    c.text(&text, cx - text.width / 2.0, cy - text.height / 2.0, color, false);
}

/// The logo at a given size, centred on a point.
pub fn logo(c: &mut Canvas, cx: f32, cy: f32, size: f32) {
    c.icon(&icons::LOGO, cx, cy, size, ACCENT);
}
