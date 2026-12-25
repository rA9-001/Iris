//! The two dialogs: settings, and setting Iris up with Windows.
//!
//! A dialog is a list of rows laid out from top to bottom. Its content is rebuilt from
//! scratch after every click, so switching the language or finishing a step needs no
//! special handling: the next build simply says something else.

use super::{
    player::{app, message_box},
    widgets::*,
    window,
};
use crate::{
    associations::{self, Holder},
    gfx::*,
    icons,
    loc::{self, t, tf, Key, Language},
    media,
    settings::{self, EndAction},
    text::{Family::*, Fit, Style, Text, NORMAL, SEMIBOLD},
};
use std::cell::{Cell, RefCell};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::WM_MOUSELEAVE,
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

const WIDTH: f32 = 512.0;
const MARGIN: f32 = 30.0;
const INNER: f32 = WIDTH - 2.0 * MARGIN;
const BODY: Style = Style::new(Text, 13.0, NORMAL);
const NOTE: Style = Style::new(Text, 12.5, NORMAL);
const SECTION: Style = Style::new(Text, 13.5, SEMIBOLD);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Settings,
    Association,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Speak(Language),
    AtEnd(EndAction),
    ManageIntegration,
    SetUp,
    Claim,
    ChooseDefaults,
    Remove,
    Close,
}

