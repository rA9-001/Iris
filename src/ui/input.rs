//! Mouse and keyboard.

use super::{
    dialog::Page,
    draw::{BAR, EXPORT, FADE_AWAY, STAGE, TIME},
    player::{Player, Screen, TIMER_TIP},
    window,
};
use crate::{
    loc::{clock, t, tf, Key},
    settings::MAX_VOLUME,
};
use std::cell::Cell;
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::ScreenToClient,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

/// Everything the pointer can be over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Seconds, negative for back.
    Skip(i32),
    Play,
    Speed,
    /// To the previous (-1) or next (1) file in the folder.
    Step(isize),
    Title,
    Mute,
    Volume,
    Trim,
    Open,
    Settings,
    Fullscreen,
    Seek,
    /// The start (true) or end of the range.
    TrimEdge(bool),
    TrimTrack,
    TrimCancel,
    TrimSave,
    ExportCancel,
    StageOpen,
    StageSettings,
    Associate,
    /// On the controls, but on nothing in particular.
    Bar,
    /// The start or error screen, where a click anywhere opens a file.
    Stage,
    Video,
    /// Under the overlay of a running export.
    Blocked,
}

impl Hit {
    /// On the start or error screen rather than on the controls.
    pub fn is_on_stage(self) -> bool {
        matches!(self, Self::StageOpen | Self::StageSettings | Self::Associate)
    }

    fn is_clickable(self) -> bool {
        !matches!(self, Self::Title | Self::Bar | Self::Stage | Self::Video | Self::Blocked)
    }

    /// What has to be drawn again when the pointer comes or goes.
    fn affects(self) -> u8 {
        match self {
            Self::TrimEdge(_) => TIME,
            Self::ExportCancel => EXPORT,
            hit if hit.is_on_stage() => STAGE,
            hit if hit.is_clickable() => BAR,
            _ => 0,
        }
    }
}

const VOLUME_STEP: i32 = 5;
const TIP_DELAY: u32 = 500;

thread_local! {
    static POINTER: Cell<(f32, f32)> = const { Cell::new((-1.0, -1.0)) };
    /// Where in a trim handle it was picked up, so it does not jump to the pointer.
    static GRIP: Cell<f32> = const { Cell::new(0.0) };
}

impl Player {
    pub fn is_enabled(&self, hit: Hit) -> bool {
        match hit {
            Hit::Skip(_) | Hit::Seek | Hit::Trim => self.screen.get() == Screen::Media,
            // Another file would throw a trim range away.
            Hit::Step(delta) => self.trim.get().is_none() && self.neighbour(delta).is_some(),
            _ => true,
        }
    }

    fn hit(&self, x: f32, y: f32) -> Hit {
        let l = self.view.layout.borrow();
        let over = |hit: Hit| l.spots.iter().any(|s| s.0 == hit && s.1.contains(x, y));
        if self.export.borrow().is_some() {
            return if over(Hit::ExportCancel) { Hit::ExportCancel } else { Hit::Blocked };
        }
        if let Some(range) = self.trim.get().filter(|_| l.seek.y <= y && y < l.seek.bottom()) {
            // The end is on top of the start, as it is drawn.
            for (start, at) in [(false, range.end), (true, range.start)] {
                if (x - self.time_to_x(at)).abs() <= 8.0 {
                    return Hit::TrimEdge(start);
                }
            }
        }
        if let Some(&(hit, _)) = l.spots.iter().find(|s| s.1.contains(x, y)) {
            return if self.is_enabled(hit) { hit } else { Hit::Bar };
        }
        if l.bar.contains(x, y) || l.top.contains(x, y) {
            Hit::Bar
        } else if self.screen.get() == Screen::Media {
            Hit::Video
        } else {
            Hit::Stage
        }
    }

    pub fn is_over_bars(&self) -> bool {
        let (x, y) = POINTER.get();
        let l = self.view.layout.borrow();
        l.bar.contains(x, y) || l.top.contains(x, y)
    }

    pub fn is_dragging(&self) -> bool {
        matches!(self.view.pressed.get(), Some(Hit::TrimEdge(_) | Hit::TrimTrack | Hit::Seek))
    }

