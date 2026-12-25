//! The media files beside the open one, in Explorer's order.

use crate::media;
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
};
use windows::{core::HSTRING, Win32::UI::Shell::StrCmpLogicalW};

#[derive(Default)]
pub struct Folder {
    pub path: PathBuf,
    pub files: Vec<PathBuf>,
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

impl Folder {
    /// Lists a folder. An unreadable one is simply empty: the arrows do not appear.
    pub fn scan(path: PathBuf) -> Self {
        let mut files: Vec<(HSTRING, PathBuf)> = std::fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| media::is_supported(Path::new(&e.file_name())) && !e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| (HSTRING::from(e.file_name().as_os_str()), e.path()))
            .collect();
        // Explorer's natural sort: "clip2" comes before "clip10".
        files.sort_by(|a, b| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0).then(Ordering::Equal));
        Self { path, files: files.into_iter().map(|f| f.1).collect() }
    }

    pub fn is(&self, folder: &Path) -> bool {
        same(&self.path, folder)
    }

    pub fn index_of(&self, file: &Path) -> Option<usize> {
        self.files.iter().position(|f| same(f, file))
    }

    /// The file `delta` places from `file`. Stops at the ends rather than wrapping.
    pub fn neighbour(&self, file: &Path, delta: isize) -> Option<&PathBuf> {
        self.files.get(self.index_of(file)?.checked_add_signed(delta)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_media_in_explorer_order_and_stops_at_the_ends() {
        let dir = std::env::temp_dir().join(format!("iris-folder-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub.mp4")).unwrap();
        for name in ["clip10.mp4", "clip2.MP4", "clip1.mkv", "notes.txt"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let folder = Folder::scan(dir.clone());
        let names: Vec<_> = folder.files.iter().map(|f| f.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["clip1.mkv", "clip2.MP4", "clip10.mp4"]);

        assert_eq!(folder.neighbour(&dir.join("CLIP2.mp4"), 1), Some(&dir.join("clip10.mp4")));
        assert_eq!(folder.neighbour(&dir.join("clip1.mkv"), -1), None);
        assert_eq!(folder.neighbour(&dir.join("clip10.mp4"), 1), None);
        assert_eq!(folder.neighbour(&dir.join("gone.mp4"), 1), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
