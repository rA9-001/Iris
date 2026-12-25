//! The player window: what is open, where playback is, and everything that changes either.
//!
//! There is one player for the life of the process. All of its state sits in cells, because
//! a window procedure is re-entrant: showing a dialog or resizing the window runs it again
//! from inside itself. Borrows are kept to single statements for the same reason.

use super::{
    dialog::{self, Page},
    draw::{View, BAR, LAYOUT, STAGE, TIME, TOP},
    files,
    trim::{Export, Range},
    window,
};
use crate::{
    associations,
    engine::{self, Command, Engine, Event, WM_ENGINE},
    folder::Folder,
    frame, icons, instance,
    loc::{self, t, tf, Key, Language},
    mark,
    settings::{self, EndAction, Settings, MAX_VOLUME},
};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    core::{w, BOOL, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            DataExchange::COPYDATASTRUCT,
            Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED},
            Threading::{GetCurrentProcess, TerminateProcess},
        },
        UI::{
            Controls::WM_MOUSELEAVE,
            HiDpi::{GetDpiForSystem, GetDpiForWindow},
            WindowsAndMessaging::*,
        },
    },
};

/// Something has to be drawn again.
pub const WM_FLUSH: u32 = WM_APP + 2;
/// The screen has refreshed while an animation is running.
pub const WM_FRAME: u32 = WM_APP + 3;
/// A folder has been listed; `lParam` owns the listing.
const WM_FOLDER: u32 = WM_APP + 4;
/// A frame has reached the clipboard (1) or not (0).
const WM_COPIED: u32 = WM_APP + 5;
/// Export progress in tenths of a percent.
pub const WM_PROGRESS: u32 = WM_APP + 6;
/// An export is over; `lParam` owns its outcome.
pub const WM_EXPORTED: u32 = WM_APP + 7;
/// The window is up: time for everything that could wait until then.
const WM_SETTLED: u32 = WM_APP + 8;
/// Iris has never been set up with Windows on this account.
const WM_OFFER: u32 = WM_APP + 9;

pub const TIMER_HIDE: usize = 1;
const TIMER_TICK: usize = 2;
pub const TIMER_TIP: usize = 3;
pub const TIMER_EXPORT: usize = 4;
const TIMER_CLOSE: usize = 5;

const MIN_WIDTH: f32 = 520.0;
const MIN_HEIGHT: f32 = 320.0;

/// The speeds the button and the shortcuts step through.
const RATES: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

/// Seeking exactly to the end would finish the file, so seeks stop this far short of it.
const END_MARGIN: f64 = 250.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    /// Nothing open: the start screen.
    Start,
    Media,
    /// The file could not be played.
    Error,
}

/// Playback position. libvlc reports it four times a second; in between it is carried
/// forward, so the clock turns over when the second does.
#[derive(Clone, Copy)]
struct Clock {
    at: f64,
    since: Instant,
    /// Where a seek started from, and when. Reports sent before it took effect may still be
    /// on their way.
    seeking: Option<(f64, Instant)>,
}

/// What to go back to when leaving fullscreen.
#[derive(Clone, Copy)]
struct Windowed {
    style: i32,
    rect: RECT,
    placement: WINDOWPLACEMENT,
}

pub struct Player {
    pub hwnd: HWND,
    /// The window libvlc draws into. Hidden until there is a picture.
    host: HWND,
    pub engine: Engine,
    pub settings: RefCell<Settings>,
    pub view: View,

    pub scale: Cell<f32>,
    /// Client area in device-independent units.
    pub size: Cell<(f32, f32)>,
    windowed: Cell<Option<Windowed>>,
    maximized: Cell<bool>,
    /// Maximised because a file was passed in, not because the user asked.
    forced_maximize: Cell<bool>,
    closing: Cell<bool>,

    pub screen: Cell<Screen>,
    pub path: RefCell<Option<PathBuf>>,
    /// File name without its extension.
    pub title: RefCell<String>,
    /// Counts opened files, so events about an earlier one can be told apart.
    generation: Cell<u32>,
    /// Whether the user wants the file to be running. What the play button shows.
    pub wanted: Cell<bool>,
    /// Whether frames are actually moving.
    playing: Cell<bool>,
    /// This file has been seen playing.
    started: Cell<bool>,
    pub ended: Cell<bool>,
    pub length: Cell<f64>,
    clock: Cell<Clock>,
    /// Where frame stepping has walked to: libvlc does not move its clock when it steps.
    stepped: Cell<Option<f64>>,
    /// Kept across files for the session but never saved: starting a fresh launch at
    /// anything but normal speed is a nasty surprise.
    pub rate: Cell<f64>,
    /// Where the pointer is on the timeline while it is being dragged.
    pub scrub: Cell<Option<f64>>,
    /// How many have been asked for.
    snapshots: Cell<u32>,

    pub folder: RefCell<Folder>,
    pub folder_index: Cell<Option<usize>>,

