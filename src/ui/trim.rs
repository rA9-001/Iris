//! Trimming: pick a range on the timeline and write it out as its own file.

use super::{
    draw::{EXPORT, LAYOUT, TIME},
    files,
    player::{message_box, Player, Screen, TIMER_EXPORT, WM_EXPORTED, WM_PROGRESS},
};
use crate::{
    clip::{self, Cancel, Job, Outcome},
    loc::{number, t, tf, Key},
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Milliseconds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Range {
    pub start: f64,
    pub end: f64,
}

/// Grabbing ten seconds out of something longer is the point, so that is what is offered,
/// around wherever playback already is. The whole file would mean dragging both ends far.
const OFFERED: f64 = 10_000.0;
/// Files this short are selected outright.
const WHOLE_BELOW: f64 = 25_000.0;

impl Range {
    fn around(here: f64, length: f64) -> Self {
        if length <= WHOLE_BELOW {
            return Self { start: 0.0, end: length };
        }
        let start = (here - OFFERED / 2.0).clamp(0.0, length - OFFERED);
        Self { start, end: start + OFFERED }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Running,
    Saved,
    Cancelled,
}

/// A clip being written, or just finished and still saying so.
pub struct Export {
    cancel: Cancel,
    pub phase: Phase,
    pub percent: f64,
    pub detail: String,
    file_name: String,
    /// Playback was stopped for this and goes on afterwards.
    resume: bool,
}

impl Export {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Player {
    pub fn set_trim(&self, on: bool) {
        if on == self.trim.get().is_some() {
            return;
        }
        if on {
            if !self.is_seekable() {
                return self.flash_text(t(Key::TrimNothingToTrim));
            }
            if !clip::is_supported() {
                let text = format!("{}\n\n{}", t(Key::TrimNeedsNewerWindows), t(Key::TrimWorksElsewhere));
                return self.modal(|| message_box(self.hwnd, &text, false));
            }
            let range = Range::around(self.position(), self.length.get());
            self.trim.set(Some(range));
            self.seek(range.start);
        } else {
            self.trim.set(None);
        }
        self.hide_tip();
        self.redraw(LAYOUT);
        self.show_chrome();
    }

    pub fn drag_edge(&self, start: bool, to: f64) {
        let Some(mut range) = self.trim.get() else { return };
        if start {
            range.start = to.clamp(0.0, (range.end - clip::MINIMUM_MS).max(0.0));
        } else {
            range.end = to.clamp((range.start + clip::MINIMUM_MS).min(self.length.get()), self.length.get());
        }
        self.trim.set(Some(range));
        // Show the frame under the handle: picking a cut blind is guesswork.
        self.seek(if start { range.start } else { range.end });
        self.redraw(TIME);
    }

    /// Sets one end of the range to where playback is.
    pub fn set_edge_here(&self, start: bool) {
        let Some(mut range) = self.trim.get() else { return };
        let here = self.position();
        if start {
            if here > range.end - clip::MINIMUM_MS {
                return self.flash_text(t(Key::TrimTooCloseToEnd));
            }
            range.start = here;
        } else {
            if here < range.start + clip::MINIMUM_MS {
                return self.flash_text(t(Key::TrimTooCloseToStart));
            }
            range.end = here;
        }
        self.trim.set(Some(range));
        self.redraw(TIME);
        self.flash_text(t(if start { Key::TrimStartSet } else { Key::TrimEndSet }));
    }

    pub fn save_clip(&self) {
        if self.dialog_open.get() {
            return;
        }
        let (Some(range), Some(source)) = (self.trim.get(), self.path.borrow().clone()) else { return };
        let name = clip::suggest_name(&source);
        let Some(destination) = self.modal(|| files::pick_clip(self.hwnd, source.parent(), &name)) else { return };
        // The dialog was open for a while, and another Iris may have handed over a file.
        if self.trim.get() != Some(range) || self.path.borrow().as_deref() != Some(&source) {
            return;
        }

        // Decoding for the screen at the same time would only make both slower.
        let resume = self.screen.get() == Screen::Media && self.wanted.get();
        if resume {
            self.set_wanted(false);
        }
        let file_name = destination.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let seconds = number((range.end - range.start) / 1000.0, 1);
        let post = self.poster();
        let job = Job { source, destination, start: range.start, end: range.end };
        let cancel = job.start(
            move |percent| post(WM_PROGRESS, (percent * 10.0) as isize),
            move |outcome| post(WM_EXPORTED, Box::into_raw(Box::new(outcome)) as isize),
        );
        *self.export.borrow_mut() = Some(Export {
            cancel,
            phase: Phase::Running,
            percent: 0.0,
            detail: tf(Key::ExportDetail, &[&seconds, &file_name]),
            file_name,
            resume,
        });
        self.redraw(LAYOUT | EXPORT);
        self.show_chrome();
    }

    pub fn cancel_export(&self) {
        if let Some(export) = self.export.borrow().as_ref() {
            export.cancel();
        }
    }

    pub fn on_progress(&self, percent: f64) {
        if let Some(export) = self.export.borrow_mut().as_mut() {
            export.percent = percent.clamp(0.0, 100.0);
        }
        self.redraw_progress();
    }

    pub fn on_exported(&self, outcome: Outcome) {
        let stay = {
            let mut export = self.export.borrow_mut();
            let Some(export) = export.as_mut() else { return };
            match outcome {
                Outcome::Saved => {
                    export.phase = Phase::Saved;
                    export.percent = 100.0;
                    export.detail = std::mem::take(&mut export.file_name);
                    Some(900)
                }
                Outcome::Cancelled => {
                    export.phase = Phase::Cancelled;
                    export.detail.clear();
                    Some(600)
                }
                Outcome::Failed(_) => None,
            }
        };
        self.redraw(LAYOUT | EXPORT);
        if let Some(ms) = stay {
            // Long enough to be read, then out of the way.
            unsafe { SetTimer(Some(self.hwnd), TIMER_EXPORT, ms, None) };
        } else {
            self.finish_export();
            if let Outcome::Failed(reason) = outcome {
                let text = format!("{}\n\n{reason}", t(Key::ExportFailed));
                self.modal(|| message_box(self.hwnd, &text, true));
            }
        }
    }

    pub fn finish_export(&self) {
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_EXPORT) };
        let Some(export) = self.export.take() else { return };
        // After a cancelled or failed export the range is still there to try again.
        if export.phase == Phase::Saved {
            self.set_trim(false);
        }
        if export.resume {
            self.set_wanted(true);
        }
        self.redraw(LAYOUT | EXPORT);
        self.show_chrome();
        if let Some(next) = self.waiting.take() {
            self.open(&next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_offered_around_the_playhead_and_inside_the_file() {
        let range = |start, end| Range { start, end };
        assert_eq!(Range::around(60_000.0, 120_000.0), range(55_000.0, 65_000.0));
        assert_eq!(Range::around(1_000.0, 120_000.0), range(0.0, 10_000.0));
        assert_eq!(Range::around(119_000.0, 120_000.0), range(110_000.0, 120_000.0));
        assert_eq!(Range::around(9_000.0, 20_000.0), range(0.0, 20_000.0));
    }
}
