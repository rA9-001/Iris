//! What the player looks like: where everything goes, and how it is drawn.
//!
//! Nothing is drawn when something changes. The change marks what it affects and posts one
//! message; however many changes follow, there is one redraw. The control bar is kept in two
//! parts, because while a video plays the only thing moving in it is the timeline: the rest
//! sits finished in a second bitmap and is copied back underneath.

use super::{
    input::Hit,
    layer::Layer,
    player::{Player, Screen, WM_FLUSH, WM_FRAME},
    trim::Phase,
    widgets::*,
};
use crate::{
    gfx::*,
    icons,
    loc::{self, clock, t, tf, Key},
    settings::MAX_VOLUME,
    text::{Family::*, Fit, Style, Text, NORMAL, SEMIBOLD},
};
use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, AtomicIsize, Ordering::*},
    thread::Thread,
    time::Instant,
};
use windows::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmFlush, Gdi::*},
    UI::WindowsAndMessaging::*,
};

// What a change affects.
/// The seek bar and the clock.
pub const TIME: u8 = 1;
/// The whole control bar.
pub const BAR: u8 = 2;
/// The title strip shown in fullscreen.
pub const TOP: u8 = 4;
/// The start and error screens.
pub const STAGE: u8 = 8;
/// The overlay while a clip is written.
pub const EXPORT: u8 = 16;
/// Where things are, and with it everything above.
pub const LAYOUT: u8 = 32;

const FADE_IN: f32 = 120.0;
pub const FADE_OUT: f32 = 180.0;
/// For when the pointer leaves the window: short enough to read as instant, long enough not
/// to look like a hard pop.
pub const FADE_AWAY: f32 = 60.0;
const HIDE_AFTER: u32 = 1400;

const BAR_HEIGHT: f32 = 130.0;
/// Trimming adds a row above the timeline, so the scrim has to reach further up.
const TRIM_BAR_HEIGHT: f32 = 196.0;
const TOP_HEIGHT: f32 = 76.0;
/// Below this the left and right clusters would meet in the middle.
const NAV_MINIMUM: f32 = 900.0;
const EXPORT_WIDTH: f32 = 380.0;

/// A number on its way from one value to another, slowing down as it arrives.
#[derive(Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    began: Instant,
    ms: f32,
}

impl Fade {
    fn at(value: f32) -> Self {
        Self { from: value, to: value, began: Instant::now(), ms: 1.0 }
    }

    fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.began).as_secs_f32() * 1000.0 / self.ms).min(1.0)
    }

    fn value(&self, now: Instant) -> f32 {
        self.from + (self.to - self.from) * ease_out(self.progress(now))
    }

    fn towards(&self, to: f32, ms: f32) -> Self {
        let now = Instant::now();
        Self { from: self.value(now), to, began: now, ms }
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

struct Label {
    text: Text,
    x: f32,
    y: f32,
    color: Color,
}

/// Where everything is, in window coordinates and device-independent units.
#[derive(Default)]
pub struct Layout {
    /// What can be clicked, except the parts of a trim range, which move.
    pub spots: Vec<(Hit, Rect)>,
    labels: Vec<Label>,
    pub bar: Rect,
    pub top: Rect,
    /// The band the timeline is in; the bar itself is thinner.
    pub seek: Rect,
    pub volume: Rect,
    /// Left edge and middle of the clock, and how many characters it was laid out for.
    clock: (f32, f32, usize),
    trim_label: (f32, f32),
}

/// What flashes in the middle of the picture.
struct Flash {
    art: Canvas,
    began: Instant,
}

pub struct View {
    bar: RefCell<Layer>,
    /// The control bar without its timeline.
    base: RefCell<Option<Canvas>>,
    top: RefCell<Layer>,
    export: RefCell<Layer>,
    osd: RefCell<Layer>,
    drop: RefCell<Layer>,
    tip: RefCell<Layer>,
    stage: RefCell<Option<(Canvas, Rect)>>,
    pub layout: RefCell<Layout>,

    dirty: Cell<u8>,
    posted: Cell<bool>,
    /// Filled pixels and seconds last drawn, to skip redraws nobody could see.
    shown: Cell<(i32, i64)>,
    /// Of the export overlay, only the progress bar has changed.
    dirty_progress: Cell<bool>,

    chrome: Cell<Fade>,
    drop_fade: Cell<Fade>,
    tip_fade: Cell<Fade>,
    flash: RefCell<Option<Flash>>,

    pub hot: Cell<Option<Hit>>,
    pub pressed: Cell<Option<Hit>>,
}

impl View {
    pub fn new(window: HWND) -> Self {
        // Tooltips are over the controls, and everything else is under them.
        let mut bar = Layer::new(window, HWND_TOP);
        let under = bar.window();
        let layer = || RefCell::new(Layer::new(window, under));
        Self {
            tip: RefCell::new(Layer::new(window, HWND_TOP)),
            bar: RefCell::new(bar),
            top: layer(),
            export: layer(),
            osd: layer(),
            drop: layer(),
            base: RefCell::default(),
            stage: RefCell::default(),
            layout: RefCell::default(),
            dirty: Cell::new(LAYOUT),
            posted: Cell::new(false),
            shown: Cell::new((-1, -1)),
            dirty_progress: Cell::new(false),
            chrome: Cell::new(Fade::at(1.0)),
            drop_fade: Cell::new(Fade::at(0.0)),
            tip_fade: Cell::new(Fade::at(0.0)),
            flash: RefCell::default(),
            hot: Cell::new(None),
            pressed: Cell::new(None),
        }
    }

    pub fn is_chrome_up(&self) -> bool {
        self.chrome.get().to > 0.0
    }

    fn touch(&self, hit: Hit) -> Touch {
        let hot = self.hot.get() == Some(hit);
        Touch { hot, down: hot && self.pressed.get() == Some(hit) }
    }

    fn is_active(&self, hit: Hit) -> bool {
        self.hot.get() == Some(hit) || self.pressed.get() == Some(hit)
    }
}

// ----------------------------------------------------------------------
//  Animation
// ----------------------------------------------------------------------

static MOVING: AtomicBool = AtomicBool::new(false);
/// The last frame message has not been handled yet, so another would only pile up.
static FRAME_PENDING: AtomicBool = AtomicBool::new(false);

/// Sends a message with every screen refresh while something is moving. The thread sleeps
/// for good in between.
fn ticker(window: HWND) -> Thread {
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    WINDOW.store(window.0 as isize, Relaxed);
    std::thread::spawn(|| loop {
        while !MOVING.load(Acquire) {
            std::thread::park();
        }
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        if !FRAME_PENDING.swap(true, AcqRel) {
            let window = HWND(WINDOW.load(Relaxed) as _);
            let _ = unsafe { PostMessageW(Some(window), WM_FRAME, WPARAM(0), LPARAM(0)) };
        }
    })
    .thread()
    .clone()
}

impl Player {
    fn animate(&self) {
        thread_local! { static TICKER: RefCell<Option<Thread>> = const { RefCell::new(None) }; }
        MOVING.store(true, Release);
        TICKER.with_borrow_mut(|t| t.get_or_insert_with(|| ticker(self.hwnd)).unpark());
    }

    pub fn on_frame(&self) {
        FRAME_PENDING.store(false, Release);
        let now = Instant::now();
        let view = &self.view;

        let chrome = view.chrome.get();
        view.bar.borrow_mut().set_opacity(chrome.value(now));
        if self.is_fullscreen() {
            view.top.borrow_mut().set_opacity(chrome.value(now));
        }
        let tip = view.tip_fade.get();
        view.tip.borrow_mut().set_opacity(tip.value(now));
        let drop = view.drop_fade.get();
        if drop.to == 0.0 && drop.progress(now) == 1.0 {
            // As large as the window, and rarely needed twice.
            view.drop.borrow_mut().discard();
        } else {
            view.drop.borrow_mut().set_opacity(drop.value(now));
        }
        let flashing = self.draw_flash(now);

        if !flashing && [chrome, tip, drop].iter().all(|f| f.progress(now) == 1.0) {
            MOVING.store(false, Release);
        }
    }

    // ---------- Controls coming and going ----------

    pub fn show_chrome(&self) {
        let up = self.view.is_chrome_up();
        if !up {
            self.view.chrome.set(self.view.chrome.get().towards(1.0, FADE_IN));
            self.redraw(TIME);
            // Straight away, so the first visible frame is not a stale one.
            self.flush();
            self.animate();
            self.update_cursor();
            self.tick();
        }
        unsafe {
            if self.may_hide() {
                SetTimer(Some(self.hwnd), super::player::TIMER_HIDE, HIDE_AFTER, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), super::player::TIMER_HIDE);
            }
        }
    }

    /// Nothing to hide behind without a video, and never out from under the pointer, a
    /// drag, a dialog, or a range being picked, which is aiming work.
    fn may_hide(&self) -> bool {
        self.screen.get() == Screen::Media
            && self.trim.get().is_none()
            && self.export.borrow().is_none()
            && !self.dialog_open.get()
            && self.view.pressed.get().is_none()
            && !self.is_over_bars()
    }

    pub fn hide_chrome(&self, ms: f32) {
        let _ = unsafe { KillTimer(Some(self.hwnd), super::player::TIMER_HIDE) };
        if !self.may_hide() || !self.view.is_chrome_up() {
            return;
        }
        self.view.chrome.set(self.view.chrome.get().towards(0.0, ms));
        self.hide_tip();
        self.animate();
        self.update_cursor();
        self.tick();
    }

    pub fn show_drop_hint(&self, on: bool) {
        let fade = self.view.drop_fade.get();
        if (fade.to > 0.0) == on {
            return;
        }
        if on {
            let (w, h) = self.size.get();
            let mut layer = self.view.drop.borrow_mut();
            layer.place(Rect::new(0.0, 0.0, w, h), self.scale.get());
            if let Some(c) = &mut layer.canvas {
                let r = Rect::new(10.0, 10.0, w - 20.0, h - 20.0);
                // The start screen has text in the same place, so it steps back.
                c.clear(if self.view.stage.borrow().is_some() { BACKGROUND } else { 0 });
                c.fill(r, 12.0, 0x144C8DFF);
                c.outline(r, 12.0, 2.0, ACCENT);
                centred_text(c, t(Key::DropToPlay), Style::new(Display, 20.0, SEMIBOLD), r.cx(), r.cy(), TEXT_PRIMARY);
            }
            layer.present(None);
        }
        self.view.drop_fade.set(fade.towards(on as u8 as f32, 120.0));
        self.animate();
    }

    // ---------- The flash in the middle ----------

    pub fn flash_icon(&self, icon: &Icon) {
        self.flash(88.0, |c, x, y| c.icon(icon, x, y, 40.0 * 24.0 / 18.0, TEXT_PRIMARY));
    }

    pub fn flash_text(&self, text: &str) {
        let style = Style::new(Display, 20.0, SEMIBOLD);
        let width = Text::line(text, style, self.scale.get()).width + 40.0;
        self.flash(width.max(88.0), |c, x, y| centred_text(c, text, style, x, y, TEXT_PRIMARY));
    }

    fn flash(&self, width: f32, draw: impl FnOnce(&mut Canvas, f32, f32)) {
        const HEIGHT: f32 = 88.0;
        let (scale, (w, h)) = (self.scale.get(), self.size.get());
        let r = Rect::centred(w / 2.0, h / 2.0, width.ceil(), HEIGHT);
        self.view.osd.borrow_mut().place(r, scale);
        let size = |v: f32| (v * scale).round() as i32;
        let Some(mut art) = Canvas::new(size(r.w), size(r.h), scale) else { return };
        art.clear(0);
        art.fill(Rect::new(0.0, 0.0, r.w, r.h), 18.0, 0xB3000000);
        draw(&mut art, r.w / 2.0, r.h / 2.0);
        *self.view.flash.borrow_mut() = Some(Flash { art, began: Instant::now() });
        self.animate();
    }

    /// In within 70 ms, held until 450, gone by 750, growing the last fifth into place.
    fn draw_flash(&self, now: Instant) -> bool {
        let mut flash = self.view.flash.borrow_mut();
        let Some(f) = flash.as_mut() else { return false };
        let ms = now.saturating_duration_since(f.began).as_secs_f32() * 1000.0;
        let mut layer = self.view.osd.borrow_mut();
        if ms >= 750.0 {
            layer.discard();
            *flash = None;
            return false;
        }
        const GROWN: f32 = 260.0;
        if ms < GROWN + 40.0 {
            let factor = 0.82 + 0.18 * ease_out((ms / GROWN).min(1.0));
            if let Some(c) = &mut layer.canvas {
                c.scaled(&mut f.art, factor);
            }
            layer.present(None);
        }
        layer.set_opacity(if ms < 450.0 { (ms / 70.0).min(1.0) } else { (750.0 - ms) / 300.0 });
        true
    }

    // ---------- The bubble: the time under the pointer, or what a button does ----------

    /// Shows `text` centred above a point, but never past the edge of the window.
    pub fn show_bubble(&self, text: &str, x: f32, bottom: f32) {
        let scale = self.scale.get();
        let width = self.size.get().0;
        let text = Text::new(text, Style { size: 12.0, ..TIME_TEXT }, scale, width - 36.0, Fit::Line);
        let (w, h) = ((text.width + 16.0).ceil(), (text.height + 8.0).ceil());
        let x = (x - w / 2.0).clamp(10.0, (width - w - 10.0).max(10.0));
        let mut layer = self.view.tip.borrow_mut();
        layer.place(Rect::new(x, bottom - h, w, h), scale);
        if let Some(c) = &mut layer.canvas {
            c.clear(0);
            c.fill(Rect::new(0.0, 0.0, w, h), 6.0, 0xE6101014);
            c.text(&text, 8.0, 4.0, TEXT_PRIMARY, false);
        }
        layer.present(None);
        drop(layer);
        if self.view.tip_fade.get().to < 1.0 {
            self.view.tip_fade.set(self.view.tip_fade.get().towards(1.0, 120.0));
            self.animate();
        }
    }

    pub fn hide_tip(&self) {
        let _ = unsafe { KillTimer(Some(self.hwnd), super::player::TIMER_TIP) };
        if self.view.tip_fade.get().to > 0.0 {
            self.view.tip_fade.set(self.view.tip_fade.get().towards(0.0, 120.0));
            self.animate();
        }
    }
}