    pub trim: Cell<Option<Range>>,
    pub export: RefCell<Option<Export>>,
    /// Handed over while a clip was being written; opened once that is done.
    pub waiting: RefCell<Option<PathBuf>>,

    /// Under a dialog the controls stay up.
    pub dialog_open: Cell<bool>,
}

thread_local! {
    static APP: Cell<Option<&'static Player>> = const { Cell::new(None) };
}

/// The player. Only called from its own thread, once the window exists.
pub fn app() -> &'static Player {
    APP.get().expect("called from the window's own thread")
}

pub fn message_box(owner: HWND, text: &str, warning: bool) {
    let icon = if warning { MB_ICONWARNING } else { MB_ICONINFORMATION };
    unsafe { MessageBoxW(Some(owner), &HSTRING::from(text), w!("Iris"), MB_OK | icon) };
}

/// Opens the window, plays `path` if there is one, and returns when the player is closed.
pub fn run(engine: Engine, path: Option<PathBuf>) {
    let settings = Settings::load();
    // Before anything is laid out, so no label is ever seen changing.
    loc::set_language(settings.language);
    mark!("settings read");

    let player = Player::create(engine, settings, path.is_some());
    APP.set(Some(player));
    player.engine.attach(player.hwnd);
    mark!("window created");
    if let Some(path) = &path {
        player.open(path);
    }
    player.reveal();
    mark!("window revealed");
    unsafe {
        let _ = PostMessageW(Some(player.hwnd), WM_SETTLED, WPARAM(0), LPARAM(0));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

// ----------------------------------------------------------------------
//  The window
// ----------------------------------------------------------------------

#[link(name = "imm32")]
extern "system" {
    /// For one thread; 0 is this one.
    fn ImmDisableIME(thread: u32) -> BOOL;
}

impl Player {
    fn create(engine: Engine, settings: Settings, has_file: bool) -> &'static Self {
        const HOST: PCWSTR = w!("Iris.Video");
        window::register_class(instance::WINDOW_CLASS, wndproc, CS_DBLCLKS);
        window::register_class(HOST, host_proc, WNDCLASS_STYLES(0));

        unsafe {
            // Iris has no text fields. Without this Windows loads its whole input method
            // framework the moment the window gets the focus, a third of the launch. The
            // file dialogs, which do have them, run on a thread of their own.
            let _ = ImmDisableIME(0);

            let dpi = GetDpiForSystem() as f64 / 96.0;
            let area = placement(&settings, dpi);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                instance::WINDOW_CLASS,
                w!("Iris"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                None,
                None,
                None,
                None,
            )
            .expect("Windows can create a window");
            window::dark_frame(hwnd);
            window::cloak(hwnd, true);

            // Made after the controls, so it is underneath them. Disabled, so every mouse message comes to the main window,
            // even over the windows libvlc puts inside.
            let view = View::new(hwnd);
            let host = CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                HOST,
                None,
                WS_CHILD | WS_DISABLED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(hwnd),
                None,
                None,
                None,
            )
            .unwrap_or_default();

            let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
            Box::leak(Box::new(Self {
                hwnd,
                host,
                engine,
                view,
                scale: Cell::new(scale),
                size: Cell::new((0.0, 0.0)),
                windowed: Cell::new(None),
                maximized: Cell::new(has_file || settings.maximized),
                forced_maximize: Cell::new(has_file && !settings.maximized),
                closing: Cell::new(false),
                screen: Cell::new(Screen::Start),
                path: RefCell::default(),
                title: RefCell::default(),
                generation: Cell::new(0),
                wanted: Cell::new(false),
                playing: Cell::new(false),
                started: Cell::new(false),
                ended: Cell::new(false),
                length: Cell::new(0.0),
                clock: Cell::new(Clock { at: 0.0, since: Instant::now(), seeking: None }),
                stepped: Cell::new(None),
                rate: Cell::new(1.0),
                scrub: Cell::new(None),
                snapshots: Cell::new(0),
                folder: RefCell::default(),
                folder_index: Cell::new(None),
                trim: Cell::new(None),
                export: RefCell::default(),
                waiting: RefCell::default(),
                dialog_open: Cell::new(false),
                settings: RefCell::new(settings),
            }))
        }
    }

    /// Puts the window on screen already complete: it is shown cloaked, drawn, and only
    /// then uncovered, so it never appears empty or changes size in front of anyone.
    fn reveal(&self) {
        unsafe {
            let show = if self.maximized.get() { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL };
            let _ = ShowWindow(self.hwnd, show);
            self.flush();
            let _ = UpdateWindow(self.hwnd);
            window::cloak(self.hwnd, false);
        }
    }

    pub fn is_fullscreen(&self) -> bool {
        self.windowed.get().is_some()
    }

    pub fn set_fullscreen(&self, on: bool) {
        if on == self.is_fullscreen() {
            return;
        }
        unsafe {
            if on {
                let mut placement =
                    WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut placement);
                let mut rect = RECT::default();
                let _ = GetWindowRect(self.hwnd, &mut rect);
                let style = GetWindowLongW(self.hwnd, GWL_STYLE);
                // Set first: WM_GETMINMAXINFO consults it during the change below.
                self.windowed.set(Some(Windowed { style, rect, placement }));
                // The window stays maximised if it was, so nothing visibly moves: the frame
                // goes and the rectangle grows over the taskbar in one step.
                let bare = style & !(WS_CAPTION.0 | WS_THICKFRAME.0) as i32;
                SetWindowLongW(self.hwnd, GWL_STYLE, bare);
                self.move_to(window::monitor(self.hwnd).rcMonitor, HWND_TOPMOST);
            } else if let Some(before) = self.windowed.take() {
                SetWindowLongW(self.hwnd, GWL_STYLE, before.style);
                self.move_to(before.rect, HWND_NOTOPMOST);
            }
        }
        self.redraw(LAYOUT | TOP);
        self.show_chrome();
    }

    fn move_to(&self, r: RECT, order: HWND) {
        let flags = SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_NOACTIVATE;
        let _ = unsafe {
            SetWindowPos(self.hwnd, Some(order), r.left, r.top, r.right - r.left, r.bottom - r.top, flags)
        };
    }

    fn on_size(&self, kind: u32, width: i32, height: i32) {
        // Minimising says nothing about how big the window should be.
        if kind == SIZE_MINIMIZED {
            return;
        }
        if !self.is_fullscreen() && self.maximized.replace(kind == SIZE_MAXIMIZED) != (kind == SIZE_MAXIMIZED) {
            // The user has chosen a state, so from here on it is theirs and gets saved.
            self.forced_maximize.set(false);
        }
        let scale = self.scale.get();
        let size = (width as f32 / scale, height as f32 / scale);
        let _ = unsafe {
            SetWindowPos(self.host, None, 0, 0, width, height, SWP_NOZORDER | SWP_NOACTIVATE)
        };
        if self.size.replace(size) != size {
            self.redraw(LAYOUT);
            // Now rather than later, so the controls move with the edge being dragged.
            self.flush();
        }
    }

    /// Remembers the window for next time. The normal rectangle is saved even while
    /// maximised or fullscreen, so there is always something sensible to restore down to.
    fn save_state(&self) {
        unsafe {
            let mut now = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(self.hwnd, &mut now);
            let placement = self.windowed.get().map_or(now, |w| w.placement);
            let r = placement.rcNormalPosition;
            // These come relative to the work area of the main display, not to its corner.
            let main = window::primary();
            let (dx, dy) = (main.rcWork.left - main.rcMonitor.left, main.rcWork.top - main.rcMonitor.top);
            let dpi = GetDpiForSystem() as f64 / 96.0;
            let scale = self.scale.get() as f64;

            let mut s = self.settings.borrow_mut();
            s.position = Some(((r.left + dx) as f64 / dpi, (r.top + dy) as f64 / dpi));
            s.width = (r.right - r.left) as f64 / scale;
            s.height = (r.bottom - r.top) as f64 / scale;
            if !self.forced_maximize.get() {
                s.maximized = self.maximized.get();
            }
            s.save();
        }
    }

    fn close(&self) {
        self.save_state();
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        if let Some(export) = self.export.borrow().as_ref().filter(|_| !self.closing.replace(true)) {
            // Half a clip on disk looks like a real one. Give the export a moment to take
            // it back before going.
            export.cancel();
            unsafe { SetTimer(Some(self.hwnd), TIMER_CLOSE, 3000, None) };
            return;
        }
        self.exit();
    }

    fn exit(&self) -> ! {
        // Everything worth keeping is on disk. Taking libvlc apart politely can take
        // seconds, for memory and handles that Windows is about to reclaim anyway.
        unsafe {
            let _ = TerminateProcess(GetCurrentProcess(), 0);
        }
        std::process::exit(0)
    }

    /// Another Iris was started. There is only ever one window, so this one takes the file
    /// and comes to the front.
    fn on_handover(&self, data: &COPYDATASTRUCT) -> bool {
        if data.dwData != instance::HANDOVER || self.closing.get() {
            return false;
        }
        let text = if data.cbData == 0 {
            &[]
        } else {
            // Windows copied the sender's UTF-16 into this process for the length of the call.
            unsafe { std::slice::from_raw_parts(data.lpData.cast::<u16>(), data.cbData as usize / 2) }
        };
        let path = PathBuf::from(HSTRING::from_wide(text).to_os_string());
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
        if !path.as_os_str().is_empty() {
            self.open(&path);
        }
        true
    }

    /// Everything that could wait until the window was up.
    fn on_settled(&self) {
        files::accept_drops(self.hwnd);
        // A trial run or a debug build must not take over from the Iris that is installed.
        if settings::profile().is_some() || cfg!(debug_assertions) {
            return;
        }
        let asked = self.settings.borrow().association_prompt_shown;
        let post = self.poster();
        std::thread::spawn(move || {
            // Iris is portable, so the exe can be moved after it was registered. Repair the
            // stored paths, and take back the types that are still Iris's to take.
            if associations::is_stale() {
                if associations::register().is_ok() {
                    associations::claim_available();
                }
            } else if !asked && !associations::is_registered() {
                post(WM_OFFER, 0);
            }
        });
    }

    /// Sends messages to this window from other threads.
    pub fn poster(&self) -> impl Fn(u32, isize) + Send + Copy + 'static {
        let hwnd = self.hwnd.0 as isize;
        move |message, value| {
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), message, WPARAM(0), LPARAM(value)) };
        }
    }

    pub fn show_dialog(&self, page: Page) {
        if self.dialog_open.get() {
            return;
        }
        self.show_chrome();
        self.modal(|| dialog::show(self.hwnd, page));
    }

    /// Runs something modal with the controls pinned open underneath it. A dialog blocks the
    /// window only once it is on screen, so whatever opens one on request has to check
    /// `dialog_open` first: a key pressed twice would open two.
    pub fn modal<T>(&self, run: impl FnOnce() -> T) -> T {
        self.release_mouse();
        let before = self.dialog_open.replace(true);
        let result = run();
        self.dialog_open.set(before);
        self.show_chrome();
        result
    }

    pub fn set_language(&self, language: Language) {
        if loc::language() == language {
            return;
        }
        loc::set_language(language);
        {
            let mut s = self.settings.borrow_mut();
            s.language = language;
            s.save();
        }
        self.redraw(LAYOUT);
        // The right-click entry and the type names were written into the registry in the
        // old language, so they only follow along if they are written again.
        if settings::profile().is_none() {
            std::thread::spawn(|| {
                if associations::is_registered() {
                    let _ = associations::register();
                }
            });
        }
    }
}

