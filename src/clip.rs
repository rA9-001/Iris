//! Writes a time range of a video out as a new file.
//!
//! This is Windows' own editing pipeline, the one the built-in player trims with: hardware
//! accelerated, and nothing to ship alongside. libvlc could copy a range without encoding,
//! but a copy has to begin at a keyframe, which put up to six unwanted seconds in front of
//! a ten second clip. Re-encoding with precise trimming lands on the frame.

use crate::loc::{t, tf, Key};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};
use windows::{
    core::{Error, HRESULT, HSTRING},
    Foundation::TimeSpan,
    Media::{
        Editing::{MediaClip, MediaComposition, MediaTrimmingPreference},
        MediaProperties::MediaEncodingProfile,
        Transcoding::TranscodeFailureReason,
    },
    Storage::{CreationCollisionOption, StorageFile, StorageFolder},
    Win32::System::{
        Com::{CoInitializeEx, COINIT_MULTITHREADED},
        SystemInformation::{VerSetConditionMask, VerifyVersionInfoW, OSVERSIONINFOEXW, VER_BUILDNUMBER},
    },
};

use windows_future::{AsyncOperationProgressHandler, AsyncStatus, IAsyncOperationWithProgress};

/// Shortest clip worth writing, in milliseconds.
pub const MINIMUM_MS: f64 = 300.0;

/// The editing API arrived in Windows 10 2004. Older builds still play.
pub fn is_supported() -> bool {
    const GREATER_EQUAL: u8 = 3;
    let mut wanted = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
        dwBuildNumber: 19041,
        ..Default::default()
    };
    unsafe {
        let mask = VerSetConditionMask(0, VER_BUILDNUMBER, GREATER_EQUAL);
        VerifyVersionInfoW(&mut wanted, VER_BUILDNUMBER, mask).is_ok()
    }
}

/// The containers Windows can write as well as read. It cuts a clip out of an MKV or a WebM
/// happily, but only into an MP4.
const WRITABLE: [&str; 10] = ["mp4", "m4v", "mov", "3gp", "wmv", "mp3", "m4a", "aac", "flac", "wma"];

/// `holiday (clip).mp4` next to the original, without clobbering anything.
pub fn suggest_name(source: &Path) -> String {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let extension = source
        .extension()
        .map(|e| e.to_string_lossy())
        .filter(|e| WRITABLE.iter().any(|w| e.eq_ignore_ascii_case(w)))
        .unwrap_or("mp4".into());
    let word = t(Key::ClipWord);
    let name = |n: u32| match n {
        1 => format!("{stem} ({word}).{extension}"),
        n => format!("{stem} ({word} {n}).{extension}"),
    };
    (1..).map(name).find(|n| !source.with_file_name(n).exists()).expect("some number is free")
}

pub enum Outcome {
    Saved,
    Cancelled,
    /// With the reason, in the user's language.
    Failed(String),
}

type Render = IAsyncOperationWithProgress<TranscodeFailureReason, f64>;

/// Cancels a running export when asked to, or when it is dropped.
pub struct Cancel(mpsc::Sender<()>);

impl Cancel {
    pub fn cancel(&self) {
        let _ = self.0.send(());
    }
}

pub struct Job {
    pub source: PathBuf,
    pub destination: PathBuf,
    /// Milliseconds.
    pub start: f64,
    pub end: f64,
}

