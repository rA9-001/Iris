//! libvlc, on a thread of its own.
//!
//! The window never calls libvlc. It sends commands here and gets window messages back, so
//! nothing the engine does, a slow disk included, can hold up the interface.

use crate::{bundle, frame, mark};
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed},
        mpsc::{self, Receiver, Sender},
        Mutex, OnceLock,
    },
};
use windows::{
    core::{s, w, HSTRING, PCSTR},
    Win32::{
        Foundation::{HMODULE, HWND, LPARAM, WPARAM},
        Graphics::{Direct3D::*, Direct3D11::*},
        System::LibraryLoader::{
            GetProcAddress, LoadLibraryExW, LoadLibraryW, LOAD_WITH_ALTERED_SEARCH_PATH,
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
};

/// Posted to the window: `wParam` is an [`Event`] with the file's generation above it,
/// `lParam` its value.
pub const WM_ENGINE: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Event {
    /// libvlc could not be started at all.
    Unavailable,
    Playing,
    Paused,
    /// The file ran to its end, or never had anything to play: see `Player::on_ended`.
    Ended,
    Failed,
    /// Position in milliseconds.
    Time,
    /// Duration in milliseconds.
    Length,
    /// A video output exists, so there is a picture to uncover.
    Picture,
    /// Stepped one frame; the value is its length in microseconds.
    Stepped,
    /// The current frame is on disk (1) or could not be written (0).
    Snapshot,
}

impl Event {
    pub fn unpack(wparam: WPARAM) -> (Self, u32) {
        const ALL: [Event; 10] = [
            Event::Unavailable,
            Event::Playing,
            Event::Paused,
            Event::Ended,
            Event::Failed,
            Event::Time,
            Event::Length,
            Event::Picture,
            Event::Stepped,
            Event::Snapshot,
        ];
        (ALL[(wparam.0 & 0xFF).min(ALL.len() - 1)], (wparam.0 >> 8) as u32)
    }
}

pub enum Command {
    /// Play a file into a window, from a position in milliseconds.
    Open { path: PathBuf, surface: isize, generation: u32, start: f64 },
    Pause(bool),
    Seek(i64),
    Volume { percent: i32, muted: bool },
    Rate(f32),
    NextFrame,
    /// Saves the picture as [`frame::file`] of this number.
    Snapshot(u32),
}

/// The window events go to, and the file they are about. Read from libvlc's own threads.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static GENERATION: AtomicU32 = AtomicU32::new(0);

fn post(event: Event, value: isize) {
    let window = HWND(WINDOW.load(Relaxed) as *mut c_void);
    let packed = event as usize | (GENERATION.load(Relaxed) as usize) << 8;
    let _ = unsafe { PostMessageW(Some(window), WM_ENGINE, WPARAM(packed), LPARAM(value)) };
}

pub struct Engine {
    commands: Sender<Command>,
}

impl Engine {
    /// Starts building the engine at once, so it overlaps with creating the window.
    pub fn start() -> Self {
        let (commands, receiver) = mpsc::channel();
        std::thread::spawn(move || run(receiver));
        Self { commands }
    }

    pub fn attach(&self, window: HWND) {
        WINDOW.store(window.0 as isize, Relaxed);
    }

    pub fn send(&self, command: Command) {
        // Fails only when the engine could not start, which has been reported by then.
        let _ = self.commands.send(command);
    }
}

// ----------------------------------------------------------------------
//  The graphics driver
// ----------------------------------------------------------------------

/// Kept until libvlc has a device of its own, so the driver stays loaded in between.
static WARM_DEVICE: Mutex<Option<ID3D11Device>> = Mutex::new(None);

/// Loads the graphics driver ahead of time. It is the longest single step before the first
/// picture, and libvlc only gets to it after opening and probing the file.
pub fn warm_up_graphics() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(|| unsafe {
        type CreateDevice = unsafe extern "system" fn(
            *mut c_void,
            D3D_DRIVER_TYPE,
            HMODULE,
            D3D11_CREATE_DEVICE_FLAG,
            *const D3D_FEATURE_LEVEL,
            u32,
            u32,
            *mut Option<ID3D11Device>,
            *mut D3D_FEATURE_LEVEL,
            *mut c_void,
        ) -> windows::core::HRESULT;

        let Ok(d3d11) = LoadLibraryW(w!("d3d11.dll")) else { return };
        let Some(create) = GetProcAddress(d3d11, s!("D3D11CreateDevice")) else { return };
        let create: CreateDevice = std::mem::transmute(create);
        // Held for the whole creation, so releasing waits for it instead of missing it.
        let mut slot = WARM_DEVICE.lock().unwrap();
        // The same request libvlc makes, so the same parts of the driver are ready for it.
        let _ = create(
            null_mut(),
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            std::ptr::null(),
            0,
            D3D11_SDK_VERSION,
            &mut *slot,
            null_mut(),
            null_mut(),
        );
        mark!("graphics driver ready (worker)");
    });
}

// ----------------------------------------------------------------------
//  libvlc
// ----------------------------------------------------------------------

type Handle = *mut c_void;
type EventCallback = unsafe extern "C" fn(*const VlcEvent, *mut c_void);

/// The parts of `libvlc_event_t` that are read here.
#[repr(C)]
struct VlcEvent {
    kind: c_int,
    object: Handle,
    /// A union in C; every member used is an integer.
    value: i64,
}

mod vlc_event {
    pub const PLAYING: i32 = 0x104;
    pub const PAUSED: i32 = 0x105;
    pub const END_REACHED: i32 = 0x109;
    pub const ENCOUNTERED_ERROR: i32 = 0x10A;
    pub const TIME_CHANGED: i32 = 0x10B;
    pub const SNAPSHOT_TAKEN: i32 = 0x110;
    pub const LENGTH_CHANGED: i32 = 0x111;
    pub const VOUT: i32 = 0x112;
    pub const ALL: [i32; 8] =
        [PLAYING, PAUSED, END_REACHED, ENCOUNTERED_ERROR, TIME_CHANGED, SNAPSHOT_TAKEN, LENGTH_CHANGED, VOUT];
}

macro_rules! libvlc {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The functions Iris uses, looked up in libvlc.dll.
        struct Vlc { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?),* }

        impl Vlc {
            unsafe fn load(library: HMODULE) -> Option<Self> {
                Some(Self { $($name: {
                    let name = concat!("libvlc_", stringify!($name), "\0");
                    // The signatures are the ones in libvlc 3's public headers.
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(
                        GetProcAddress(library, PCSTR(name.as_ptr()))?)
                }),* })
            }
        }
    };
}