/// Where the window goes: where it was left, if that is still on a display, and otherwise
/// in the middle of the main one.
fn placement(settings: &Settings, dpi: f64) -> RECT {
    let rect = |x: f64, y: f64, w: f64, h: f64| RECT {
        left: x.round() as i32,
        top: y.round() as i32,
        right: (x + w).round() as i32,
        bottom: (y + h).round() as i32,
    };
    let (width, height) = (settings.width * dpi, settings.height * dpi);
    let saved = settings.position.map(|(x, y)| rect(x * dpi, y * dpi, width, height));
    let monitor = saved.map(|r| unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }).filter(|m| !m.is_invalid());
    let work = monitor.map_or_else(window::primary, window::monitor_info).rcWork;

    let fit = |size: f64, least: f32, room: i32| size.min(room as f64).max(least as f64 * dpi);
    let width = fit(width, MIN_WIDTH, work.right - work.left);
    let height = fit(height, MIN_HEIGHT, work.bottom - work.top);
    match saved.filter(|_| monitor.is_some()) {
        Some(r) => rect(r.left as f64, r.top as f64, width, height),
        None => rect(
            (work.left + work.right) as f64 / 2.0 - width / 2.0,
            (work.top + work.bottom) as f64 / 2.0 - height / 2.0,
            width,
            height,
        ),
    }
}

