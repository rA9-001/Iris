//! Registering Iris with Windows, and becoming the default player where that is allowed.
//!
//! Everything here writes under `HKEY_CURRENT_USER`, so it needs no installer and no
//! elevation, and [`unregister`] removes every trace.
//!
//! The rules Windows enforces about defaults, and how this stays inside them:
//!
//! * The default handler lives in a per-extension `UserChoice` key protected by an
//!   undocumented hash. Nothing here ever writes one.
//! * A `UserChoice` naming an installed app is a decision somebody made. It is left alone;
//!   only Windows' own UI may change it.
//! * A `UserChoice` naming software that is gone is a dangling pointer. Windows answers one
//!   with the "How do you want to open this?" picker every single time. Removing it, which
//!   is what *Reset* in Settings does, needs no hash.
//! * With no `UserChoice` in the way, the per-user class default decides, which any app may
//!   write for its own account.

use crate::{
    loc::{t, Key as Text},
    media::{self, MediaType},
    registry::{read, Key, CLASSES, USER},
};
use std::path::{Path, PathBuf};
use windows::{
    core::{w, Result, HSTRING, PWSTR},
    Win32::UI::{
        Shell::{
            AssocQueryStringW, SHChangeNotify, ShellExecuteW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE,
            SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const APP: &str = "Iris";
const VERB: &str = "Iris.Play";
const SELF: &str = r"Software\Iris";
const CAPABILITIES: &str = r"Software\Iris\Capabilities";
const REGISTERED_APPS: &str = r"Software\RegisteredApplications";
const USER_CLASSES: &str = r"Software\Classes";
const FILE_EXTS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Where Iris last registered itself from, if it ever did.
fn registered_path() -> Option<String> {
    read(USER, SELF, "ExePath").filter(|p| !p.is_empty())
}

pub fn is_registered() -> bool {
    registered_path().is_some()
}

/// Registered, but the exe has since moved: Explorer would point at the old place.
pub fn is_stale() -> bool {
    registered_path().is_some_and(|p| !p.eq_ignore_ascii_case(&exe_path().to_string_lossy()))
}

pub fn register() -> Result<()> {
    register_as(&exe_path())
}

fn register_as(exe: &Path) -> Result<()> {
    let name = file_name(exe);
    let command = format!("\"{}\" \"%1\"", exe.display());
    let icon = format!("\"{}\",0", exe.display());

    // An earlier registration may have used another exe name; clearing it first leaves no
    // orphaned Applications\<old>.exe entry behind.
    if let Some(old) = registered_path().filter(|p| !p.eq_ignore_ascii_case(&exe.to_string_lossy())) {
        remove_keys(Path::new(&old));
    }

    let class = |path: &str| Key::create(USER, &format!(r"{USER_CLASSES}\{path}"));

    for kind in &media::ALL {
        let (id, extension) = (kind.prog_id(), kind.extension);

        let prog = class(&id)?;
        prog.set("", &kind.friendly_name())?;
        prog.set("FriendlyTypeName", &kind.friendly_name())?;
        class(&format!(r"{id}\DefaultIcon"))?.set("", &icon)?;
        class(&format!(r"{id}\shell\open"))?.set("", t(Text::ContextVerbOpen))?;
        class(&format!(r"{id}\shell\open\command"))?.set("", &command)?;

        // Puts Iris in the "Open with" list without touching the current default.
        class(&format!(r"{extension}\OpenWithProgIds"))?.set(&id, "")?;

        // A named verb, not "open": it adds a menu entry and never changes a double-click.
        let verb = format!(r"SystemFileAssociations\{extension}\shell\{VERB}");
        let key = class(&verb)?;
        key.set("MUIVerb", t(Text::ContextVerbPlay))?;
        key.set("Icon", &icon)?;
        // One file at a time, or selecting twenty would launch twenty.
        key.set("MultiSelectModel", "Single")?;
        class(&format!(r"{verb}\command"))?.set("", &command)?;
    }

    let app = format!(r"Applications\{name}");
    class(&app)?.set("FriendlyAppName", APP)?;
    class(&format!(r"{app}\DefaultIcon"))?.set("", &icon)?;
    class(&format!(r"{app}\shell\open\command"))?.set("", &command)?;
    let supported = class(&format!(r"{app}\SupportedTypes"))?;

    // Makes Iris appear in Settings > Default apps.
    let capabilities = Key::create(USER, CAPABILITIES)?;
    capabilities.set("ApplicationName", APP)?;
    capabilities.set("ApplicationDescription", t(Text::AppDescription))?;
    capabilities.set("ApplicationIcon", &icon)?;
    let associations = Key::create(USER, &format!(r"{CAPABILITIES}\FileAssociations"))?;
    for kind in &media::ALL {
        supported.set(kind.extension, "")?;
        associations.set(kind.extension, &kind.prog_id())?;
    }
    Key::create(USER, REGISTERED_APPS)?.set(APP, CAPABILITIES)?;
    Key::create(USER, SELF)?.set("ExePath", &exe.to_string_lossy())?;

    notify_shell();
    Ok(())
}

pub fn unregister() {
    release();
    remove_keys(&registered_path().map_or_else(exe_path, PathBuf::from));
    if let Some(apps) = Key::open_writable(USER, REGISTERED_APPS) {
        apps.delete_value(APP);
    }
    if let Some(software) = Key::open_writable(USER, "Software") {
        software.delete_tree(APP);
    }
    notify_shell();
}

fn remove_keys(exe: &Path) {
    let Some(classes) = Key::open_writable(USER, USER_CLASSES) else { return };
    for kind in &media::ALL {
        classes.delete_tree(&kind.prog_id());
        classes.delete_tree(&format!(r"SystemFileAssociations\{}\shell\{VERB}", kind.extension));
        // Only our own value comes out; other apps share this key.
        let shared = format!(r"{USER_CLASSES}\{}\OpenWithProgIds", kind.extension);
        if let Some(open_with) = Key::open_writable(USER, &shared) {
            open_with.delete_value(&kind.prog_id());
        }
    }
    let name = file_name(exe);
    if !name.is_empty() {
        classes.delete_tree(&format!(r"Applications\{name}"));
    }
}

/// Tells Explorer to re-read associations, so a change shows at once.
fn notify_shell() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

// ----------------------------------------------------------------------
//  Defaults
// ----------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
pub enum Holder {
    /// Iris opens this type.
    Iris,
    /// Nothing holds it.
    Nobody,
    /// A choice pointing at software that is no longer installed.
    Ghost,
    /// An installed app, by name. Only the user can change this, in Settings.
    App(String),
}

impl Holder {
    pub fn claimable(&self) -> bool {
        matches!(self, Self::Nobody | Self::Ghost)
    }
}

/// Who opens each type right now.
pub fn survey() -> Vec<(&'static MediaType, Holder)> {
    media::ALL.iter().map(|kind| (kind, holder(kind.extension))).collect()
}

fn holder(extension: &str) -> Holder {
    // Asking the shell beats deducing it from the keys: the resolution order has too many
    // Windows-version-specific corners, and this is the answer Explorer itself uses.
    if resolved_executable(extension).is_some_and(|e| e.eq_ignore_ascii_case(&exe_path().to_string_lossy())) {
        return Holder::Iris;
    }
    match user_choice(extension) {
        None => Holder::Nobody,
        Some(id) if is_live(&id) => Holder::App(describe(&id)),
        Some(_) => Holder::Ghost,
    }
}

/// Makes Iris the default for every type Windows allows. Returns how many it then opens.
pub fn claim_available() -> usize {
    let mut changed = false;
    for (kind, holder) in survey() {
        changed |= holder.claimable() && claim(kind, &holder);
    }
    if changed {
        notify_shell();
    }
    // What is true afterwards, not what was attempted.
    survey().iter().filter(|s| s.1 == Holder::Iris).count()
}

fn claim(kind: &MediaType, holder: &Holder) -> bool {
    let extension = kind.extension;
    if *holder == Holder::Ghost {
        delete_choice(extension, "UserChoice");
        // Never on trust: Windows may hold or restore this key.
        if user_choice(extension).is_some() {
            return false;
        }
    }
    // Windows 11 also keeps a hash-only record of the last choice and takes its presence to
    // mean the type has been decided. Only ever cleared for a type being claimed.
    delete_choice(extension, "UserChoiceLatest");

    let class = Key::create(USER, &format!(r"{USER_CLASSES}\{extension}"));
    let written = class.and_then(|key| key.set("", &kind.prog_id())).is_ok();
    if written {
        promote_in_open_with(extension);
    }
    written
}

fn delete_choice(extension: &str, name: &str) {
    if let Some(parent) = Key::open_writable(USER, &format!(r"{FILE_EXTS}\{extension}")) {
        parent.delete_key(name);
    }
}

/// Puts Iris at the head of the extension's most-recently-used list, which Windows falls
/// back on once no valid choice is recorded.
fn promote_in_open_with(extension: &str) {
    let Ok(key) = Key::create(USER, &format!(r"{FILE_EXTS}\{extension}\OpenWithList")) else { return };
    let exe = file_name(&exe_path());
    let taken: Vec<(String, String)> = key
        .value_names()
        .into_iter()
        .filter(|n| n != "MRUList")
        .filter_map(|n| key.get(&n).map(|v| (n, v)))
        .collect();
    let slot = match taken.iter().find(|(_, program)| program.eq_ignore_ascii_case(&exe)) {
        Some((slot, _)) => slot.clone(),
        None => {
            let free = ('a'..='z').map(String::from).find(|l| !taken.iter().any(|(n, _)| n == l));
            let Some(slot) = free else { return };
            if key.set(&slot, &exe).is_err() {
                return;
            }
            slot
        }
    };
    let order = key.get("MRUList").unwrap_or_default().replace(&slot, "");
    let _ = key.set("MRUList", &format!("{slot}{order}"));
}

/// Gives every type back, so the machine default, or the picker, decides again.
fn release() {
    for kind in &media::ALL {
        let path = format!(r"{USER_CLASSES}\{}", kind.extension);
        if let Some(key) = Key::open_writable(USER, &path) {
            if key.get("").is_some_and(|id| id.eq_ignore_ascii_case(&kind.prog_id())) {
                key.delete_value("");
            }
        }
    }
}

fn user_choice(extension: &str) -> Option<String> {
    read(USER, &format!(r"{FILE_EXTS}\{extension}\UserChoice"), "ProgId").filter(|id| !id.is_empty())
}

/// The program a double-click would launch. OpenWith.exe when Windows would ask.
fn resolved_executable(extension: &str) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            &HSTRING::from(extension),
            None,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
        .ok()
        .ok()?;
    }
    let end = buffer.iter().position(|c| *c == 0)?;
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// Whether a ProgId still leads to a program that is on disk.
fn is_live(prog_id: &str) -> bool {
    read(CLASSES, &format!(r"{prog_id}\shell\open\command"), "")
        .as_deref()
        .and_then(executable_in)
        .is_some_and(|exe| Path::new(exe).exists())
}

fn describe(prog_id: &str) -> String {
    let named = |name| read(CLASSES, prog_id, name).filter(|n| !n.trim().is_empty());
    named("FriendlyTypeName").or_else(|| named("")).unwrap_or_else(|| prog_id.into())
}

/// The program at the start of a registered command line.
fn executable_in(command: &str) -> Option<&str> {
    let command = command.trim();
    match command.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').map(|(exe, _)| exe),
        None => command.split(' ').next(),
    }
    .filter(|exe| !exe.is_empty())
}

/// Opens the Windows page where Iris's own file types can be assigned.
pub fn open_default_apps_settings() {
    let open = |page| unsafe { ShellExecuteW(None, w!("open"), page, None, None, SW_SHOWNORMAL) }.0 as usize > 32;
    if !open(w!("ms-settings:defaultapps?registeredAppUser=Iris")) {
        open(w!("ms-settings:defaultapps"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{RegDeleteTreeW, RegOverridePredefKey, HKEY, HKEY_CURRENT_USER};

    #[test]
    fn finds_the_program_in_a_command_line() {
        assert_eq!(executable_in(r#""C:\Program Files\a.exe" "%1""#), Some(r"C:\Program Files\a.exe"));
        assert_eq!(executable_in(r"C:\a.exe %1"), Some(r"C:\a.exe"));
        assert_eq!(executable_in(""), None);
        assert_eq!(executable_in("\"\""), None);
    }

    /// Runs against a private copy of HKEY_CURRENT_USER, so the real one is never touched.
    #[test]
    fn registers_moves_and_removes_without_a_trace() {
        let _turn = crate::loc::LANGUAGE_TURN.lock();
        const ROOT: &str = r"Software\IrisTests";
        let mut root = HKEY::default();
        unsafe {
            use windows::Win32::System::Registry::RegCreateKeyW;
            RegCreateKeyW(HKEY_CURRENT_USER, &HSTRING::from(ROOT), &mut root).ok().unwrap();
            RegOverridePredefKey(HKEY_CURRENT_USER, Some(root)).ok().unwrap();
        }
        let get = |path: &str, name: &str| read(USER, path, name);

        // Something another app put there, which has to survive.
        Key::create(USER, r"Software\Classes\.mp4\OpenWithProgIds").unwrap().set("Other.mp4", "").unwrap();

        register_as(Path::new(r"C:\old\Player.exe")).unwrap();
        assert!(is_registered() && is_stale());
        assert_eq!(get(r"Software\Classes\Iris.mp4\shell\open\command", "").unwrap(), r#""C:\old\Player.exe" "%1""#);
        assert_eq!(get(r"Software\Classes\Iris.mp4", "").unwrap(), "MP4 Video");
        assert_eq!(get(r"Software\Iris\Capabilities\FileAssociations", ".opus").unwrap(), "Iris.opus");

        register_as(&exe_path()).unwrap();
        assert!(!is_stale());
        assert!(get(r"Software\Classes\Applications\Player.exe", "FriendlyAppName").is_none(), "old name is gone");

        let mp4 = &media::ALL[0];
        Key::create(USER, &format!(r"{FILE_EXTS}\.mp4\UserChoice")).unwrap().set("ProgId", "Gone.mp4").unwrap();
        Key::create(USER, &format!(r"{FILE_EXTS}\.mp4\OpenWithList")).unwrap().set("a", "other.exe").unwrap();
        assert!(claim(mp4, &Holder::Ghost));
        assert_eq!(user_choice(".mp4"), None);
        assert_eq!(get(r"Software\Classes\.mp4", "").unwrap(), "Iris.mp4");
        assert_eq!(get(&format!(r"{FILE_EXTS}\.mp4\OpenWithList"), "MRUList").unwrap(), "b");

        unregister();
        assert!(!is_registered());
        assert!(get(r"Software\Classes\.mp4", "").is_none());
        assert!(Key::open(USER, r"Software\Classes\Iris.mp4").is_none());
        assert!(Key::open(USER, SELF).is_none());
        assert!(get(REGISTERED_APPS, APP).is_none());
        assert!(get(r"Software\Classes\.mp4\OpenWithProgIds", "Other.mp4").is_some(), "others are left alone");

        unsafe {
            let _ = RegOverridePredefKey(HKEY_CURRENT_USER, None);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(ROOT));
        }
    }
}