impl Job {
    /// Renders on a worker. `progress` gets 0-100, `done` is called exactly once; both run
    /// on other threads.
    pub fn start(
        self,
        progress: impl Fn(f64) + Send + 'static,
        done: impl FnOnce(Outcome) + Send + 'static,
    ) -> Cancel {
        let (cancel, cancelled) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let outcome = self.render(progress, cancelled);
            if !matches!(outcome, Ok(Outcome::Saved)) && !self.same_file() {
                // A half-written clip is worse than none: it looks like a real file.
                let _ = std::fs::remove_file(&self.destination);
            }
            done(outcome.unwrap_or_else(|e| Outcome::Failed(e.message())));
        });
        Cancel(cancel)
    }

    fn same_file(&self) -> bool {
        self.source.to_string_lossy().to_lowercase() == self.destination.to_string_lossy().to_lowercase()
    }

    fn render(
        &self,
        progress: impl Fn(f64) + Send + 'static,
        cancelled: mpsc::Receiver<()>,
    ) -> windows::core::Result<Outcome> {
        if self.same_file() {
            return Ok(Outcome::Failed(t(Key::ExportSameFile).into()));
        }
        let source = StorageFile::GetFileFromPathAsync(&HSTRING::from(self.source.as_os_str()))?.join()?;
        let clip = MediaClip::CreateFromFileAsync(&source)?.join()?;

        const TICKS: f64 = 10_000.0;
        let total = clip.OriginalDuration()?.Duration;
        let start = ((self.start * TICKS) as i64).clamp(0, total);
        let end = ((self.end * TICKS) as i64).clamp(0, total);
        if ((end - start) as f64) < MINIMUM_MS * TICKS {
            return Ok(Outcome::Failed(t(Key::ExportTooShort).into()));
        }
        clip.SetTrimTimeFromStart(TimeSpan { Duration: start })?;
        clip.SetTrimTimeFromEnd(TimeSpan { Duration: total - end })?;
        let composition = MediaComposition::new()?;
        composition.Clips()?.Append(&clip)?;

        // Created only once the inputs are known good, so a failed export leaves no empty
        // file where a clip was expected.
        let folder = self.destination.parent().unwrap_or(Path::new(""));
        let name = self.destination.file_name().unwrap_or_default();
        let target = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(folder.as_os_str()))?
            .join()?
            .CreateFileAsync(&HSTRING::from(name), CreationCollisionOption::ReplaceExisting)?
            .join()?;

        // The source's own encoding keeps the clip at the quality it was captured at. Only
        // while the container stays the same: an MKV profile cannot describe an MP4.
        let same_container = self.source.extension().map(|e| e.to_ascii_lowercase())
            == self.destination.extension().map(|e| e.to_ascii_lowercase());
        let profile = same_container
            .then(|| MediaEncodingProfile::CreateFromFileAsync(&source)?.join())
            .and_then(Result::ok);

        let precise = MediaTrimmingPreference::Precise;
        let render: Render = match profile {
            Some(profile) => composition.RenderToFileWithProfileAsync(&target, precise, &profile)?,
            None => composition.RenderToFileWithTrimmingPreferenceAsync(&target, precise)?,
        };
        render.SetProgress(&AsyncOperationProgressHandler::new(move |_, percent| {
            progress(*percent);
            Ok(())
        }))?;

        // Woken by a cancel; polling the status in between is cheap next to an encode.
        let pause = std::time::Duration::from_millis(30);
        let mut asked = false;
        while render.Status()? == AsyncStatus::Started {
            if !asked && cancelled.recv_timeout(pause).is_ok() {
                asked = true;
                render.Cancel()?;
            } else if asked {
                std::thread::sleep(pause);
            }
        }
        match render.Status()? {
            AsyncStatus::Canceled => Ok(Outcome::Cancelled),
            AsyncStatus::Error => Err(Error::from(render.ErrorCode().unwrap_or(HRESULT(-1)))),
            _ => Ok(match render.GetResults()? {
                TranscodeFailureReason::None => Outcome::Saved,
                reason => {
                    let reason = match reason {
                        TranscodeFailureReason::InvalidProfile => "InvalidProfile",
                        TranscodeFailureReason::CodecNotFound => "CodecNotFound",
                        _ => "Unknown",
                    };
                    Outcome::Failed(tf(Key::ExportWriteFailed, &[reason]))
                }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_avoid_files_that_exist() {
        let _turn = crate::loc::LANGUAGE_TURN.lock();
        let dir = std::env::temp_dir().join(format!("iris-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("my.holiday.mp4");
        assert_eq!(suggest_name(&source), "my.holiday (clip).mp4");
        std::fs::write(dir.join("my.holiday (clip).mp4"), "").unwrap();
        assert_eq!(suggest_name(&source), "my.holiday (clip 2).mp4");
        assert_eq!(suggest_name(&dir.join("a.MOV")), "a (clip).MOV");
        assert_eq!(suggest_name(&dir.join("a.mkv")), "a (clip).mp4", "Windows cannot write MKV");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn this_windows_can_trim() {
        assert!(is_supported());
    }
}