// ----------------------------------------------------------------------
//  Opening files
// ----------------------------------------------------------------------

impl Player {
    pub fn open(&self, path: &Path) {
        // Canonical from here on: Explorer, the command line and a drop do not agree on
        // separators, and the folder arrows compare against a listing.
        let Ok(path) = std::path::absolute(path) else { return };
        if !path.is_file() {
            return;
        }
        if self.export.borrow().is_some() {
            *self.waiting.borrow_mut() = Some(path);
            return;
        }
        // A range picked against the previous video means nothing against this one.
        self.trim.set(None);
        self.set_screen(Screen::Media);
        self.length.set(0.0);
        self.show_picture(false);

        let title = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        self.set_window_title(&format!("{title} — Iris"));
        *self.title.borrow_mut() = title;
        self.settings.borrow_mut().last_folder = path.parent().map(|p| p.to_string_lossy().into_owned());
        *self.path.borrow_mut() = Some(path);

        self.start(0.0);
        engine::warm_up_graphics();
        self.list_folder(false);
        self.redraw(LAYOUT);
        self.show_chrome();
        mark!("file handed to the engine");
    }

    /// Plays the open file from a position in milliseconds.
    fn start(&self, from: f64) {
        let Some(path) = self.path.borrow().clone() else { return };
        self.generation.set(self.generation.get() + 1);
        self.wanted.set(true);
        self.set_playing(false);
        self.started.set(false);
        self.ended.set(false);
        self.stepped.set(None);
        self.clock.set(Clock { at: from, since: Instant::now(), seeking: None });
        self.engine.send(Command::Open {
            path,
            surface: self.host.0 as isize,
            generation: self.generation.get(),
            start: from,
        });
        self.redraw(BAR);
    }

    fn set_screen(&self, screen: Screen) {
        self.screen.set(screen);
        self.redraw(LAYOUT | STAGE);
    }

