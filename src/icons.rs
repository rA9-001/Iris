//! Every icon, on the same 24x24 grid so any two line up in the same button.

use crate::gfx::{Icon, Seg, Seg::*};

const fn stroked(lines: &'static [Seg]) -> Icon {
    Icon { grid: 24.0, stroke: 1.7, lines, fills: &[] }
}

const fn filled(fills: &'static [&'static [(f32, f32)]]) -> Icon {
    Icon { grid: 24.0, stroke: 0.0, lines: &[], fills }
}

pub static PLAY: Icon = filled(&[&[(7.14, 3.02), (20.74, 12.0), (7.14, 20.98)]]);
pub static PAUSE: Icon = filled(&[
    &[(5.93, 3.26), (10.3, 3.26), (10.3, 20.74), (5.93, 20.74)],
    &[(13.7, 3.26), (18.07, 3.26), (18.07, 20.74), (13.7, 20.74)],
]);
pub static SPEAKER: Icon = filled(&[&[
    (1.07, 8.36),
    (6.17, 8.36),
    (12.0, 2.77),
    (12.0, 21.23),
    (6.17, 15.64),
    (1.07, 15.64),
]]);

pub static WAVES_HIGH: Icon = stroked(&[
    Arc(15.76, 8.72, 4.49, false, true, 15.76, 15.28),
    Arc(19.16, 5.44, 9.35, false, true, 19.16, 18.56),
]);
pub static WAVES_LOW: Icon = stroked(&[Arc(15.76, 8.72, 4.49, false, true, 15.76, 15.28)]);
pub static MUTE: Icon = stroked(&[Line(16.13, 8.84, 22.44, 15.16), Line(22.44, 8.84, 16.13, 15.16)]);

pub static ENTER_FULL: Icon = stroked(&[
    Line(2.53, 8.84, 2.53, 2.53),
    Line(2.53, 2.53, 8.84, 2.53),
    Line(15.16, 2.53, 21.47, 2.53),
    Line(21.47, 2.53, 21.47, 8.84),
    Line(21.47, 15.16, 21.47, 21.47),
    Line(21.47, 21.47, 15.16, 21.47),
    Line(8.84, 21.47, 2.53, 21.47),
    Line(2.53, 21.47, 2.53, 15.16),
]);
pub static EXIT_FULL: Icon = stroked(&[
    Line(8.84, 2.53, 8.84, 8.84),
    Line(8.84, 8.84, 2.53, 8.84),
    Line(21.47, 8.84, 15.16, 8.84),
    Line(15.16, 8.84, 15.16, 2.53),
    Line(15.16, 21.47, 15.16, 15.16),
    Line(15.16, 15.16, 21.47, 15.16),
    Line(2.53, 15.16, 8.84, 15.16),
    Line(8.84, 15.16, 8.84, 21.47),
]);

pub static OPEN: Icon = stroked(&[
    Line(1.8, 19.41, 1.8, 5.32),
    Arc(1.8, 5.32, 1.46, false, true, 3.26, 3.87),
    Line(3.26, 3.87, 8.96, 3.87),
    Line(8.96, 3.87, 11.64, 7.02),
    Line(11.64, 7.02, 20.74, 7.02),
    Arc(20.74, 7.02, 1.46, false, true, 22.2, 8.48),
    Line(22.2, 8.48, 22.2, 19.41),
    Arc(22.2, 19.41, 1.46, false, true, 20.74, 20.86),
    Line(20.74, 20.86, 3.26, 20.86),
    Arc(3.26, 20.86, 1.46, false, true, 1.8, 19.41),
]);

/// Skip rings: open at the top with a filled head in the gap, so the seconds fit inside.
pub static SKIP_BACK: Icon = Icon {
    grid: 24.0,
    stroke: 1.7,
    lines: &[Arc(7.26, 3.8, 9.47, true, false, 16.74, 3.8)],
    fills: &[&[(2.4, 3.8), (7.26, 1.2), (7.26, 6.4)]],
};
pub static SKIP_FORWARD: Icon = Icon {
    grid: 24.0,
    stroke: 1.7,
    lines: &[Arc(16.74, 3.8, 9.47, true, true, 7.26, 3.8)],
    fills: &[&[(21.6, 3.8), (16.74, 1.2), (16.74, 6.4)]],
};

pub static CHEVRON_LEFT: Icon = stroked(&[Line(15.6, 3.6, 7.2, 12.0), Line(7.2, 12.0, 15.6, 20.4)]);
pub static CHEVRON_RIGHT: Icon = stroked(&[Line(8.4, 3.6, 16.8, 12.0), Line(16.8, 12.0, 8.4, 20.4)]);

pub static TRIM: Icon = stroked(&[
    Line(16.8, 3.4, 6.0, 16.2),
    Line(7.2, 3.4, 18.0, 16.2),
    Circle(6.0, 18.5, 2.6),
    Circle(18.0, 18.5, 2.6),
]);

/// Sliders. The rails stop at each handle so no line reads as passing through it.
pub static SETTINGS: Icon = stroked(&[
    Line(3.4, 7.6, 6.4, 7.6),
    Line(11.6, 7.6, 20.6, 7.6),
    Circle(9.0, 7.6, 2.6),
    Line(3.4, 16.4, 12.4, 16.4),
    Line(17.6, 16.4, 20.6, 16.4),
    Circle(15.0, 16.4, 2.6),
]);

/// The mark on the start screen, on its own 64 grid.
pub static LOGO: Icon = Icon {
    grid: 64.0,
    stroke: 3.0,
    lines: &[
        Line(14.0, 4.0, 50.0, 4.0),
        Arc(50.0, 4.0, 10.0, false, true, 60.0, 14.0),
        Line(60.0, 14.0, 60.0, 50.0),
        Arc(60.0, 50.0, 10.0, false, true, 50.0, 60.0),
        Line(50.0, 60.0, 14.0, 60.0),
        Arc(14.0, 60.0, 10.0, false, true, 4.0, 50.0),
        Line(4.0, 50.0, 4.0, 14.0),
        Arc(4.0, 14.0, 10.0, false, true, 14.0, 4.0),
    ],
    fills: &[&[(26.0, 20.0), (44.0, 32.0), (26.0, 44.0)]],
};
