//! Every piece of text Iris shows, in both languages side by side. A missing translation
//! or a mistyped key does not compile.

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Language {
    #[default]
    English,
    German,
}

static GERMAN: AtomicBool = AtomicBool::new(false);

/// The language is global and tests share a process, so those that depend on it take turns.
#[cfg(test)]
pub static LANGUAGE_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn language() -> Language {
    if GERMAN.load(Ordering::Relaxed) { Language::German } else { Language::English }
}

pub fn set_language(language: Language) {
    GERMAN.store(language == Language::German, Ordering::Relaxed);
}

macro_rules! texts {
    ($($key:ident: $english:expr, $german:expr;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Key { $($key),* }

        impl Key {
            #[cfg(test)]
            const ALL: &'static [Key] = &[$(Key::$key),*];

            const fn both(self) -> (&'static str, &'static str) {
                match self { $(Key::$key => ($english, $german)),* }
            }
        }
    };
}

/// The text for a key in the current language.
pub fn t(key: Key) -> &'static str {
    let (english, german) = key.both();
    if language() == Language::German { german } else { english }
}

/// The text with `{0}`, `{1}` … replaced.
pub fn tf(key: Key, args: &[&str]) -> String {
    let mut out = String::with_capacity(t(key).len() + 32);
    let mut rest = t(key);
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = open + rest[open..].find('}').expect("checked by the tests");
        let index: usize = rest[open + 1..close].parse().expect("checked by the tests");
        out.push_str(args.get(index).copied().unwrap_or(""));
        rest = &rest[close + 1..];
    }
    out + rest
}

/// A number with the decimal separator of the chosen language, not of the Windows region.
pub fn number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if language() == Language::German { text.replace('.', ",") } else { text }
}

/// `1×`, `1.25×`: up to two decimals, trailing zeros dropped.
pub fn speed(rate: f64) -> String {
    let text = number(rate, 2);
    format!("{}×", text.trim_end_matches('0').trim_end_matches(['.', ',']))
}