libvlc! {
    new(c_int, *const *const c_char) -> Handle;
    set_user_agent(Handle, *const c_char, *const c_char);
    media_new_path(Handle, *const c_char) -> Handle;
    media_add_option(Handle, *const c_char);
    media_release(Handle);
    media_player_new(Handle) -> Handle;
    media_player_set_media(Handle, Handle);
    media_player_set_hwnd(Handle, *mut c_void);
    media_player_event_manager(Handle) -> Handle;
    event_attach(Handle, c_int, EventCallback, *mut c_void) -> c_int;
    media_player_play(Handle) -> c_int;
    media_player_set_pause(Handle, c_int);
    media_player_is_playing(Handle) -> c_int;
    media_player_set_time(Handle, i64);
    media_player_set_rate(Handle, f32) -> c_int;
    media_player_get_rate(Handle) -> f32;
    media_player_get_fps(Handle) -> f32;
    media_player_next_frame(Handle);
    audio_set_volume(Handle, c_int) -> c_int;
    audio_get_volume(Handle) -> c_int;
    audio_set_mute(Handle, c_int);
    video_set_key_input(Handle, u32);
    video_set_mouse_input(Handle, u32);
    video_take_snapshot(Handle, u32, *const c_char, u32, u32) -> c_int;
}

/// The folder libvlc.dll lives in: unpacked from the exe, or next to one that carries none.
fn folder() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        bundle::folder().unwrap_or_else(|| {
            let exe = std::env::current_exe().unwrap_or_default();
            exe.parent().unwrap_or(Path::new("")).join(r"libvlc\win-x64")
        })
    })
}

