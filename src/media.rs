//! The file types Iris claims. One table drives the open dialog, drag and drop, the folder
//! arrows and the Windows registration, so they can never drift apart.

use crate::loc::{t, tf, Key};
use std::path::Path;

pub struct MediaType {
    /// With the dot, in lower case.
    pub extension: &'static str,
    /// The bare format name, the same in every language.
    format: &'static str,
    pub video: bool,
    /// For the few that are not "<format> Video".
    name: Option<Key>,
}

impl MediaType {
    /// What Explorer and Settings show for this type, in the current language.
    pub fn friendly_name(&self) -> String {
        match self.name {
            Some(key) => t(key).into(),
            None => tf(if self.video { Key::TypeVideoPattern } else { Key::TypeAudioPattern }, &[self.format]),
        }
    }

    pub fn prog_id(&self) -> String {
        format!("Iris{}", self.extension)
    }
}

const fn video(extension: &'static str, format: &'static str) -> MediaType {
    MediaType { extension, format, video: true, name: None }
}

const fn audio(extension: &'static str, format: &'static str) -> MediaType {
    MediaType { extension, format, video: false, name: None }
}

pub static ALL: [MediaType; 24] = [
    video(".mp4", "MP4"),
    video(".mkv", "Matroska"),
    video(".avi", "AVI"),
    video(".mov", "QuickTime"),
    MediaType { extension: ".wmv", format: "", video: true, name: Some(Key::TypeWindowsMediaVideo) },
    video(".webm", "WebM"),
    video(".m4v", "MPEG-4"),
    video(".flv", "Flash"),
    video(".mpg", "MPEG"),
    video(".mpeg", "MPEG"),
    MediaType { extension: ".ts", format: "", video: true, name: Some(Key::TypeTransportStream) },
    video(".m2ts", "Blu-ray"),
    video(".3gp", "3GPP"),
    video(".ogv", "Ogg"),
    video(".vob", "DVD"),
    video(".divx", "DivX"),
    audio(".mp3", "MP3"),
    audio(".m4a", "MPEG-4"),
    audio(".flac", "FLAC"),
    audio(".wav", "WAV"),
    audio(".aac", "AAC"),
    audio(".ogg", "Ogg"),
    audio(".opus", "Opus"),
    MediaType { extension: ".wma", format: "", video: false, name: Some(Key::TypeWindowsMediaAudio) },
];

pub fn count(video: bool) -> usize {
    ALL.iter().filter(|m| m.video == video).count()
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ALL.iter().any(|m| m.extension[1..].eq_ignore_ascii_case(e)))
}

/// Name and pattern of each group in the open dialog, grouped so video leads.
pub fn dialog_filters() -> [(&'static str, String); 4] {
    let patterns = |keep: &dyn Fn(&MediaType) -> bool| {
        let all: Vec<String> = ALL.iter().filter(|m| keep(m)).map(|m| format!("*{}", m.extension)).collect();
        all.join(";")
    };
    [
        (t(Key::FilterMedia), patterns(&|_| true)),
        (t(Key::FilterVideo), patterns(&|m| m.video)),
        (t(Key::FilterAudio), patterns(&|m| !m.video)),
        (t(Key::FilterAll), "*.*".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_ignores_case_and_needs_an_extension() {
        assert!(is_supported(Path::new(r"C:\a\Film.MKV")));
        assert!(!is_supported(Path::new(r"C:\a\mp4")));
        assert!(!is_supported(Path::new(r"C:\a.mp4\readme.txt")));
        assert_eq!((count(true), count(false)), (16, 8));
    }
}