    fn set_window_title(&self, title: &str) {
        let _ = unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(title)) };
    }

    fn show_picture(&self, on: bool) {
        unsafe {
            if on {
                // libvlc has only just made its windows, and the bars either side of the
                // picture belong to one of them, which erases white. Darken them while the
                // whole thing is still hidden.
                let _ = EnumChildWindows(Some(self.host), Some(darken), LPARAM(0));
            }
            let _ = ShowWindow(self.host, if on { SW_SHOWNA } else { SW_HIDE });
        }
    }

    /// Shown instead of a black window when the file cannot be opened or decoded.
    fn fail(&self) {
        self.wanted.set(false);
        self.set_playing(false);
        self.ended.set(false);
        self.length.set(0.0);
        self.trim.set(None);
        self.show_picture(false);
        self.set_window_title("Iris");
        self.set_screen(Screen::Error);
        self.show_chrome();
    }

    pub fn browse(&self) {
        if self.dialog_open.get() {
            return;
        }
        // The dialog is up for seconds; the driver is loaded behind it.
        engine::warm_up_graphics();
        let folder = self.settings.borrow().last_folder.clone();
        if let Some(path) = self.modal(|| files::pick_video(self.hwnd, folder.as_deref())) {
            self.open(&path);
        }
    }

    // ---------- The folder the file is in ----------

    /// Lists the folder of the open file, on a worker: a slow or network drive must not
    /// hold up playback. A folder already known is not read again unless asked to.
    fn list_folder(&self, again: bool) {
        let path = self.path.borrow();
        let Some((file, folder)) = path.as_deref().and_then(|p| Some((p, p.parent()?))) else { return };
        if !again && self.folder.borrow().is(folder) {
            self.folder_index.set(self.folder.borrow().index_of(file));
            return self.redraw(LAYOUT);
        }
        self.folder_index.set(None);
        let (folder, post) = (folder.to_path_buf(), self.poster());
        std::thread::spawn(move || {
            let listing = Folder::scan(folder);
            mark!("folder listed: {} media files", listing.files.len());
            post(WM_FOLDER, Box::into_raw(Box::new(listing)) as isize);
        });
    }

    fn on_folder(&self, listing: Folder) {
        let path = self.path.borrow();
        // Another file may have been opened while this was being read.
        let Some(file) = path.as_deref().filter(|p| p.parent().is_some_and(|f| listing.is(f))) else { return };
        self.folder_index.set(listing.index_of(file));
        *self.folder.borrow_mut() = listing;
        self.redraw(LAYOUT);
    }

    /// The file `delta` places away, if there is one.
    pub fn neighbour(&self, delta: isize) -> Option<PathBuf> {
        let index = self.folder_index.get()?.checked_add_signed(delta)?;
        self.folder.borrow().files.get(index).cloned()
    }

    pub fn step_folder(&self, delta: isize) {
        if self.trim.get().is_some() || self.export.borrow().is_some() || self.path.borrow().is_none() {
            return;
        }
        match self.neighbour(delta) {
            Some(file) if file.is_file() => self.open(&file),
            // Nothing there, or the file has gone since. Look again, so a deleted or a new
            // file cannot wedge the arrows.
            _ => {
                let path = self.path.borrow().clone();
                let Some(folder) = path.as_deref().and_then(Path::parent) else { return };
                let listing = Folder::scan(folder.to_path_buf());
                let next = path.as_deref().and_then(|p| listing.neighbour(p, delta).cloned());
                self.on_folder(listing);
                if let Some(next) = next {
                    self.open(&next);
                }
            }
        }
    }
}

unsafe extern "system" fn darken(child: HWND, _: LPARAM) -> BOOL {
    // The same brush the host's own class uses, which lives as long as the process.
    let brush = GetClassLongPtrW(app().host, GCLP_HBRBACKGROUND);
    SetClassLongPtrW(child, GCLP_HBRBACKGROUND, brush as isize);
    true.into()
}

// ----------------------------------------------------------------------
//  Transport
// ----------------------------------------------------------------------

impl Player {
    /// Where playback is, in milliseconds.
    pub fn position(&self) -> f64 {
        if self.ended.get() {
            return self.length.get();
        }
        let clock = self.clock.get();
        let at = self.stepped.get().unwrap_or_else(|| {
            let running = self.playing.get().then(|| clock.since.elapsed().as_secs_f64() * 1000.0);
            // Never far past the last report: playback may have stalled on a slow disk.
            clock.at + running.map_or(0.0, |ms| ms.min(1000.0) * self.rate.get())
        });
        match self.length.get() {
            length if length > 0.0 => at.clamp(0.0, length),
            _ => at.max(0.0),
        }
    }

    pub fn is_seekable(&self) -> bool {
        self.screen.get() == Screen::Media && self.length.get() > 0.0
    }