enum Item {
    Text { text: Text, x: f32, y: f32, color: Color },
    Logo(Rect),
    Sliders(Rect),
    Tray(Rect),
    Segment { r: Rect, label: &'static str, on: bool, action: Action },
    Pill { r: Rect, kind: Pill, label: &'static str, action: Action },
    Rule(f32),
    PathBox(Rect),
}

/// Lays rows out from the top, remembering how far down it has got.
struct Builder {
    items: Vec<Item>,
    y: f32,
    scale: f32,
}

impl Builder {
    fn new(scale: f32) -> Self {
        Self { items: Vec::new(), y: 28.0, scale }
    }

    fn paragraph(&mut self, gap: f32, text: &str, style: Style, line: f32, width: f32, color: Color) {
        self.y += gap;
        let text = Text::new(text, style, self.scale, width, Fit::Wrap(line));
        let height = text.height;
        self.items.push(Item::Text { text, x: MARGIN, y: self.y, color });
        self.y += height;
    }

    fn heading(&mut self, text: &str, sliders: bool) {
        let r = Rect::new(MARGIN, self.y, 30.0, 30.0);
        self.items.push(if sliders { Item::Sliders(r) } else { Item::Logo(r) });
        let text = Text::line(text, HEADING, self.scale);
        let y = r.cy() - text.height / 2.0;
        self.items.push(Item::Text { text, x: r.right() + 13.0, y, color: TEXT_PRIMARY });
        self.y = r.bottom();
    }

    /// One choice out of a few, as a row of adjoining buttons in a tray.
    fn segments(&mut self, gap: f32, options: &[(&'static str, bool, Action)]) {
        self.y += gap;
        let mut x = MARGIN + 4.0;
        let mut row = Vec::new();
        for &(label, on, action) in options {
            // Measured in the bold it has when chosen, so choosing never moves the others.
            let text = Text::line(label, Style { weight: SEMIBOLD, ..BODY }, self.scale);
            let r = Rect::new(x, self.y + 4.0, (text.width + 34.0).ceil(), 36.0);
            x = r.right();
            row.push(Item::Segment { r, label, on, action });
        }
        self.items.push(Item::Tray(Rect::new(MARGIN, self.y, x + 4.0 - MARGIN, 44.0)));
        self.items.append(&mut row);
        self.y += 44.0;
    }

    /// A pill with its right edge at `right`. Returns its left edge.
    fn pill(&mut self, right: f32, y: f32, kind: Pill, label: Key, action: Action) -> f32 {
        let (w, h) = kind.size(t(label), self.scale);
        self.items.push(Item::Pill { r: Rect::new(right - w, y, w, h), kind, label: t(label), action });
        right - w
    }

    fn languages(&mut self, gap: f32) {
        let now = loc::language();
        self.segments(
            gap,
            &[
                ("English", now == Language::English, Action::Speak(Language::English)),
                ("Deutsch", now == Language::German, Action::Speak(Language::German)),
            ],
        );
    }

    fn settings(&mut self, at_end: EndAction) {
        self.heading(t(Key::SettingsTitle), true);

        self.paragraph(24.0, t(Key::SettingsLanguage), SECTION, 18.0, INNER, TEXT_PRIMARY);
        self.languages(10.0);
        self.paragraph(3.0, t(Key::SettingsLanguageNote), NOTE, 18.0, INNER, TEXT_TERTIARY);

        self.paragraph(22.0, t(Key::SettingsWhenFileEnds), SECTION, 18.0, INNER, TEXT_PRIMARY);
        self.segments(
            10.0,
            &[EndAction::Stop, EndAction::Repeat, EndAction::PlayNext]
                .map(|a| (t(end_action_name(a)), a == at_end, Action::AtEnd(a))),
        );
        self.paragraph(3.0, t(Key::SettingsWhenFileEndsNote), NOTE, 18.0, INNER, TEXT_TERTIARY);

        self.y += 22.0;
        self.items.push(Item::Rule(self.y));
        self.y += 21.0;
        let top = self.y;
        let (manage, height) = Pill::Ghost.size(t(Key::SettingsIntegrationButton), self.scale);
        let beside = INNER - manage - 16.0;
        self.paragraph(0.0, t(Key::SettingsIntegration), SECTION, 18.0, beside, TEXT_PRIMARY);
        self.paragraph(3.0, t(Key::SettingsIntegrationNote), NOTE, 18.0, beside, TEXT_TERTIARY);
        let y = (top + self.y - height) / 2.0;
        self.pill(WIDTH - MARGIN, y, Pill::Ghost, Key::SettingsIntegrationButton, Action::ManageIntegration);

        self.y += 26.0;
        self.pill(WIDTH - MARGIN, self.y, Pill::Primary, Key::SettingsClose, Action::Close);
        self.y += Pill::Primary.size("X", self.scale).1;
    }

    fn association(&mut self) {
        let mut primary = None;
        let registered = associations::is_registered();
        if registered {
            let survey = associations::survey();
            let mine = survey.iter().filter(|s| s.1 == Holder::Iris).count();
            let claimable: Vec<_> = survey.iter().filter(|s| s.1.claimable()).map(|s| s.0.extension).collect();
            let taken: Vec<_> = survey
                .iter()
                .filter_map(|(kind, holder)| match holder {
                    Holder::App(name) => Some((kind.extension, name.as_str())),
                    _ => None,
                })
                .collect();

            self.heading(t(Key::AssocReadyHeading), false);
            let body = if mine == 0 {
                t(Key::AssocReadyBodyNone).to_string()
            } else {
                tf(Key::AssocReadyBody, &[&mine.to_string(), &survey.len().to_string()])
            };
            self.paragraph(18.0, &body, BODY, 20.0, INNER, TEXT_SECONDARY);

            let one = |n: usize, one: Key, many: Key| if n == 1 { one } else { many };
            let note = if !claimable.is_empty() {
                primary = Some((Key::AssocMakeDefault, Action::Claim));
                let key = one(claimable.len(), Key::AssocUnassignedOne, Key::AssocUnassignedMany);
                tf(key, &[&some_of(&claimable)])
            } else if let Some(&(_, holder)) = taken.first() {
                primary = Some((Key::AssocChooseDefaults, Action::ChooseDefaults));
                let key = one(taken.len(), Key::AssocTakenOne, Key::AssocTakenMany);
                let holder = if taken.iter().all(|t| t.1 == holder) { holder } else { t(Key::AssocAnotherApp) };
                tf(key, &[&some_of(&taken.iter().map(|t| t.0).collect::<Vec<_>>()), holder])
            } else {
                t(Key::AssocAllSet).to_string()
            };
            self.paragraph(12.0, &note, NOTE, 20.0, INNER, TEXT_TERTIARY);
        } else {
            self.heading(t(Key::AssocOfferHeading), false);
            // The one moment a German speaker is sure to be looking at an English window,
            // so the label names both languages and comes before the explanation.
            self.paragraph(20.0, "Language  ·  Sprache", Style { size: 11.5, ..BODY }, 16.0, INNER, TEXT_TERTIARY);
            self.languages(7.0);
            let counts = [media::count(true).to_string(), media::count(false).to_string()];
            let body = tf(Key::AssocOfferBody, &[&counts[0], &counts[1]]);
            self.paragraph(18.0, &body, BODY, 20.0, INNER, TEXT_SECONDARY);
            self.paragraph(12.0, t(Key::AssocOfferNote), NOTE, 20.0, INNER, TEXT_TERTIARY);

            self.y += 16.0;
            let r = Rect::new(MARGIN, self.y, INNER, 33.0);
            self.items.push(Item::PathBox(r));
            let path = associations::exe_path().display().to_string();
            let text = Text::new(&path, Style::new(Mono, 11.5, NORMAL), self.scale, r.w - 24.0, Fit::Line);
            let y = r.cy() - text.height / 2.0;
            self.items.push(Item::Text { text, x: r.x + 12.0, y, color: TEXT_TERTIARY });
            self.y = r.bottom();
            primary = Some((Key::AssocSetUp, Action::SetUp));
        }

        self.y += 24.0;
        let height = Pill::Primary.size("X", self.scale).1;
        let mut right = WIDTH - MARGIN;
        if let Some((label, action)) = primary {
            right = self.pill(right, self.y, Pill::Primary, label, action) - 10.0;
        }
        let close = if registered { Key::AssocClose } else { Key::AssocNotNow };
        self.pill(right, self.y, Pill::Ghost, close, Action::Close);
        if registered {
            let (w, h) = Pill::Link.size(t(Key::AssocRemove), self.scale);
            let y = self.y + (height - h) / 2.0;
            self.pill(MARGIN + w, y, Pill::Link, Key::AssocRemove, Action::Remove);
        }
        self.y += height;
    }
}

/// Names a few extensions, then counts the rest, so the line never runs long.
fn some_of(extensions: &[&str]) -> String {
    const SHOWN: usize = 3;
    let listed = extensions[..extensions.len().min(SHOWN)].join(", ");
    match extensions.len() {
        n if n > SHOWN => tf(Key::AssocAndMore, &[&listed, &(n - SHOWN).to_string()]),
        _ => listed,
    }
}

pub fn end_action_name(action: EndAction) -> Key {
    match action {
        EndAction::Stop => Key::EndStop,
        EndAction::Repeat => Key::EndRepeat,
        EndAction::PlayNext => Key::EndPlayNext,
    }
}

struct Dialog {
    hwnd: Cell<HWND>,
    page: Page,
    scale: Cell<f32>,
    items: RefCell<Vec<Item>>,
    canvas: RefCell<Option<Canvas>>,
    hot: Cell<Option<Action>>,
    pressed: Cell<Option<Action>>,
    open: Cell<bool>,
}

const CLASS: PCWSTR = w!("Iris.Dialog");
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0);
const EX_STYLE: WINDOW_EX_STYLE = WS_EX_DLGMODALFRAME;

/// Shows a dialog and returns when it is closed.
pub fn show(owner: HWND, page: Page) {
    window::register_class(CLASS, wndproc, WNDCLASS_STYLES(0));
    let dialog = Dialog {
        hwnd: Cell::default(),
        page,
        scale: Cell::new(unsafe { GetDpiForWindow(owner) } as f32 / 96.0),
        items: RefCell::default(),
        canvas: RefCell::default(),
        hot: Cell::default(),
        pressed: Cell::default(),
        open: Cell::new(true),
    };
    unsafe {
        let hwnd = CreateWindowExW(
            EX_STYLE,
            CLASS,
            w!("Iris"),
            STYLE,
            0,
            0,
            10,
            10,
            Some(owner),
            None,
            None,
            None,
        );
        let Ok(hwnd) = hwnd else { return };
        dialog.hwnd.set(hwnd);
        window::dark_frame(hwnd);
        // Outlives the window: the loop below only ends once it is destroyed or closed.
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const dialog as isize);
        dialog.rebuild();

        // Centred on the owner, but never off the screen.
        let (mut o, mut d) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(owner, &mut o);
        let _ = GetWindowRect(hwnd, &mut d);
        let work = window::monitor(owner).rcWork;
        let (w, h) = (d.right - d.left, d.bottom - d.top);
        let x = ((o.left + o.right - w) / 2).clamp(work.left, (work.right - w).max(work.left));
        let y = ((o.top + o.bottom - h) / 2).clamp(work.top, (work.bottom - h).max(work.top));
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER);

        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut message = MSG::default();
        while dialog.open.get() && GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if message.message == WM_QUIT {
            PostQuitMessage(0);
        }
        // Before the dialog goes, or Windows activates some other program's window.
        let _ = EnableWindow(owner, true);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
    }
}

impl Dialog {
    /// Lays the page out again and fits the window to it.
    fn rebuild(&self) {
        let scale = self.scale.get();
        let mut builder = Builder::new(scale);
        match self.page {
            Page::Settings => builder.settings(app().settings.borrow().when_file_ends),
            Page::Association => builder.association(),
        }
        let (width, height) = ((WIDTH * scale) as i32, ((builder.y + 22.0) * scale).round() as i32);
        *self.items.borrow_mut() = builder.items;
        *self.canvas.borrow_mut() = Canvas::new(width, height, scale);
        self.hot.set(None);

        let hwnd = self.hwnd.get();
        unsafe {
            let mut r = RECT { left: 0, top: 0, right: width, bottom: height };
            let _ = AdjustWindowRectExForDpi(&mut r, STYLE, false, EX_STYLE, (scale * 96.0) as u32);
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.draw();
    }

    fn draw(&self) {
        let mut canvas = self.canvas.borrow_mut();
        let Some(c) = canvas.as_mut() else { return };
        c.clear(BACKGROUND);
        for item in self.items.borrow().iter() {
            match item {
                Item::Text { text, x, y, color } => c.text(text, *x, *y, *color, false),
                Item::Logo(r) => logo(c, r.cx(), r.cy(), r.w),
                Item::Sliders(r) => c.icon(&icons::SETTINGS, r.cx(), r.cy(), 34.0, ACCENT),
                Item::Tray(r) => {
                    c.fill(*r, 10.0, 0x14FFFFFF);
                    c.outline(*r, 10.0, 1.0, TRACK);
                }
                Item::Segment { r, label, on, action } => {
                    let (style, color) = if *on {
                        c.fill(*r, 8.0, ACCENT);
                        (Style { weight: SEMIBOLD, ..BODY }, TEXT_PRIMARY)
                    } else {
                        if self.hot.get() == Some(*action) {
                            c.fill(*r, 8.0, HOVER);
                        }
                        (BODY, TEXT_SECONDARY)
                    };
                    centred_text(c, label, style, r.cx(), r.cy(), color);
                }
                Item::Pill { r, kind, label, action } => kind.draw(c, *r, label, self.touch(*action)),
                Item::Rule(y) => c.fill(Rect::new(MARGIN, *y, INNER, 1.0), 0.0, TRACK),
                Item::PathBox(r) => c.fill(*r, 7.0, 0x14FFFFFF),
            }
        }
        let _ = unsafe { InvalidateRect(Some(self.hwnd.get()), None, false) };
    }

    fn touch(&self, action: Action) -> Touch {
        let hot = self.hot.get() == Some(action);
        Touch { hot, down: hot && self.pressed.get() == Some(action) }
    }

    fn at(&self, lparam: LPARAM) -> Option<Action> {
        let (x, y) = window::mouse_point(lparam, self.scale.get());
        self.items.borrow().iter().find_map(|item| match item {
            Item::Segment { r, action, .. } | Item::Pill { r, action, .. } if r.contains(x, y) => Some(*action),
            _ => None,
        })
    }

    fn set_hot(&self, hot: Option<Action>) {
        if self.hot.replace(hot) != hot {
            self.draw();
        }
    }

    fn run(&self, action: Action) {
        let hwnd = self.hwnd.get();
        match action {
            Action::Speak(language) => app().set_language(language),
            Action::AtEnd(action) => app().set_end_action(action),
            Action::ManageIntegration => show(hwnd, Page::Association),
            // A trial run must not touch what the installed Iris has set up.
            Action::SetUp | Action::Claim | Action::Remove if settings::profile().is_some() => {}
            Action::SetUp => match associations::register() {
                Ok(()) => drop(associations::claim_available()),
                Err(e) => message_box(hwnd, &format!("{}\n\n{}", t(Key::AssocErrorRegister), e.message()), true),
            },
            Action::Claim => drop(associations::claim_available()),
            Action::ChooseDefaults => {
                associations::open_default_apps_settings();
                self.open.set(false);
            }
            Action::Remove => associations::unregister(),
            Action::Close => self.open.set(false),
        }
        if self.open.get() {
            self.rebuild();
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let dialog = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Dialog;
    // Set for exactly as long as `show` is on the stack; everything in it is a Cell.
    let Some(dialog) = dialog.as_ref() else { return DefWindowProcW(hwnd, message, wparam, lparam) };
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            if let Some(c) = dialog.canvas.borrow().as_ref() {
                let _ = BitBlt(dc, 0, 0, c.width, c.height, Some(c.dc), 0, 0, SRCCOPY);
            }
            let _ = EndPaint(hwnd, &paint);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            window::track_leave(hwnd);
            dialog.set_hot(dialog.at(lparam));
        }
        WM_MOUSELEAVE => dialog.set_hot(None),
        WM_SETCURSOR if lparam.0 as u16 as u32 == HTCLIENT => {
            window::set_cursor(if dialog.hot.get().is_some() { IDC_HAND } else { IDC_ARROW });
            return LRESULT(1);
        }
        WM_LBUTTONDOWN => {
            dialog.pressed.set(dialog.at(lparam));
            SetCapture(hwnd);
            dialog.draw();
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let pressed = dialog.pressed.take();
            dialog.draw();
            if let Some(action) = pressed.filter(|_| pressed == dialog.at(lparam)) {
                dialog.run(action);
            }
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => dialog.open.set(false),
        WM_CLOSE => {
            dialog.open.set(false);
            // Wakes the loop, which does the rest.
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }
        WM_DPICHANGED => {
            dialog.scale.set((wparam.0 & 0xFFFF) as f32 / 96.0);
            let r = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
            dialog.rebuild();
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}