/// Loads libvlc and creates its instance.
///
/// libvlc describes its 300-odd plugin DLLs to itself by loading every one of them, which
/// takes most of a second, and many seconds when a virus scanner sees them for the first
/// time. With `plugins.dat`, a cache of those descriptions, it reads one file instead and
/// only ever loads the plugins a video needs. The cache is written at build time, and here
/// if it is missing.
fn load(rebuild_cache: bool) -> Option<(&'static Vlc, Handle)> {
    static VLC: OnceLock<Option<Vlc>> = OnceLock::new();
    let folder = folder();
    let vlc = VLC
        .get_or_init(|| unsafe {
            let open = |name: &str| {
                LoadLibraryExW(&HSTRING::from(folder.join(name).as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
            };
            open("libvlccore.dll").ok()?;
            Vlc::load(open("libvlc.dll").ok()?)
        })
        .as_ref()?;

    let create = |cache: &CStr| {
        let options = [
            c"--quiet",
            c"--no-video-title-show",
            c"--no-osd",
            c"--no-snapshot-preview",
            c"--no-stats",
            c"--file-caching=500",
            cache,
        ]
        .map(CStr::as_ptr);
        let instance = unsafe { (vlc.new)(options.len() as c_int, options.as_ptr()) };
        (!instance.is_null()).then_some((vlc, instance))
    };
    let cached = !rebuild_cache && folder.join(r"plugins\plugins.dat").exists();
    cached.then(|| create(c"--no-plugins-scan")).flatten().or_else(|| create(c"--reset-plugins-cache"))
}

/// `Iris.exe --build-cache`: writes the plugin cache, for the build script.
pub fn build_cache() -> bool {
    load(true).is_some() && folder().join(r"plugins\plugins.dat").exists()
}

fn run(commands: Receiver<Command>) {
    let Some((vlc, instance)) = load(false) else {
        // Said only when somebody wants to play something: until then nothing is missing.
        if commands.recv().is_ok() {
            post(Event::Unavailable, 0);
        }
        return;
    };
    mark!("LibVLC ready (worker)");

    let player = unsafe {
        // The name Windows shows in the volume mixer.
        (vlc.set_user_agent)(instance, c"Iris".as_ptr(), c"Iris".as_ptr());
        let player = (vlc.media_player_new)(instance);
        (vlc.video_set_key_input)(player, 0);
        (vlc.video_set_mouse_input)(player, 0);
        let events = (vlc.media_player_event_manager)(player);
        for kind in vlc_event::ALL {
            (vlc.event_attach)(events, kind, on_event, null_mut());
        }
        player
    };

    let mut waiting = None;
    while let Some(command) = waiting.take().or_else(|| commands.recv().ok()) {
        // Dragging a handle asks for a new position with every pixel. Only the last of a
        // run of seeks is worth decoding.
        let command = match command {
            Command::Seek(mut to) => {
                while let Ok(next) = commands.try_recv() {
                    match next {
                        Command::Seek(later) => to = later,
                        other => {
                            waiting = Some(other);
                            break;
                        }
                    }
                }
                Command::Seek(to)
            }
            other => other,
        };
        unsafe { execute(vlc, instance, player, command) };
    }
}

unsafe fn execute(vlc: &Vlc, instance: Handle, player: Handle, command: Command) {
    match command {
        Command::Open { path, surface, generation, start } => {
            let Ok(path) = CString::new(path.to_string_lossy().as_bytes()) else {
                GENERATION.store(generation, Relaxed);
                return post(Event::Failed, 0);
            };
            let media = (vlc.media_new_path)(instance, path.as_ptr());
            if start > 0.0 {
                let option = CString::new(format!(":start-time={:.3}", start / 1000.0)).unwrap_or_default();
                (vlc.media_add_option)(media, option.as_ptr());
            }
            (vlc.media_player_set_hwnd)(player, surface as *mut c_void);
            // Joins the previous file's threads, so anything still to come from it has been
            // posted under its own generation before the number changes.
            (vlc.media_player_set_media)(player, media);
            (vlc.media_release)(media);
            GENERATION.store(generation, Relaxed);
            if (vlc.media_player_play)(player) != 0 {
                post(Event::Failed, 0);
            }
            mark!("play() returned");
        }
        Command::Pause(pause) => (vlc.media_player_set_pause)(player, pause as c_int),
        Command::Seek(to) => (vlc.media_player_set_time)(player, to),
        Command::Volume { percent, muted } => {
            (vlc.audio_set_mute)(player, muted as c_int);
            (vlc.audio_set_volume)(player, if muted { 0 } else { percent });
            mark!("volume {percent} -> libvlc reports {}", (vlc.audio_get_volume)(player));
        }
        Command::Rate(rate) => {
            (vlc.media_player_set_rate)(player, rate);
            mark!("rate {rate} -> libvlc reports {}", (vlc.media_player_get_rate)(player));
        }
        Command::NextFrame => {
            // An explicit pause, not a toggle: a toggle while paused would start playing.
            if (vlc.media_player_is_playing)(player) != 0 {
                (vlc.media_player_set_pause)(player, 1);
            }
            (vlc.media_player_next_frame)(player);
            let fps = (vlc.media_player_get_fps)(player);
            // libvlc does not move its clock when it steps, so the window keeps count.
            post(Event::Stepped, if fps > 1.0 { (1_000_000.0 / fps as f64) as isize } else { 40_000 });
        }
        Command::Snapshot(number) => {
            let path = CString::new(frame::file(number).to_string_lossy().as_bytes()).unwrap_or_default();
            // Zero by zero keeps the video's own size. Success arrives as an event.
            if (vlc.video_take_snapshot)(player, 0, path.as_ptr(), 0, 0) != 0 {
                post(Event::Snapshot, 0);
            }
        }
    }
}

/// Runs on libvlc's threads, where calling back into the player can deadlock. It posts.
unsafe extern "C" fn on_event(event: *const VlcEvent, _: *mut c_void) {
    let event = &*event;
    match event.kind {
        vlc_event::PLAYING => post(Event::Playing, 0),
        vlc_event::PAUSED => post(Event::Paused, 0),
        vlc_event::END_REACHED => post(Event::Ended, 0),
        vlc_event::ENCOUNTERED_ERROR => post(Event::Failed, 0),
        vlc_event::TIME_CHANGED => post(Event::Time, event.value as isize),
        vlc_event::LENGTH_CHANGED => post(Event::Length, event.value as isize),
        vlc_event::SNAPSHOT_TAKEN => {
            // The value is the name of the file. Its number says which one is there.
            let file = CStr::from_ptr(event.value as *const c_char).to_string_lossy();
            post(Event::Snapshot, frame::number(&file).unwrap_or(0) as isize);
        }
        // The value is a C int here, so only its low half is meaningful.
        vlc_event::VOUT if event.value as i32 > 0 => {
            post(Event::Picture, 0);
            // libvlc has its own device now. Letting go can block, and this is its thread.
            std::thread::spawn(|| drop(WARM_DEVICE.lock().map(|mut d| d.take())));
        }
        _ => {}
    }
}
