//! User state that should survive a restart, in `%AppData%\Iris\settings.json`. Deliberately
//! small: anything that can be recomputed, or that nobody would miss, does not belong here.

use crate::loc::Language;
use std::{fmt::Write, fs, path::PathBuf};

/// Percent, where 100 is the untouched signal and anything above is amplified.
pub const MAX_VOLUME: i32 = 200;

/// What happens when playback reaches the end of a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EndAction {
    /// Stay there. Pressing play starts the file again.
    #[default]
    Stop,
    /// Loop the same file.
    Repeat,
    /// Move on to the next file in the folder, in the order the arrows use.
    PlayNext,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub volume: i32,
    pub muted: bool,
    pub when_file_ends: EndAction,
    pub last_folder: Option<String>,
    pub language: Language,
    /// The normal, not maximised, window in device-independent units.
    pub width: f64,
    pub height: f64,
    pub position: Option<(f64, f64)>,
    pub maximized: bool,
    /// Set once the first-run offer has been made, so it is asked exactly once.
    pub association_prompt_shown: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            when_file_ends: EndAction::Stop,
            last_folder: None,
            language: Language::English,
            width: 1120.0,
            height: 670.0,
            position: None,
            maximized: false,
            association_prompt_shown: false,
        }
    }
}

/// `IRIS_PROFILE` names a folder to use instead of the real one. Such a run keeps its hands
/// off everything outside it: file associations are left alone and it does not join a
/// running Iris. It is how a build is tried without disturbing the installed one.
pub fn profile() -> Option<PathBuf> {
    std::env::var_os("IRIS_PROFILE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn file() -> Option<PathBuf> {
    let folder = profile().or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Iris")))?;
    Some(folder.join("settings.json"))
}

impl Settings {
    /// A missing or damaged file means defaults: it must never stop the player starting.
    pub fn load() -> Self {
        file().and_then(|f| fs::read_to_string(f).ok()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    /// Losing preferences is not worth an error dialog, so failures are dropped.
    pub fn save(&self) {
        if let Some(file) = file() {
            let _ = file.parent().map(fs::create_dir_all);
            let _ = fs::write(file, self.to_json());
        }
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let (mut left, mut top) = (None, None);
        for (name, value) in fields(text) {
            match (name.as_str(), value) {
                ("Volume", Value::Number(n)) => s.volume = (n as i32).clamp(0, MAX_VOLUME),
                ("Muted", Value::Bool(b)) => s.muted = b,
                ("WhenFileEnds", Value::Text(t)) => {
                    s.when_file_ends = match t.as_str() {
                        "Repeat" => EndAction::Repeat,
                        "PlayNext" => EndAction::PlayNext,
                        _ => EndAction::Stop,
                    }
                }
                ("LastFolder", Value::Text(t)) => s.last_folder = Some(t),
                ("Language", Value::Text(t)) if t == "German" => s.language = Language::German,
                ("WindowWidth", Value::Number(n)) => s.width = n,
                ("WindowHeight", Value::Number(n)) => s.height = n,
                ("WindowLeft", Value::Number(n)) => left = Some(n),
                ("WindowTop", Value::Number(n)) => top = Some(n),
                ("Maximized", Value::Bool(b)) => s.maximized = b,
                ("AssociationPromptShown", Value::Bool(b)) => s.association_prompt_shown = b,
                _ => {}
            }
        }
        s.position = left.zip(top);
        s
    }

    fn to_json(&self) -> String {
        let mut out = String::from("{\n");
        let mut field = |name: &str, value: String| {
            let comma = if out.len() > 2 { ",\n" } else { "" };
            let _ = write!(out, "{comma}  \"{name}\": {value}");
        };
        field("Volume", self.volume.to_string());
        field("Muted", self.muted.to_string());
        field("WhenFileEnds", format!("\"{:?}\"", self.when_file_ends));
        field("LastFolder", self.last_folder.as_deref().map_or("null".into(), quote));
        field("Language", format!("\"{:?}\"", self.language));
        field("WindowWidth", self.width.to_string());
        field("WindowHeight", self.height.to_string());
        if let Some((left, top)) = self.position {
            field("WindowLeft", left.to_string());
            field("WindowTop", top.to_string());
        }
        field("Maximized", self.maximized.to_string());
        field("AssociationPromptShown", self.association_prompt_shown.to_string());
        out + "\n}\n"
    }
}

fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if (c as u32) < 0x20 => drop(write!(out, "\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

#[derive(Debug, PartialEq)]
enum Value {
    Text(String),
    Number(f64),
    Bool(bool),
    Null,
}

/// Reads the fields of one flat JSON object, which is all this file ever is. Stops at the
/// first thing it does not understand and keeps what came before.
fn fields(text: &str) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    let Some(inner) = rest.strip_prefix('{') else { return found };
    rest = inner;
    while let Some((name, after)) = string(rest.trim_start()) {
        let Some(after) = after.trim_start().strip_prefix(':') else { break };
        let after = after.trim_start();
        let (value, after) = if let Some((text, after)) = string(after) {
            (Value::Text(text), after)
        } else {
            let end = after.find([',', '}', '\n', '\r', ' ']).unwrap_or(after.len());
            let value = match &after[..end] {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "null" => Value::Null,
                n => match n.parse::<f64>() {
                    Ok(n) if n.is_finite() => Value::Number(n),
                    _ => break,
                },
            };
            (value, &after[end..])
        };
        found.push((name, value));
        let Some(next) = after.trim_start().strip_prefix(',') else { break };
        rest = next;
    }
    found
}

/// A JSON string at the start of `text`, and what follows it.
fn string(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    let mut units: Vec<u16> = Vec::new();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((String::from_utf16_lossy(&units), &text[at + 2..])),
            '\\' => {
                let plain = match chars.next()?.1 {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'u' => {
                        let hex: String = (0..4).filter_map(|_| chars.next()).map(|c| c.1).collect();
                        units.push(u16::from_str_radix(&hex, 16).ok()?);
                        continue;
                    }
                    other => other,
                };
                units.extend(plain.encode_utf16(&mut [0; 2]).iter());
            }
            c => units.extend(c.encode_utf16(&mut [0; 2]).iter()),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_earlier_version_wrote() {
        let s = Settings::parse(
            "{\r\n  \"Volume\": 106,\r\n  \"Muted\": false,\r\n  \"WhenFileEnds\": \"PlayNext\",\r\n  \
             \"LastFolder\": \"C:\\\\Users\\\\B\\u00FCro\\\\\\uD83C\\uDFAC\",\r\n  \"Language\": \"German\",\r\n  \
             \"WindowWidth\": 1120.5,\r\n  \"WindowHeight\": 670,\r\n  \"WindowLeft\": -8,\r\n  \
             \"WindowTop\": 38,\r\n  \"Maximized\": true,\r\n  \"AssociationPromptShown\": true\r\n}",
        );
        assert_eq!(s.volume, 106);
        assert_eq!(s.when_file_ends, EndAction::PlayNext);
        assert_eq!(s.last_folder.as_deref(), Some("C:\\Users\\Büro\\🎬"));
        assert_eq!(s.language, Language::German);
        assert_eq!((s.width, s.height, s.position), (1120.5, 670.0, Some((-8.0, 38.0))));
        assert!(s.maximized && s.association_prompt_shown && !s.muted);
    }

    #[test]
    fn survives_a_round_trip() {
        let s = Settings {
            volume: 150,
            muted: true,
            when_file_ends: EndAction::Repeat,
            last_folder: Some("D:\\a \"b\"\\ü".into()),
            language: Language::German,
            position: Some((10.0, -20.5)),
            ..Default::default()
        };
        assert_eq!(Settings::parse(&s.to_json()), s);
        assert_eq!(Settings::parse(&Settings::default().to_json()), Settings::default());
    }

    #[test]
    fn damage_never_costs_more_than_the_damaged_part() {
        for text in ["", "null", "[1,2]", "{", "{\"Volume\"", "{\"Volume\": NaN}"] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text}");
        }
        assert_eq!(Settings::parse("{\"Volume\": 50, \"Muted\": tru").volume, 50);
        assert_eq!(Settings::parse("{\"Volume\": 9000}").volume, MAX_VOLUME);
    }
}