    pub fn toggle_play(&self) {
        if self.screen.get() != Screen::Media {
            return self.browse();
        }
        if self.ended.get() {
            self.start(0.0);
            return self.flash_icon(&icons::PLAY);
        }
        let play = !self.wanted.get();
        self.set_wanted(play);
        self.flash_icon(if play { &icons::PLAY } else { &icons::PAUSE });
    }

    /// Runs or pauses. Before the file has started there is nothing to pause yet; the
    /// wish is carried out as soon as there is.
    pub fn set_wanted(&self, play: bool) {
        self.wanted.set(play);
        if self.started.get() {
            self.engine.send(Command::Pause(!play));
        }
        self.redraw(BAR);
    }

    pub fn nudge(&self, delta: f64) {
        if !self.is_seekable() {
            return;
        }
        // Past the end there is nowhere further to go.
        if !(self.ended.get() && delta > 0.0) {
            self.seek(self.position() + delta);
        }
        let sign = if delta > 0.0 { "+" } else { "-" };
        self.flash_text(&tf(Key::OsdSkip, &[&format!("{sign}{}", (delta / 1000.0).abs())]));
    }

    pub fn seek_to_fraction(&self, fraction: f64) {
        self.seek(fraction * self.length.get());
    }

    /// Every seek goes through here: the bar, the skip buttons, the number keys and the
    /// trim handles.
    pub fn seek(&self, to: f64) {
        if !self.is_seekable() {
            return;
        }
        let to = to.clamp(0.0, (self.length.get() - END_MARGIN).max(0.0));
        if self.ended.get() {
            return self.start(to);
        }
        let now = Instant::now();
        let from = self.position();
        self.stepped.set(None);
        self.clock.set(Clock { at: to, since: now, seeking: Some((from, now)) });
        self.engine.send(Command::Seek(to as i64));
        self.redraw(TIME);
    }

    /// One frame on, paused. Forwards only: libvlc has no reverse step, and a seek is no
    /// stand-in for one, because it does not reliably repaint a paused picture.
    pub fn step_frame(&self) {
        if self.is_seekable() && !self.ended.get() && self.started.get() {
            self.wanted.set(false);
            self.engine.send(Command::NextFrame);
            self.redraw(BAR);
        }
    }

    pub fn copy_frame(&self) {
        if self.screen.get() != Screen::Media {
            return;
        }
        // libvlc only writes snapshots to files. Its event says when this one is there.
        self.snapshots.set(self.snapshots.get() + 1);
        self.engine.send(Command::Snapshot(self.snapshots.get()));
    }

    pub fn apply_volume(&self, volume: i32, muted: bool, flash: bool) {
        let volume = volume.clamp(0, MAX_VOLUME);
        {
            let mut s = self.settings.borrow_mut();
            s.volume = volume;
            s.muted = muted;
        }
        self.engine.send(Command::Volume { percent: volume, muted });
        self.redraw(BAR);
        if flash {
            self.flash_text(&if muted { t(Key::OsdMuted).into() } else { format!("{volume}%") });
        }
    }

    pub fn step_volume(&self, delta: i32) {
        let volume = self.settings.borrow().volume;
        self.apply_volume(volume + delta, false, true);
    }

    pub fn toggle_mute(&self) {
        let (volume, muted) = {
            let s = self.settings.borrow();
            (s.volume, s.muted)
        };
        self.apply_volume(volume, !muted, true);
    }

    /// The button wraps round because it only moves one way. The shortcuts stop at the
    /// ends, where jumping from 2× to 0.5× would be a nasty surprise.
    pub fn step_rate(&self, delta: isize, wrap: bool) {
        let index = RATES.iter().position(|r| *r == self.rate.get()).unwrap_or(2) as isize + delta;
        let count = RATES.len() as isize;
        let index = if wrap { index.rem_euclid(count) } else { index.clamp(0, count - 1) };
        self.apply_rate(RATES[index as usize]);
    }

    pub fn apply_rate(&self, rate: f64) {
        // The clock runs at the old speed up to now.
        let at = self.position();
        self.clock.set(Clock { at, since: Instant::now(), ..self.clock.get() });
        self.rate.set(rate);
        self.engine.send(Command::Rate(rate as f32));
        self.redraw(LAYOUT);
        self.flash_text(&loc::speed(rate));
    }

    pub fn set_end_action(&self, action: EndAction) {
        {
            let mut s = self.settings.borrow_mut();
            s.when_file_ends = action;
            s.save();
        }
        // Already sitting at the end: act on the new choice now, instead of making the
        // user seek back and wait for the end to come round again.
        if self.ended.get() {
            self.follow_end();
        }
    }

    pub fn cycle_end_action(&self) {
        let next = match self.settings.borrow().when_file_ends {
            EndAction::Stop => EndAction::Repeat,
            EndAction::Repeat => EndAction::PlayNext,
            EndAction::PlayNext => EndAction::Stop,
        };
        self.flash_text(t(dialog::end_action_name(next)));
        self.set_end_action(next);
    }