/// `0:42`, or `1:02:03` from an hour up.
pub fn clock(milliseconds: f64) -> String {
    let seconds = (milliseconds.max(0.0) / 1000.0) as u64;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

texts! {
    // ---------- Start screen ----------
    StartDropHere: "Drop a video here", "Video hier ablegen";
    StartOpenVideo: "Open video", "Video öffnen";
    StartShortcuts:
        "Space play  ·  ← → 5s  ·  J L 10s  ·  T trim  ·  F fullscreen  ·  O open",
        "Leertaste Wiedergabe  ·  ← → 5 s  ·  J L 10 s  ·  T Zuschneiden  ·  F Vollbild  ·  O Öffnen";
    StartDefaultPlayerLink: "Set Iris as your default player", "Iris als Standardplayer festlegen";
    StartSettingsLink: "Settings", "Einstellungen";
    DropToPlay: "Drop to play", "Zum Abspielen ablegen";

    // ---------- Control bar ----------
    TipBack10: "Back 10 seconds  (J)", "10 Sekunden zurück  (J)";
    TipBack5: "Back 5 seconds  (Left arrow)", "5 Sekunden zurück  (Pfeil links)";
    TipPlayPause: "Play / pause  (Space)", "Wiedergabe / Pause  (Leertaste)";
    TipForward5: "Forward 5 seconds  (Right arrow)", "5 Sekunden vor  (Pfeil rechts)";
    TipForward10: "Forward 10 seconds  (L)", "10 Sekunden vor  (L)";
    TipMute: "Mute  (M)", "Stummschalten  (M)";
    TipTrim: "Trim a clip out of this video  (T)", "Ausschnitt aus diesem Video erstellen  (T)";
    TipOpen: "Open file  (O)", "Datei öffnen  (O)";
    TipFullscreen: "Fullscreen  (F)", "Vollbild  (F)";
    TipSettings: "Settings  (Ctrl+,)", "Einstellungen  (Strg+,)";
    TipSpeed:
        "Playback speed  (Ctrl+↑ / Ctrl+↓, Ctrl+0 to reset)",
        "Wiedergabegeschwindigkeit  (Strg+↑ / Strg+↓, Strg+0 setzt zurück)";

    // ---------- Folder navigation ----------
    NavPrevious: "Previous:  {0}   (Ctrl+←)", "Vorheriges:  {0}   (Strg+←)";
    NavNext: "Next:  {0}   (Ctrl+→)", "Nächstes:  {0}   (Strg+→)";
    NavPosition: "{0} of {1} in {2}", "{0} von {1} in {2}";

    // ---------- Trimming ----------
    TrimTitle: "Trim", "Zuschneiden";
    TrimRangeLabel: "{0} to {1}   ·   {2}s selected", "{0} bis {1}   ·   {2} s ausgewählt";
    TrimCancel: "Cancel", "Abbrechen";
    TrimSaveClip: "Save clip", "Ausschnitt speichern";
    TrimNothingToTrim: "Nothing to trim", "Nichts zum Zuschneiden";
    TrimTooCloseToEnd: "Too close to the end", "Zu nah am Ende";
    TrimTooCloseToStart: "Too close to the start", "Zu nah am Anfang";
    TrimStartSet: "Start set", "Anfang gesetzt";
    TrimEndSet: "End set", "Ende gesetzt";
    TrimNeedsNewerWindows:
        "Trimming needs Windows 10 version 2004 or newer.",
        "Zum Zuschneiden wird Windows 10 Version 2004 oder neuer benötigt.";
    TrimWorksElsewhere:
        "Everything else in Iris works on older builds.",
        "Alles andere in Iris funktioniert auch mit älteren Versionen.";
    TrimMp4Filter: "MP4 video", "MP4-Video";
    ExportSaving: "Saving clip", "Ausschnitt wird gespeichert";
    ExportSaved: "Clip saved", "Ausschnitt gespeichert";
    ExportCancelled: "Cancelled", "Abgebrochen";
    ExportDetail: "{0} seconds to {1}", "{0} Sekunden in {1}";
    ExportFailed: "Iris could not save the clip.", "Iris konnte den Ausschnitt nicht speichern.";
    ExportWriteFailed:
        "Windows could not write the clip ({0}).",
        "Windows konnte den Ausschnitt nicht schreiben ({0}).";
    ExportSameFile:
        "Choose a different file: a clip cannot overwrite the video it came from.",
        "Bitte eine andere Datei wählen: Ein Ausschnitt kann das Video, aus dem er stammt, nicht überschreiben.";
    ExportTooShort: "The selection is too short to save.", "Die Auswahl ist zu kurz zum Speichern.";
    // Goes into the suggested file name, as "holiday (clip).mp4".
    ClipWord: "clip", "Ausschnitt";

    // ---------- Playback ----------
    OsdMuted: "Muted", "Stumm";
    OsdSnapshotCopied: "Frame copied", "Bild kopiert";
    OsdSnapshotFailed: "Could not copy the frame", "Bild konnte nicht kopiert werden";
    OsdSkip: "{0}s", "{0} s";
    EndStop: "Stop", "Anhalten";
    EndRepeat: "Repeat", "Wiederholen";
    EndPlayNext: "Play next", "Nächste abspielen";
    ErrorHeading: "Iris can’t play this file", "Iris kann diese Datei nicht abspielen";
    ErrorBody:
        "It may be damaged or incomplete, or in a format the player cannot decode.",
        "Sie ist möglicherweise beschädigt oder unvollständig, oder liegt in einem Format vor, das der Player nicht dekodieren kann.";
    ErrorOpenAnother: "Open another video", "Anderes Video öffnen";
    ErrorEngineStart:
        "Iris could not start its playback engine.",
        "Iris konnte die Wiedergabe-Engine nicht starten.";
    OpenDialogTitle: "Open video", "Video öffnen";

    // ---------- File dialog filter groups ----------
    FilterMedia: "Media files", "Mediendateien";
    FilterVideo: "Video files", "Videodateien";
    FilterAudio: "Audio files", "Audiodateien";
    FilterAll: "All files", "Alle Dateien";

    // ---------- Shown by Windows, not by Iris ----------
    AppDescription: "Lightweight video player", "Schlanker Videoplayer";
    ContextVerbPlay: "Play with Iris", "Mit Iris abspielen";
    // The "&" marks the keyboard accelerator Explorer underlines.
    ContextVerbOpen: "&Open with Iris", "Mit Iris &öffnen";
    // German compounds these with a hyphen: "MP4-Video", not "MP4 Video".
    TypeVideoPattern: "{0} Video", "{0}-Video";
    TypeAudioPattern: "{0} Audio", "{0}-Audio";
    TypeTransportStream: "MPEG Transport Stream", "MPEG-Transportstrom";
    // Microsoft's own product name, so it takes no hyphen in German either.
    TypeWindowsMediaVideo: "Windows Media Video", "Windows Media Video";
    TypeWindowsMediaAudio: "Windows Media Audio", "Windows Media Audio";

    // ---------- Windows integration dialog ----------
    AssocOfferHeading: "Set Iris up", "Iris einrichten";
    AssocOfferBody:
        "Iris will open video and audio files ({0} video and {1} audio formats): it is added to the Windows “Open with” menu, gets a “Play with Iris” entry on right-click, and becomes the default player for every type Windows lets it take.",
        "Iris öffnet dann Video- und Audiodateien ({0} Video- und {1} Audioformate): Iris erscheint im Windows-Menü „Öffnen mit“, erhält beim Rechtsklick den Eintrag „Mit Iris abspielen“ und wird zum Standardplayer für jeden Dateityp, den Windows freigibt.";
    AssocOfferNote:
        "Types another installed app is already set to are left alone — Windows reserves those for you to change. This writes to your own user account only, and the button below undoes all of it.",
        "Dateitypen, für die bereits eine andere installierte App festgelegt ist, bleiben unverändert – die darf nur Windows selbst ändern. Geschrieben wird ausschließlich in Ihr eigenes Benutzerkonto, und die Schaltfläche unten macht alles rückgängig.";
    AssocSetUp: "Set up Iris", "Iris einrichten";
    AssocNotNow: "Not now", "Jetzt nicht";
    AssocReadyHeading: "Iris is ready to use", "Iris ist einsatzbereit";
    AssocReadyBodyNone:
        "Iris is in the “Open with” menu, but it is not opening anything by default yet.",
        "Iris steht im Menü „Öffnen mit“, öffnet aber noch keine Dateien automatisch.";
    AssocReadyBody:
        "Iris is the default for {0} of {1} file types, so double-clicking one opens it here.",
        "Iris ist Standard für {0} von {1} Dateitypen – ein Doppelklick öffnet sie hier.";
    AssocUnassignedOne:
        "{0} is still unassigned. Iris can take it now.",
        "{0} ist noch keiner App zugewiesen. Iris kann diesen Typ jetzt übernehmen.";
    AssocUnassignedMany:
        "{0} are still unassigned. Iris can take those now.",
        "{0} sind noch keiner App zugewiesen. Iris kann diese Typen jetzt übernehmen.";
    AssocMakeDefault: "Make Iris the default", "Iris als Standard festlegen";
    AssocTakenOne:
        "{0} is set to {1}. Windows only lets you change that yourself — the button below opens the page where you can.",
        "{0} ist auf {1} festgelegt. Das können nur Sie selbst ändern – die Schaltfläche unten öffnet die passende Seite.";
    AssocTakenMany:
        "{0} are set to {1}. Windows only lets you change that yourself — the button below opens the page where you can.",
        "{0} sind auf {1} festgelegt. Das können nur Sie selbst ändern – die Schaltfläche unten öffnet die passende Seite.";
    AssocAnotherApp: "another app", "eine andere App";
    AssocChooseDefaults: "Choose default apps", "Standard-Apps wählen";
    AssocAllSet:
        "Every type Iris handles opens here. Nothing else to set up.",
        "Alle von Iris unterstützten Dateitypen werden hier geöffnet. Nichts weiter zu tun.";
    AssocClose: "Close", "Schließen";
    AssocRemove: "Remove Iris", "Iris entfernen";
    AssocAndMore: "{0} and {1} more", "{0} und {1} weitere";
    AssocErrorRegister:
        "Iris could not register itself with Windows.",
        "Iris konnte sich nicht bei Windows registrieren.";

    // ---------- Settings ----------
    SettingsTitle: "Settings", "Einstellungen";
    SettingsLanguage: "Language", "Sprache";
    SettingsLanguageNote:
        "Applies straight away — nothing needs restarting.",
        "Wird sofort übernommen – kein Neustart nötig.";
    SettingsWhenFileEnds: "When a file ends", "Wenn eine Datei endet";
    SettingsWhenFileEndsNote:
        "Repeat loops the same file. Play next continues with the next file in the folder, in the order the arrows use. Press R to change this while watching.",
        "„Wiederholen“ spielt dieselbe Datei erneut ab. „Nächste abspielen“ fährt mit der nächsten Datei im Ordner fort, in der Reihenfolge der Pfeiltasten. Mit R lässt sich das während der Wiedergabe umschalten.";
    SettingsIntegration: "Windows integration", "Windows-Integration";
    SettingsIntegrationNote:
        "The “Open with” menu, the right-click entry, and which files open in Iris.",
        "Das Menü „Öffnen mit“, der Rechtsklick-Eintrag und welche Dateien in Iris geöffnet werden.";
    SettingsIntegrationButton: "Manage", "Verwalten";
    SettingsClose: "Close", "Schließen";
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<usize> {
        let mut found: Vec<usize> = text
            .split('{')
            .skip(1)
            .map(|p| p.split('}').next().unwrap().parse().expect("only {0}, {1} … are supported"))
            .collect();
        found.sort();
        found
    }

    #[test]
    fn both_languages_take_the_same_arguments() {
        for key in Key::ALL {
            let (english, german) = key.both();
            assert!(!english.is_empty() && !german.is_empty(), "{key:?}");
            assert_eq!(placeholders(english), placeholders(german), "{key:?}");
        }
    }

    #[test]
    fn clock_grows_an_hour_field_only_when_needed() {
        assert_eq!(clock(-5.0), "0:00");
        assert_eq!(clock(42_999.0), "0:42");
        assert_eq!(clock(3_599_000.0), "59:59");
        assert_eq!(clock(3_723_000.0), "1:02:03");
    }

    #[test]
    fn numbers_follow_the_language() {
        let _turn = LANGUAGE_TURN.lock();
        assert_eq!(speed(1.0), "1×");
        assert_eq!(speed(1.25), "1.25×");
        assert_eq!(speed(0.5), "0.5×");
        assert_eq!(tf(Key::NavPosition, &["2", "10", "D:\\{x}"]), "2 of 10 in D:\\{x}");
        set_language(Language::German);
        assert_eq!(speed(1.5), "1,5×");
        assert_eq!(number(10.0, 1), "10,0");
        set_language(Language::English);
    }
}