// ----------------------------------------------------------------------
//  Redrawing
// ----------------------------------------------------------------------

impl Player {
    /// Marks something to be drawn again. Cheap, and safe to call from anywhere.
    pub fn redraw(&self, what: u8) {
        self.view.dirty.set(self.view.dirty.get() | what);
        if !self.view.posted.replace(true) {
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_FLUSH, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn flush(&self) {
        self.view.posted.set(false);
        let mut dirty = self.view.dirty.take();
        if dirty & LAYOUT != 0 {
            *self.view.layout.borrow_mut() = self.lay_out();
            dirty |= BAR | TOP | STAGE;
        }
        if dirty & (BAR | TIME) != 0 {
            if self.view.is_chrome_up() {
                self.draw_bar(dirty & BAR != 0);
            } else {
                // Drawn when the controls come back.
                self.view.dirty.set(dirty & (BAR | TIME));
            }
        }
        if dirty & TOP != 0 {
            self.draw_top();
        }
        if dirty & STAGE != 0 {
            self.draw_stage();
        }
        if dirty & (EXPORT | LAYOUT) != 0 {
            self.draw_export(dirty & LAYOUT != 0);
        }
    }

    /// The row of buttons, and whether it fits. `left_out` is how much of it to do without:
    /// the volume slider, then the speed as well, then the ten second skips.
    fn lay_out_buttons(&self, l: &mut Layout, left_out: u32) -> bool {
        let (w, h) = self.size.get();
        let scale = self.scale.get();
        let cy = h - 33.0;
        let mut x = 16.0;
        let transport = [
            (Hit::Skip(-10), 38.0),
            (Hit::Skip(-5), 38.0),
            (Hit::Play, 46.0),
            (Hit::Skip(5), 38.0),
            (Hit::Skip(10), 38.0),
        ];
        for (hit, side) in transport {
            if left_out < 3 || !matches!(hit, Hit::Skip(10 | -10)) {
                l.spots.push((hit, Rect::new(x, cy - side / 2.0, side, side)));
                x += side;
            }
        }
        let mut label = |text: Text, x: f32, color: Color| {
            let (width, y) = (text.width, cy - text.height / 2.0);
            l.labels.push(Label { text, x, y, color });
            x + width
        };
        // The clock is given the room of its widest digits, so the labels after it do not
        // twitch as the seconds change.
        let now = clock(self.shown_position());
        let widest: String = now.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        l.clock = (x + 12.0, cy, now.len());
        x = l.clock.0 + Text::line(&widest, TIME_TEXT, scale).width.ceil();
        x = label(Text::line("/", TIME_TEXT, scale), x + 6.0, TEXT_TERTIARY);
        x = label(Text::line(&clock(self.length.get()), TIME_TEXT, scale), x + 6.0, TEXT_SECONDARY);

        if left_out < 2 {
            let rate = self.rate.get();
            let speed = Text::line(&loc::speed(rate), SPEED, scale);
            let pill = Rect::new(x + 14.0, cy - 11.0, (speed.width + 16.0).ceil().max(36.0), 22.0);
            l.spots.push((Hit::Speed, pill));
            // Normal speed stays quiet. Anything else is worth noticing: it is the
            // explanation for why the picture looks wrong.
            let color = if rate == 1.0 { TEXT_TERTIARY } else { ACCENT };
            let at = pill.cx() - speed.width / 2.0;
            label(speed, at, color);
            x = pill.right();
        }

        // ---------- And from the right ----------
        let left = x;
        let mut x = w - 16.0;
        for hit in [Hit::Fullscreen, Hit::Settings, Hit::Open, Hit::Trim] {
            x -= 38.0;
            l.spots.push((hit, Rect::new(x, cy - 19.0, 38.0, 38.0)));
        }
        if left_out < 1 {
            l.volume = Rect::new(x - 96.0, cy - 10.0, 86.0, 20.0);
            l.spots.push((Hit::Volume, l.volume));
            x = l.volume.x - 2.0;
        }
        x -= 38.0;
        l.spots.push((Hit::Mute, Rect::new(x, cy - 19.0, 38.0, 38.0)));
        left <= x
    }

    fn lay_out(&self) -> Layout {
        let (w, h) = self.size.get();
        let scale = self.scale.get();
        let media = self.screen.get() == Screen::Media;
        let trimming = self.trim.get().is_some();
        let mut l = Layout::default();

        let height = if trimming { TRIM_BAR_HEIGHT } else { BAR_HEIGHT };
        l.bar = Rect::new(0.0, h - height, w, height);
        if self.is_fullscreen() {
            l.top = Rect::new(0.0, 0.0, w, TOP_HEIGHT);
        }

        // A narrow window leaves things out one by one until the two sides no longer meet.
        // All of them can still be done from the keyboard.
        for left_out in 0..=3 {
            l.spots.clear();
            l.labels.clear();
            if self.lay_out_buttons(&mut l, left_out) {
                break;
            }
        }

        // ---------- The file name, with the rest of the folder either side of it ----------
        let cy = h - 33.0;
        if media && w >= NAV_MINIMUM {
            let title = Text::new(&self.title.borrow(), TITLE, scale, 320.0, Fit::Line);
            let r = Rect::centred(w / 2.0, cy, title.width + 8.0, 30.0);
            // One file in the folder would mean two permanently dead arrows, so show none.
            if self.folder_index.get().is_some() && self.folder.borrow().files.len() > 1 {
                l.spots.push((Hit::Step(-1), Rect::new(r.x - 30.0, r.y, 30.0, 30.0)));
                l.spots.push((Hit::Step(1), Rect::new(r.right(), r.y, 30.0, 30.0)));
                l.spots.push((Hit::Title, r));
            }
            let y = cy - title.height / 2.0;
            l.labels.push(Label { text: title, x: r.x + 4.0, y, color: TEXT_SECONDARY });
        }

        // ---------- The timeline ----------
        let band = if trimming { 40.0 } else { 28.0 };
        l.seek = Rect::new(22.0, h - 60.0 - band, w - 44.0, band);
        if !trimming {
            l.spots.push((Hit::Seek, l.seek));
            return l;
        }
        l.spots.push((Hit::TrimTrack, l.seek));
        let bottom = l.seek.y - 8.0;
        let mut right = l.seek.right();
        for (hit, kind, key) in
            [(Hit::TrimSave, Pill::Primary, Key::TrimSaveClip), (Hit::TrimCancel, Pill::OverVideo, Key::TrimCancel)]
        {
            let (pw, ph) = kind.size(t(key), scale);
            l.spots.push((hit, Rect::new(right - pw, bottom - ph, pw, ph)));
            right -= pw + 10.0;
        }
        let cy = l.spots.last().map_or(0.0, |s| s.1.cy());
        let title = Text::line(t(Key::TrimTitle), TRIM_TITLE, scale);
        let x = l.seek.x + 32.0;
        l.trim_label = (x + title.width + 14.0, cy);
        let y = cy - title.height / 2.0;
        l.labels.push(Label { text: title, x, y, color: TEXT_PRIMARY });
        l
    }

    // ---------- The control bar ----------

    /// The position on display, which during a drag is the pointer's and not the video's.
    pub fn shown_position(&self) -> f64 {
        self.scrub.get().unwrap_or_else(|| self.position())
    }

    fn draw_bar(&self, all: bool) {
        let scale = self.scale.get();
        let at = self.shown_position();
        let label = clock(at);
        if self.view.layout.borrow().clock.2 != label.len() {
            // Ten minutes or an hour in, the clock needs more room.
            *self.view.layout.borrow_mut() = self.lay_out();
            return self.draw_bar(true);
        }

        let l = &*self.view.layout.borrow();
        let length = self.length.get();
        let along = if length > 0.0 { (at / length).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let shown = ((along * l.seek.w * scale) as i32, (at / 1000.0) as i64);
        let trim = self.trim.get();
        if self.view.shown.replace(shown) == shown && !all && !self.view.is_active(Hit::Seek) && trim.is_none() {
            return;
        }

        let mut layer = self.view.bar.borrow_mut();
        let mut base = self.view.base.borrow_mut();
        let all = layer.place(l.bar, scale) || all;
        let Some(c) = layer.canvas.as_mut() else { return };
        if base.as_ref().is_none_or(|b| (b.width, b.height, b.scale) != (c.width, c.height, c.scale)) {
            *base = Canvas::new(c.width, c.height, scale);
        }
        let Some(base) = base.as_mut() else { return };
        if all {
            self.draw_base(base, l);
        }

        let px = |v: f32| ((v - l.bar.y) * scale) as i32;
        let from = if trim.is_some() { l.trim_label.1 - 12.0 } else { l.seek.y };
        let rows = (px(from) - 1, px(l.clock.1 + 12.0) + 1);
        if all {
            c.copy_rows(base, 0, i32::MAX);
        } else {
            c.copy_rows(base, rows.0, rows.1);
        }

        let text = Text::line(&label, TIME_TEXT, scale);
        c.text(&text, l.clock.0, l.clock.1 - text.height / 2.0 - l.bar.y, TEXT_PRIMARY, true);
        let track = l.seek.offset(0.0, -l.bar.y);
        match trim {
            Some(range) => self.draw_trim(c, l, track, range, along),
            None => {
                let active = self.view.is_active(Hit::Seek) && length > 0.0;
                let height = if active { 10.0 } else { 7.0 };
                let r = Rect::new(track.x, track.cy() - height / 2.0, track.w, height);
                if active {
                    c.fill(r, height / 2.0, TRACK);
                }
                let filled = Rect { w: track.w * along, ..r };
                // Rounded at the far end only once there is room for it.
                c.fill(filled, height / 2.0, ACCENT);
                if active {
                    c.disc(filled.right(), track.cy(), 9.0, 3.0, WHITE);
                }
            }
        }
        layer.present((!all).then_some(rows));
        layer.set_opacity(self.view.chrome.get().value(Instant::now()));
    }

    fn draw_trim(&self, c: &mut Canvas, l: &Layout, track: Rect, range: super::trim::Range, along: f32) {
        let length = self.length.get().max(1.0);
        let x = |ms: f64| track.x + track.w * (ms / length) as f32;
        let (x0, x1, cy) = (x(range.start), x(range.end), track.cy());
        let bar = Rect::new(track.x, cy - 5.0, track.w, 10.0);
        c.fill(bar, 5.0, TRACK);
        c.fill_corners(Rect { w: x0 - bar.x, ..bar }, [5.0, 0.0, 0.0, 5.0], 0x73000000);
        c.fill_corners(Rect { x: x1, w: bar.right() - x1, ..bar }, [0.0, 5.0, 5.0, 0.0], 0x73000000);
        c.fill(Rect { x: x0, w: x1 - x0, ..bar }, 0.0, ACCENT);
        c.fill(Rect::centred(track.x + track.w * along, cy, 2.0, 26.0), 1.0, TEXT_PRIMARY);
        for (at, hit) in [(x0, Hit::TrimEdge(true)), (x1, Hit::TrimEdge(false))] {
            let color = if self.view.pressed.get() == Some(hit) {
                0xFF8FBBFF
            } else if self.view.hot.get() == Some(hit) {
                0xFF6BA3FF
            } else {
                ACCENT
            };
            c.fill(Rect::centred(at, cy, 12.0, 36.0), 4.0, color);
            c.fill(Rect::centred(at, cy, 2.0, 14.0), 1.0, 0xE6FFFFFF);
        }

        let selected = loc::number((range.end - range.start) / 1000.0, 1);
        let label = tf(Key::TrimRangeLabel, &[&clock(range.start), &clock(range.end), &selected]);
        let text = Text::line(&label, Style { weight: NORMAL, ..TRIM_TITLE }, c.scale);
        let (x, cy) = l.trim_label;
        c.text(&text, x, cy - text.height / 2.0 - l.bar.y, TEXT_PRIMARY, true);
    }

    /// Everything in the control bar that does not move on its own.
    fn draw_base(&self, c: &mut Canvas, l: &Layout) {
        let up = -l.bar.y;
        if self.trim.get().is_some() {
            c.scrim(0.0, l.bar.h, &[(0.0, 0.0), (0.22, 0.70), (0.45, 0.90), (1.0, 0.95)]);
            c.icon(&icons::TRIM, l.seek.x + 12.0, l.trim_label.1 + up, 24.0, ACCENT);
        } else {
            c.scrim(0.0, l.bar.h, &[(0.0, 0.0), (0.45, 0.35), (1.0, 0.85)]);
            if !self.view.is_active(Hit::Seek) || !self.is_seekable() {
                let r = Rect::new(l.seek.x, l.seek.cy() - 3.5 + up, l.seek.w, 7.0);
                c.fill(r, 3.5, TRACK);
            }
        }
        for label in &l.labels {
            c.text(&label.text, label.x, label.y + up, label.color, true);
        }
        for &(hit, r) in &l.spots {
            self.draw_control(c, hit, r.offset(0.0, up));
        }
    }

    fn draw_control(&self, c: &mut Canvas, hit: Hit, r: Rect) {
        let enabled = self.is_enabled(hit);
        let touch = if enabled { self.view.touch(hit) } else { Touch::default() };
        let color = if enabled { TEXT_PRIMARY } else { fade(TEXT_PRIMARY, 0.3) };
        let (x, y) = (r.cx(), r.cy());
        let icon = match hit {
            Hit::Skip(seconds) => {
                let size = icon_button(c, r, touch);
                c.icon(if seconds < 0 { &icons::SKIP_BACK } else { &icons::SKIP_FORWARD }, x, y, size, color);
                let style = Style { size: SKIP.size * size / 24.0, ..SKIP };
                return centred_text(c, &seconds.abs().to_string(), style, x, y - 0.75, color);
            }
            Hit::Mute => {
                let s = self.settings.borrow();
                let size = icon_button(c, r, touch);
                let color = fade(color, if s.muted { 0.55 } else { 1.0 });
                c.icon(&icons::SPEAKER, x, y, size, color);
                let waves = match s.volume {
                    v if s.muted || v == 0 => &icons::MUTE,
                    v if v < 50 => &icons::WAVES_LOW,
                    _ => &icons::WAVES_HIGH,
                };
                return c.icon(waves, x, y, size, color);
            }
            Hit::Volume => return self.draw_volume(c, r),
            Hit::Speed => {
                c.fill(r, 6.0, if touch.down { PRESSED } else if touch.hot { HOVER } else { 0 });
                return c.outline(r, 6.0, 1.0, TRACK);
            }
            Hit::Step(delta) => {
                let opacity = if !enabled { 0.25 } else if touch.hot { 1.0 } else { 0.8 };
                let size = icon_button(c, r, touch);
                let icon = if delta < 0 { &icons::CHEVRON_LEFT } else { &icons::CHEVRON_RIGHT };
                return c.icon(icon, x, y, size, fade(TEXT_PRIMARY, opacity));
            }
            Hit::TrimSave => return Pill::Primary.draw(c, r, t(Key::TrimSaveClip), touch),
            Hit::TrimCancel => return Pill::OverVideo.draw(c, r, t(Key::TrimCancel), touch),
            Hit::Trim if self.trim.get().is_some() => {
                let size = icon_button(c, r, touch);
                return c.icon(&icons::TRIM, x, y, size, ACCENT);
            }
            Hit::Play if self.wanted.get() => &icons::PAUSE,
            Hit::Play => &icons::PLAY,
            Hit::Trim => &icons::TRIM,
            Hit::Open => &icons::OPEN,
            Hit::Settings => &icons::SETTINGS,
            Hit::Fullscreen if self.is_fullscreen() => &icons::EXIT_FULL,
            Hit::Fullscreen => &icons::ENTER_FULL,
            _ => return,
        };
        let size = icon_button(c, r, touch);
        c.icon(icon, x, y, size, color);
    }

    fn draw_volume(&self, c: &mut Canvas, r: Rect) {
        let volume = self.settings.borrow().volume;
        let cy = r.cy();
        c.fill(Rect::new(r.x, cy - 2.0, r.w, 4.0), 2.0, TRACK);
        // The untouched signal, at the middle of a track that runs to 200 %. Clear above
        // the rail, so neither the fill nor the handle can hide it.
        c.fill(Rect::new(r.cx() - 1.0, r.y, 2.0, 4.0), 1.0, fade(TEXT_TERTIARY, 0.7));
        let x = r.x + 6.0 + (r.w - 12.0) * volume as f32 / MAX_VOLUME as f32;
        if volume > 0 {
            c.fill(Rect::new(r.x, cy - 2.0, x - r.x, 4.0), 2.0, TEXT_PRIMARY);
        }
        c.circle(x, cy, 6.0, WHITE);
    }

    fn draw_top(&self) {
        let mut layer = self.view.top.borrow_mut();
        if !self.is_fullscreen() {
            return layer.discard();
        }
        let r = self.view.layout.borrow().top;
        layer.place(r, self.scale.get());
        if let Some(c) = &mut layer.canvas {
            c.scrim(0.0, r.h, &[(0.0, 0.65), (1.0, 0.0)]);
            let style = Style::new(Display, 15.0, SEMIBOLD);
            let title = Text::new(&self.title.borrow(), style, c.scale, r.w - 44.0, Fit::Line);
            c.text(&title, 22.0, 20.0, TEXT_PRIMARY, true);
        }
        layer.present(None);
        layer.set_opacity(self.view.chrome.get().value(Instant::now()));
    }

    // ---------- The start and error screens ----------

    /// Draws them into a bitmap of their own, which `paint` puts in the middle.
    fn draw_stage(&self) {
        let screen = self.screen.get();
        let mut stage = self.view.stage.borrow_mut();
        let had = stage.take().is_some();
        if screen != Screen::Media {
            let (w, h) = self.size.get();
            let width = w.min(760.0);
            // Down to the timeline.
            let room = self.view.layout.borrow().seek.y - 6.0;
            let mut column = Column { y: 0.0, items: Vec::new(), scale: self.scale.get(), cx: width / 2.0 };
            if screen == Screen::Start {
                // A low window does without the shortcuts, then without the logo.
                for left_out in 0..=2 {
                    column.items.clear();
                    column.y = 0.0;
                    column.start_screen(left_out);
                    if column.y <= room {
                        break;
                    }
                }
            } else {
                let name = self.path.borrow().as_ref().and_then(|p| p.file_name()).unwrap_or_default().to_owned();
                column.error_screen(&name.to_string_lossy());
            }
            let height = column.y + 2.0;
            let middle = (h / 2.0).min(room - height / 2.0).max(height / 2.0);
            let r = Rect::centred(w / 2.0, middle, width, height);
            let scale = self.scale.get();
            if let Some(mut c) = Canvas::new((r.w * scale) as i32, (r.h * scale).ceil() as i32, scale) {
                c.clear(BACKGROUND);
                let mut spots = Vec::new();
                for item in &column.items {
                    column.draw(&mut c, item, |hit| self.view.touch(hit));
                    if let Item::Pill(hit, spot, ..) = item {
                        spots.push((*hit, spot.offset(r.x, r.y)));
                    }
                }
                let mut layout = self.view.layout.borrow_mut();
                layout.spots.retain(|s| !s.0.is_on_stage());
                layout.spots.extend(spots);
                *stage = Some((c, r));
            }
        }
        if had || stage.is_some() {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    pub fn paint(&self) {
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut paint);
            if let Some((c, r)) = self.view.stage.borrow().as_ref() {
                let x = (r.x * c.scale).round() as i32;
                let y = (r.y * c.scale).round() as i32;
                let _ = BitBlt(dc, x, y, c.width, c.height, Some(c.dc), 0, 0, SRCCOPY);
                ExcludeClipRect(dc, x, y, x + c.width, y + c.height);
            }
            let brush = GetClassLongPtrW(self.hwnd, GCLP_HBRBACKGROUND);
            FillRect(dc, &paint.rcPaint, HBRUSH(brush as _));
            let _ = EndPaint(self.hwnd, &paint);
        }
    }

    // ---------- Saving a clip ----------

    fn draw_export(&self, all: bool) {
        let mut layer = self.view.export.borrow_mut();
        let export = self.export.borrow();
        let Some(export) = export.as_ref() else {
            if layer.is_shown() {
                layer.discard();
            }
            return;
        };
        let (w, h) = self.size.get();
        let all = layer.place(Rect::new(0.0, 0.0, w, h), self.scale.get()) || all;
        let Some(c) = &mut layer.canvas else { return };
        const GROUND: Color = 0xD9000000;

        let (x, cx) = ((w - EXPORT_WIDTH) / 2.0, w / 2.0);
        let top = h / 2.0 - 56.0;
        let bar = Rect::new(x, top + 70.0, EXPORT_WIDTH, 6.0);
        let progress = |c: &mut Canvas| {
            c.fill(bar, 3.0, TRACK);
            c.fill(Rect { w: bar.w * (export.percent / 100.0) as f32, ..bar }, 3.0, ACCENT);
        };
        if !all && self.view.dirty_progress.take() {
            let rows = ((bar.y * c.scale) as i32 - 1, (bar.bottom() * c.scale) as i32 + 1);
            c.clear_rows(rows.0, rows.1, GROUND);
            progress(c);
            return layer.present(Some(rows));
        }

        c.clear(GROUND);
        let (title, cancel) = match export.phase {
            Phase::Running => (Key::ExportSaving, true),
            Phase::Saved => (Key::ExportSaved, false),
            Phase::Cancelled => (Key::ExportCancelled, false),
        };
        centred_text(c, t(title), Style::new(Display, 17.0, SEMIBOLD), cx, top + 12.0, TEXT_PRIMARY);
        let detail = Text::new(&export.detail, HINT, c.scale, EXPORT_WIDTH, Fit::Line);
        c.text(&detail, cx - detail.width / 2.0, top + 32.0, TEXT_TERTIARY, false);
        progress(c);
        let mut layout = self.view.layout.borrow_mut();
        layout.spots.retain(|s| s.0 != Hit::ExportCancel);
        if cancel {
            let (pw, ph) = Pill::Link.size(t(Key::TrimCancel), c.scale);
            let r = Rect::new(cx - pw / 2.0, bar.bottom() + 14.0, pw, ph);
            Pill::Link.draw(c, r, t(Key::TrimCancel), self.view.touch(Hit::ExportCancel));
            layout.spots.push((Hit::ExportCancel, r));
        }
        layer.present(None);
        layer.set_opacity(1.0);
    }

    /// Only the progress bar has moved.
    pub fn redraw_progress(&self) {
        self.view.dirty_progress.set(true);
        self.redraw(EXPORT);
    }
}

/// Things stacked in the middle of the window.
struct Column {
    y: f32,
    items: Vec<Item>,
    scale: f32,
    cx: f32,
}

enum Item {
    Logo(f32),
    Exclamation(f32),
    Text(Text, f32, f32, Color),
    Pill(Hit, Rect, Pill, &'static str),
}

impl Column {
    fn text(&mut self, gap: f32, text: Text, color: Color) {
        let (x, y) = (self.cx - text.width / 2.0, self.y + gap);
        self.y = y + text.height;
        self.items.push(Item::Text(text, x, y, color));
    }

    fn pill(&mut self, gap: f32, hit: Hit, kind: Pill, label: Key) {
        let (w, h) = kind.size(t(label), self.scale);
        let r = Rect::new((self.cx - w / 2.0).round(), (self.y + gap).round(), w, h);
        self.y = r.bottom();
        self.items.push(Item::Pill(hit, r, kind, t(label)));
    }

    fn start_screen(&mut self, left_out: u32) {
        let s = self.scale;
        if left_out < 2 {
            self.items.push(Item::Logo(32.0));
            self.y = 84.0;
        }
        self.text(0.0, Text::line("Iris", Style::new(Display, 26.0, SEMIBOLD), s), TEXT_PRIMARY);
        self.text(6.0, Text::line(t(Key::StartDropHere), Style::new(Text, 14.0, NORMAL), s), TEXT_SECONDARY);
        self.pill(26.0, Hit::StageOpen, Pill::Primary, Key::StartOpenVideo);
        self.y += 14.0;
        if left_out < 1 {
            let hint = Text::new(t(Key::StartShortcuts), HINT, s, self.cx * 2.0 - 20.0, Fit::WrapCentred(17.0));
            self.text(20.0, hint, TEXT_TERTIARY);
        }

        // Two links on one line, with a dot between them.
        let (first, second) = (t(Key::StartDefaultPlayerLink), t(Key::StartSettingsLink));
        let ((w1, h), (w2, _)) = (Pill::Link.size(first, s), Pill::Link.size(second, s));
        let dot = Text::line("·", LINK, s);
        let gap = dot.width + 20.0;
        let (x, y) = ((self.cx - (w1 + gap + w2) / 2.0).round(), self.y + 4.0);
        self.items.push(Item::Pill(Hit::Associate, Rect::new(x, y, w1, h), Pill::Link, first));
        self.items.push(Item::Pill(Hit::StageSettings, Rect::new(x + w1 + gap, y, w2, h), Pill::Link, second));
        let dot_y = y + (h - dot.height) / 2.0;
        self.items.push(Item::Text(dot, x + w1 + 10.0, dot_y, TEXT_TERTIARY));
        self.y = y + h;
    }

    fn error_screen(&mut self, file: &str) {
        let s = self.scale;
        let width = (self.cx * 2.0).min(420.0);
        self.items.push(Item::Exclamation(26.0));
        self.y = 52.0;
        let heading = Style::new(Display, 19.0, SEMIBOLD);
        self.text(18.0, Text::new(t(Key::ErrorHeading), heading, s, width, Fit::WrapCentred(25.0)), TEXT_PRIMARY);
        let name = Style::new(Mono, 12.5, NORMAL);
        self.text(10.0, Text::new(file, name, s, width, Fit::Line), TEXT_SECONDARY);
        self.text(12.0, Text::new(t(Key::ErrorBody), LINK, s, width, Fit::WrapCentred(19.0)), TEXT_TERTIARY);
        self.pill(24.0, Hit::StageOpen, Pill::Primary, Key::ErrorOpenAnother);
    }

    fn draw(&self, c: &mut Canvas, item: &Item, touch: impl Fn(Hit) -> Touch) {
        match item {
            Item::Logo(cy) => logo(c, self.cx, *cy, 64.0),
            Item::Exclamation(cy) => {
                c.ring(self.cx, *cy, 24.8, 2.4, TEXT_TERTIARY);
                centred_text(c, "!", Style::new(Display, 26.0, SEMIBOLD), self.cx, *cy, TEXT_TERTIARY);
            }
            Item::Text(text, x, y, color) => c.text(text, *x, *y, *color, false),
            Item::Pill(hit, r, kind, label) => kind.draw(c, *r, label, touch(*hit)),
        }
    }
}