    fn follow_end(&self) {
        // Never while a clip is being marked or written: another file would throw the
        // range away, and looping would fight the export.
        if self.trim.get().is_some() || self.export.borrow().is_some() {
            return;
        }
        match self.settings.borrow().when_file_ends {
            EndAction::Stop => {}
            EndAction::Repeat => self.start(0.0),
            // Stops on the last file rather than going round to the first, which would
            // look as if it never ended.
            EndAction::PlayNext => {
                if self.neighbour(1).is_some() {
                    let _ = unsafe { PostMessageW(Some(self.hwnd), WM_NEXT_FILE, WPARAM(0), LPARAM(0)) };
                }
            }
        }
    }

    // ---------- What the engine reports ----------

    fn on_event(&self, event: Event, generation: u32, value: f64) {
        match event {
            Event::Unavailable => {
                self.fail();
                return self.modal(|| message_box(self.hwnd, t(Key::ErrorEngineStart), true));
            }
            Event::Snapshot => {
                let post = self.poster();
                if value > 0.0 {
                    std::thread::spawn(move || post(WM_COPIED, frame::copy(&frame::file(value as u32)) as isize));
                } else {
                    post(WM_COPIED, 0);
                }
                return;
            }
            // Left over from the file before this one.
            _ if generation != self.generation.get() || self.screen.get() != Screen::Media => return,
            _ => {}
        }
        match event {
            Event::Playing => {
                self.set_playing(true);
                self.stepped.set(None);
                if !self.started.replace(true) {
                    // libvlc ignores all of these until the file is actually running.
                    let (percent, muted) = {
                        let s = self.settings.borrow();
                        (s.volume, s.muted)
                    };
                    self.engine.send(Command::Volume { percent, muted });
                    if self.rate.get() != 1.0 {
                        self.engine.send(Command::Rate(self.rate.get() as f32));
                    }
                    if !self.wanted.get() {
                        self.engine.send(Command::Pause(true));
                    }
                }
            }
            Event::Paused => self.set_playing(false),
            Event::Length => {
                self.length.set(value.max(0.0));
                self.redraw(LAYOUT);
            }
            Event::Time => self.on_time(value),
            Event::Picture => {
                self.show_picture(true);
                mark!("first video frame");
            }
            Event::Stepped => {
                let from = self.stepped.get().unwrap_or_else(|| self.position());
                self.stepped.set(Some(from + value / 1000.0));
                self.show_chrome();
                self.redraw(TIME);
            }
            Event::Failed => self.fail(),
            Event::Ended => self.on_ended(),
            Event::Unavailable | Event::Snapshot => {}
        }
    }

    fn on_time(&self, at: f64) {
        let mut clock = self.clock.get();
        if let Some((from, when)) = clock.seeking {
            // Closer to where we were than to where we are going: sent before the seek.
            let stale = (at - from).abs() < (at - self.position()).abs();
            if stale && when.elapsed() < Duration::from_millis(600) {
                return;
            }
        }
        if self.stepped.get().is_none() {
            clock = Clock { at, since: Instant::now(), seeking: None };
            self.clock.set(clock);
            self.tick();
        }
    }

    fn on_ended(&self) {
        // libvlc does not always call a file it can make no sense of an error. A damaged
        // MP4 opens happily, has no duration, and is simply over.
        if self.length.get() <= 0.0 && self.clock.get().at <= 0.0 {
            return self.fail();
        }
        mark!("end reached");
        if self.length.get() <= 0.0 {
            self.length.set(self.clock.get().at);
        }
        self.set_playing(false);
        self.wanted.set(false);
        self.ended.set(true);
        self.redraw(BAR);
        self.show_chrome();
        self.follow_end();
    }

    fn set_playing(&self, playing: bool) {
        let at = self.position();
        if self.playing.replace(playing) == playing {
            return;
        }
        self.clock.set(Clock { at, since: Instant::now(), ..self.clock.get() });
        // Hold the display awake only while frames are actually moving.
        let awake = if playing { ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { Default::default() };
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | awake) };
        self.tick();
    }

    /// Walks the timeline forward, then sleeps until it next has something new to show:
    /// the bar has grown by a pixel, or the clock turns over. In a long film that is once
    /// a second, and nothing at all while the controls are hidden.
    pub fn tick(&self) {
        let at = self.position();
        let mut wait = f64::MAX;
        if let Some(range) = self.trim.get().filter(|_| self.playing.get() && !self.is_dragging()) {
            // Loop the selection, so what is seen and heard is the clip about to be saved.
            if at >= range.end {
                self.seek(range.start);
            } else {
                wait = range.end - at;
            }
        }
        if self.view.is_chrome_up() {
            self.redraw(TIME);
            let pixel = self.length.get() / (self.size.get().0 * self.scale.get()).max(1.0) as f64;
            wait = wait.min(1000.0 - at % 1000.0).min(pixel.max(1.0));
        }
        unsafe {
            if self.playing.get() && wait < f64::MAX {
                let wait = (wait / self.rate.get()).clamp(15.0, 1000.0);
                SetTimer(Some(self.hwnd), TIMER_TICK, wait.ceil() as u32, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_TICK);
            }
        }
    }
}