    // ---------- Places on the timeline ----------

    fn time_to_x(&self, ms: f64) -> f32 {
        let track = self.view.layout.borrow().seek;
        track.x + track.w * (ms / self.length.get().max(1.0)).clamp(0.0, 1.0) as f32
    }

    fn x_to_time(&self, x: f32) -> f64 {
        let track = self.view.layout.borrow().seek;
        ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0) as f64 * self.length.get()
    }

    // ---------- Mouse ----------

    pub fn mouse_move(&self, x: f32, y: f32) {
        let (lx, ly) = POINTER.replace((x, y));
        if (lx, ly) == (x, y) {
            // Windows also sends this when a window under the pointer changes.
            return;
        }
        match self.view.pressed.get() {
            Some(Hit::Seek) => {
                // Keep the readout live, but leave the decoder alone until the button is up.
                self.scrub.set(Some(self.x_to_time(x)));
                self.redraw(TIME);
            }
            Some(Hit::Volume) => self.drag_volume(x),
            Some(Hit::TrimEdge(start)) => self.drag_edge(start, self.x_to_time(x - GRIP.get())),
            Some(Hit::TrimTrack) => self.seek(self.x_to_time(x)),
            _ => {}
        }
        self.point_at(self.hit(x, y), x);
        // A nudged desk should not wake the controls up.
        if self.view.is_chrome_up() || (x - lx).abs() >= 2.0 || (y - ly).abs() >= 2.0 {
            self.show_chrome();
        }
    }

    /// Updates everything that depends on what the pointer is over.
    fn point_at(&self, hit: Hit, x: f32) {
        // While something is held, nothing else lights up.
        let hit = match self.view.pressed.get() {
            Some(pressed) if pressed != hit => None,
            _ => Some(hit),
        };
        let before = self.view.hot.replace(hit);
        if before != hit {
            self.redraw(before.map_or(0, Hit::affects) | hit.map_or(0, Hit::affects));
            self.update_cursor();
            if self.view.pressed.get() != Some(Hit::Seek) {
                self.hide_tip();
            }
            if hit.is_some_and(|h| self.tip(h).is_some()) && self.view.pressed.get().is_none() {
                unsafe { SetTimer(Some(self.hwnd), TIMER_TIP, TIP_DELAY, None) };
            }
        }
        if (hit == Some(Hit::Seek) || self.view.pressed.get() == Some(Hit::Seek)) && self.is_seekable() {
            let track = self.view.layout.borrow().seek;
            let x = x.clamp(track.x, track.right());
            self.show_bubble(&clock(self.x_to_time(x)), x, track.y);
        }
    }

    /// What a control does, for anybody who waits over it.
    fn tip(&self, hit: Hit) -> Option<String> {
        let key = match hit {
            Hit::Skip(-10) => Key::TipBack10,
            Hit::Skip(-5) => Key::TipBack5,
            Hit::Skip(5) => Key::TipForward5,
            Hit::Skip(_) => Key::TipForward10,
            Hit::Play => Key::TipPlayPause,
            Hit::Speed => Key::TipSpeed,
            Hit::Mute => Key::TipMute,
            Hit::Trim => Key::TipTrim,
            Hit::Open => Key::TipOpen,
            Hit::Settings => Key::TipSettings,
            Hit::Fullscreen => Key::TipFullscreen,
            Hit::Step(delta) => {
                let file = self.neighbour(delta)?;
                let key = if delta < 0 { Key::NavPrevious } else { Key::NavNext };
                return Some(tf(key, &[&file.file_name()?.to_string_lossy()]));
            }
            Hit::Title => {
                let folder = self.folder.borrow();
                let number = (self.folder_index.get()? + 1).to_string();
                let of = folder.files.len().to_string();
                return Some(tf(Key::NavPosition, &[&number, &of, &folder.path.to_string_lossy()]));
            }
            _ => return None,
        };
        Some(t(key).into())
    }

    pub fn show_tip(&self) {
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_TIP) };
        let Some(hit) = self.view.hot.get().filter(|_| self.view.is_chrome_up()) else { return };
        let Some(text) = self.tip(hit) else { return };
        let spot = self.view.layout.borrow().spots.iter().find(|s| s.0 == hit).map(|s| s.1);
        if let Some(r) = spot {
            self.show_bubble(&text, r.cx(), r.y - 6.0);
        }
    }

    pub fn mouse_leave(&self) {
        // A drag holds the mouse and may well travel outside the window.
        if self.view.pressed.get().is_some() {
            return;
        }
        POINTER.set((-1.0, -1.0));
        if let Some(hot) = self.view.hot.take() {
            self.redraw(hot.affects());
        }
        self.hide_tip();
        self.hide_chrome(FADE_AWAY);
    }

    pub fn mouse_down(&self, x: f32, y: f32, double: bool) {
        let hit = self.hit(x, y);
        POINTER.set((x, y));
        self.hide_tip();
        if hit == Hit::Video {
            self.toggle_play();
            if double {
                // The first click of the pair toggled playback; that has just undone it.
                self.set_fullscreen(!self.is_fullscreen());
            }
            return;
        }
        if !hit.is_clickable() && hit != Hit::Stage {
            return;
        }
        self.view.pressed.set(Some(hit));
        self.view.hot.set(Some(hit));
        unsafe { SetCapture(self.hwnd) };
        self.redraw(hit.affects());
        match hit {
            Hit::Seek if self.is_seekable() => {
                let to = self.x_to_time(x);
                self.seek(to);
                self.scrub.set(Some(to));
                self.point_at(hit, x);
            }
            Hit::Volume => self.drag_volume(x),
            Hit::TrimEdge(start) => {
                let at = self.trim.get().map_or(0.0, |r| if start { r.start } else { r.end });
                GRIP.set(x - self.time_to_x(at));
            }
            Hit::TrimTrack => self.seek(self.x_to_time(x)),
            _ => {}
        }
    }

    pub fn mouse_up(&self, x: f32, y: f32) {
        let Some(pressed) = self.view.pressed.take() else { return };
        // Letting go of the mouse clears this, so it is picked up first.
        let scrubbed = self.scrub.take();
        self.release_mouse();
        // The drag may have ended outside the window, which has not been reported yet.
        window::track_leave(self.hwnd);
        self.redraw(pressed.affects() | TIME);
        let hit = self.hit(x, y);
        if pressed == Hit::Seek {
            if let Some(to) = scrubbed {
                // Pressing went there already; only a drag has somewhere new to go.
                if (to - self.position()).abs() > 400.0 || !self.wanted.get() {
                    self.seek(to);
                }
            }
        } else if pressed == hit {
            self.act(hit);
        }
        self.point_at(self.hit(x, y), x);
        self.show_chrome();
    }

    fn act(&self, hit: Hit) {
        match hit {
            Hit::Skip(seconds) => self.nudge(seconds as f64 * 1000.0),
            Hit::Play => self.toggle_play(),
            Hit::Speed => self.step_rate(1, true),
            Hit::Step(delta) => self.step_folder(delta),
            Hit::Mute => self.toggle_mute(),
            Hit::Trim => self.set_trim(self.trim.get().is_none()),
            Hit::Open | Hit::Stage | Hit::StageOpen => self.browse(),
            Hit::Settings | Hit::StageSettings => self.show_dialog(Page::Settings),
            Hit::Associate => self.show_dialog(Page::Association),
            Hit::Fullscreen => self.set_fullscreen(!self.is_fullscreen()),
            Hit::TrimCancel => self.set_trim(false),
            Hit::TrimSave => self.save_clip(),
            Hit::ExportCancel => self.cancel_export(),
            _ => {}
        }
    }

    pub fn release_mouse(&self) {
        let _ = unsafe { ReleaseCapture() };
    }

    /// Something else has taken the mouse: whatever was being held is let go.
    pub fn drop_capture(&self) {
        self.scrub.set(None);
        if let Some(pressed) = self.view.pressed.take() {
            self.redraw(pressed.affects() | TIME);
        }
    }

    fn drag_volume(&self, x: f32) {
        let r = self.view.layout.borrow().volume;
        // The handle is 12 units wide and stays inside the track.
        let along = ((x - r.x - 6.0) / (r.w - 12.0)).clamp(0.0, 1.0);
        self.apply_volume((along * MAX_VOLUME as f32).round() as i32, false, false);
    }

    pub fn wheel(&self, delta: i16) {
        self.step_volume(if delta > 0 { VOLUME_STEP } else { -VOLUME_STEP });
    }

    pub fn update_cursor(&self) {
        // Only while the pointer is actually here; it may be over another window by now.
        let mut at = POINT::default();
        unsafe {
            if GetCursorPos(&mut at).is_err() || WindowFromPoint(at) != self.hwnd && !self.has_capture() {
                return;
            }
            let _ = ScreenToClient(self.hwnd, &mut at);
        }
        if !self.view.is_chrome_up() {
            unsafe { SetCursor(None) };
            return;
        }
        window::set_cursor(match self.view.pressed.get().or(self.view.hot.get()) {
            Some(Hit::TrimEdge(_)) => IDC_SIZEWE,
            Some(hit) if hit.is_clickable() => IDC_HAND,
            _ => IDC_ARROW,
        });
    }

    fn has_capture(&self) -> bool {
        unsafe { GetCapture() == self.hwnd }
    }

    // ---------- Keyboard ----------

    /// Returns whether the key means anything here.
    pub fn key(&self, code: u16) -> bool {
        let key = VIRTUAL_KEY(code);
        // While a clip is being written the only useful key is the one that stops it.
        if self.export.borrow().is_some() {
            if key == VK_ESCAPE {
                self.cancel_export();
            }
            return true;
        }
        let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
        let (ctrl, shift) = (held(VK_CONTROL), held(VK_SHIFT));
        let trimming = self.trim.get().is_some();
        match key {
            VK_SPACE | VK_K | VK_MEDIA_PLAY_PAUSE => self.toggle_play(),
            VK_OEM_COMMA if ctrl => self.show_dialog(Page::Settings),
            VK_LEFT if ctrl => self.step_folder(-1),
            VK_RIGHT if ctrl => self.step_folder(1),
            VK_LEFT => self.nudge(if shift { -1_000.0 } else { -5_000.0 }),
            VK_RIGHT => self.nudge(if shift { 1_000.0 } else { 5_000.0 }),
            VK_J => self.nudge(-10_000.0),
            VK_L => self.nudge(10_000.0),
            // The same keys that do volume: both are "more" and "less" of something.
            VK_UP if ctrl => self.step_rate(1, false),
            VK_DOWN if ctrl => self.step_rate(-1, false),
            VK_UP => self.step_volume(VOLUME_STEP),
            VK_DOWN => self.step_volume(-VOLUME_STEP),
            VK_M => self.toggle_mute(),
            VK_F | VK_RETURN => self.set_fullscreen(!self.is_fullscreen()),
            // Fullscreen first: it is the bigger change to be undone.
            VK_ESCAPE if self.is_fullscreen() => self.set_fullscreen(false),
            VK_ESCAPE if trimming => self.set_trim(false),
            VK_T => self.set_trim(!trimming),
            VK_R => self.cycle_end_action(),
            VK_OEM_PERIOD => self.step_frame(),
            VK_S => self.copy_frame(),
            // The editors' keys for in and out points. O only opens a file while there is
            // no range it could mean instead.
            VK_I if trimming => self.set_edge_here(true),
            VK_O if trimming => self.set_edge_here(false),
            VK_O => self.browse(),
            VK_HOME => self.seek_to_fraction(0.0),
            VK_END => self.seek_to_fraction(0.999),
            VK_0 | VK_NUMPAD0 if ctrl => self.apply_rate(1.0),
            // The number keys jump to that tenth of the file.
            _ if !ctrl && (VK_0.0..=VK_9.0).contains(&code) => self.seek_to_fraction((code - VK_0.0) as f64 / 10.0),
            _ if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&code) => {
                self.seek_to_fraction((code - VK_NUMPAD0.0) as f64 / 10.0)
            }
            _ => return false,
        }
        self.show_chrome();
        true
    }
}