/// The end action has decided to move on. Posted rather than done on the spot, so the
/// settings dialog that may have asked for it is not kept waiting.
const WM_NEXT_FILE: u32 = WM_APP + 10;

// ----------------------------------------------------------------------
//  Messages
// ----------------------------------------------------------------------

/// Never paints and has nothing to decide; the class brush keeps it dark.
unsafe extern "system" fn host_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, message, wparam, lparam)
}

unsafe extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(player) = APP.get() else { return DefWindowProcW(hwnd, message, wparam, lparam) };
    let point = || window::mouse_point(lparam, player.scale.get());
    match message {
        WM_ENGINE => {
            let (event, generation) = Event::unpack(wparam);
            player.on_event(event, generation, lparam.0 as f64);
        }
        WM_FLUSH => player.flush(),
        WM_FRAME => player.on_frame(),
        WM_FOLDER => player.on_folder(*Box::from_raw(lparam.0 as *mut Folder)),
        WM_NEXT_FILE => player.step_folder(1),
        WM_COPIED => {
            player.flash_text(t(if lparam.0 != 0 { Key::OsdSnapshotCopied } else { Key::OsdSnapshotFailed }));
        }
        WM_PROGRESS => player.on_progress(lparam.0 as f64 / 10.0),
        WM_EXPORTED => {
            let outcome = *Box::from_raw(lparam.0 as *mut crate::clip::Outcome);
            if player.closing.get() {
                player.exit();
            }
            player.on_exported(outcome);
        }
        WM_SETTLED => player.on_settled(),
        WM_OFFER => {
            {
                let mut s = player.settings.borrow_mut();
                s.association_prompt_shown = true;
                s.save();
            }
            player.show_dialog(Page::Association);
        }
        WM_TIMER => match wparam.0 {
            TIMER_HIDE => player.hide_chrome(super::draw::FADE_OUT),
            TIMER_TICK => player.tick(),
            TIMER_TIP => player.show_tip(),
            TIMER_EXPORT => player.finish_export(),
            TIMER_CLOSE => player.exit(),
            _ => {}
        },

        WM_PAINT => player.paint(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => player.on_size(wparam.0 as u32, lparam.0 as u16 as i32, (lparam.0 >> 16) as u16 as i32),
        WM_GETMINMAXINFO => {
            let info = &mut *(lparam.0 as *mut MINMAXINFO);
            let scale = player.scale.get();
            info.ptMinTrackSize = POINT { x: (MIN_WIDTH * scale) as i32, y: (MIN_HEIGHT * scale) as i32 };
            if player.is_fullscreen() {
                // "Maximised" means the whole monitor now, not the part beside the taskbar.
                let r = window::monitor(hwnd).rcMonitor;
                let size = POINT { x: r.right - r.left, y: r.bottom - r.top };
                info.ptMaxPosition = POINT { x: 0, y: 0 };
                info.ptMaxSize = size;
                info.ptMaxTrackSize = size;
            }
        }
        WM_DISPLAYCHANGE if player.is_fullscreen() => {
            player.move_to(window::monitor(hwnd).rcMonitor, HWND_TOPMOST);
        }
        WM_DPICHANGED => {
            player.scale.set((wparam.0 & 0xFFFF) as f32 / 96.0);
            player.size.set((0.0, 0.0));
            let r = if player.is_fullscreen() { window::monitor(hwnd).rcMonitor } else { *(lparam.0 as *const RECT) };
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            // The size may not have changed even though the scale has.
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            let kind = if player.maximized.get() { SIZE_MAXIMIZED } else { SIZE_RESTORED };
            player.on_size(kind, client.right, client.bottom);
        }

        WM_MOUSEMOVE => {
            window::track_leave(hwnd);
            let (x, y) = point();
            player.mouse_move(x, y);
        }
        WM_MOUSELEAVE => player.mouse_leave(),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point();
            player.mouse_down(x, y, message == WM_LBUTTONDBLCLK);
        }
        WM_LBUTTONUP => {
            let (x, y) = point();
            player.mouse_up(x, y);
        }
        WM_CAPTURECHANGED => player.drop_capture(),
        WM_MOUSEWHEEL => player.wheel((wparam.0 >> 16) as i16),
        WM_SETCURSOR if lparam.0 as u16 as u32 == HTCLIENT => {
            player.update_cursor();
            return LRESULT(1);
        }
        WM_KEYDOWN if player.key(wparam.0 as u16) => {}

        WM_COPYDATA => {
            let data = &*(lparam.0 as *const COPYDATASTRUCT);
            return LRESULT(player.on_handover(data) as isize);
        }
        WM_ENDSESSION if wparam.0 != 0 => player.save_state(),
        WM_CLOSE => player.close(),
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}
