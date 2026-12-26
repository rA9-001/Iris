//! The copy of libvlc that travels inside Iris.exe.
//!
//! Windows can only load a DLL from a file, so the first start unpacks it, once, into
//! `%LOCALAPPDATA%\Iris`. Every later start finds it there and never touches the packed
//! copy. The folder is named after the content: another version of Iris with the same libvlc
//! uses the same one, and one with a different libvlc makes its own and clears the old away.
//!
//! `tools/pack.rs` writes the bundle: an id and the number of blocks, a packed and unpacked
//! size for each block, then the blocks. A block is a run of whole files, compressed
//! together, so that every block can be unpacked and written on a thread of its own.

use crate::settings;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Storage::Compression::*,
        System::LibraryLoader::{FindResourceW, LoadResource, LockResource, SizeofResource},
    },
};

pub const RESOURCE: PCWSTR = w!("LIBVLC");
/// `RT_RCDATA`: resource data in no format Windows knows.
pub const RESOURCE_KIND: PCWSTR = PCWSTR(10 as _);

/// The bundle inside this exe. A plain `cargo build` has none.
fn bundle() -> Option<&'static [u8]> {
    unsafe {
        let found = FindResourceW(None, RESOURCE, RESOURCE_KIND);
        if found.is_invalid() {
            return None;
        }
        let data = LockResource(LoadResource(None, found).ok()?);
        (!data.is_null()).then(|| std::slice::from_raw_parts(data.cast(), SizeofResource(None, found) as usize))
    }
}

fn home() -> Option<PathBuf> {
    settings::profile().or_else(|| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Iris")))
}

/// The folder with this exe's libvlc, unpacked first if it is not there yet. None if the exe
/// carries none, or it cannot be written.
pub fn folder() -> Option<PathBuf> {
    let bundle = bundle()?;
    let home = home()?;
    let folder = home.join(format!("libvlc-{:016x}", u64::from_le_bytes(bundle.get(..8)?.try_into().ok()?)));
    if ["libvlc.dll", "libvlccore.dll", r"plugins\plugins.dat"].iter().all(|f| folder.join(f).exists()) {
        return Some(folder);
    }
    // Something may have deleted a part of it. All of it goes then, and comes back whole.
    clear(&home, Path::new(""));
    // Under another name until it is complete, so a start that is cut short leaves nothing
    // that looks finished.
    let unfinished = home.join(format!("unpacking-{}", std::process::id()));
    let done = unpack(bundle, &unfinished).and_then(|_| rename(&unfinished, &folder));
    clear(&home, &folder);
    (done.is_ok() || folder.exists()).then_some(folder)
}

/// A virus scanner holds on to files it has just seen written, and a folder with an open
/// file in it cannot be renamed.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..100 {
        if fs::rename(from, to).is_ok() || to.exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    fs::rename(from, to)
}

/// Deletes every unpacked libvlc except `keep`.
fn clear(home: &Path, keep: &Path) {
    for entry in fs::read_dir(home).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        if path == keep || !(name.starts_with("libvlc-") || name.starts_with("unpacking-")) {
            continue;
        }
        // Renaming fails while a running Iris uses it, and then it stays whole.
        let going = home.join(format!("unpacking-{name}"));
        if fs::rename(&path, &going).is_ok() {
            let _ = fs::remove_dir_all(going);
        }
    }
}

/// Part of `Iris.exe --remove`.
pub fn remove() {
    if let Some(home) = home() {
        clear(&home, Path::new(""));
        // Only goes if nothing else is in it.
        let _ = fs::remove_dir(home);
    }
}

fn damaged() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn take<'a>(data: &mut &'a [u8], length: usize) -> io::Result<&'a [u8]> {
    let (head, tail) = data.split_at_checked(length).ok_or_else(damaged)?;
    *data = tail;
    Ok(head)
}

fn number(data: &mut &[u8]) -> io::Result<usize> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into().unwrap()) as usize)
}

fn unpack(mut bundle: &[u8], folder: &Path) -> io::Result<()> {
    take(&mut bundle, 8)?;
    let mut sizes = Vec::new();
    for _ in 0..number(&mut bundle)? {
        sizes.push((number(&mut bundle)?, number(&mut bundle)?));
    }
    std::thread::scope(|scope| {
        let mut blocks = Vec::new();
        for (packed, size) in sizes {
            let block = take(&mut bundle, packed)?;
            blocks.push(scope.spawn(move || write_files(&decompress(block, size)?, folder)));
        }
        blocks.into_iter().try_for_each(|b| b.join().unwrap_or_else(|_| Err(damaged())))
    })
}

fn write_files(mut block: &[u8], folder: &Path) -> io::Result<()> {
    while !block.is_empty() {
        let length = number(&mut block)?;
        let name = std::str::from_utf8(take(&mut block, length)?).map_err(|_| damaged())?;
        let size = number(&mut block)?;
        let file = folder.join(name);
        fs::create_dir_all(file.parent().ok_or_else(damaged)?)?;
        fs::write(file, take(&mut block, size)?)?;
    }
    Ok(())
}

fn decompress(packed: &[u8], size: usize) -> io::Result<Vec<u8>> {
    let mut out = vec![0u8; size];
    let mut written = 0;
    unsafe {
        let mut handle = DECOMPRESSOR_HANDLE::default();
        CreateDecompressor(COMPRESS_ALGORITHM_LZMS, None, &mut handle)?;
        let (from, to) = (packed.as_ptr().cast(), out.as_mut_ptr().cast());
        let result = Decompress(handle, Some(from), packed.len(), Some(to), size, Some(&mut written));
        let _ = CloseDecompressor(handle);
        result?;
    }
    if written == size { Ok(out) } else { Err(damaged()) }
}

#[cfg(test)]
#[path = "../tools/pack.rs"]
mod pack;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_what_was_packed() {
        let folder = std::env::temp_dir().join(format!("iris-bundle-test-{}", std::process::id()));
        let files: Vec<(String, Vec<u8>)> = vec![
            ("libvlc.dll".into(), (0..300_000u32).flat_map(|n| (n / 7).to_le_bytes()).collect()),
            (r"plugins\codec\one.dll".into(), b"one".repeat(5000)),
            (r"plugins\codec\empty.dll".into(), Vec::new()),
            (r"plugins\plugins.dat".into(), b"cache".to_vec()),
        ];
        let bundle = pack::pack(&files, 100_000);
        unpack(&bundle, &folder).unwrap();
        for (name, content) in &files {
            assert_eq!(&fs::read(folder.join(name)).unwrap(), content, "{name}");
        }
        assert_ne!(bundle[..8], pack::pack(&files[1..], 100_000)[..8], "the id follows the content");
        fs::remove_dir_all(&folder).unwrap();

        // A download that broke off has to fail, not crash or leave half a file unnoticed.
        for length in [0, 7, 11, 20, bundle.len() / 2, bundle.len() - 1] {
            assert!(unpack(&bundle[..length], &folder).is_err(), "{length} bytes");
            let _ = fs::remove_dir_all(&folder);
        }
    }

    #[test]
    fn clears_only_what_it_made() {
        let home = std::env::temp_dir().join(format!("iris-clear-test-{}", std::process::id()));
        for name in ["libvlc-1", "libvlc-2", "unpacking-77", "something-else"] {
            fs::create_dir_all(home.join(name)).unwrap();
            fs::write(home.join(name).join("file"), "x").unwrap();
        }
        fs::write(home.join("settings.json"), "{}").unwrap();
        clear(&home, &home.join("libvlc-2"));
        let mut left: Vec<_> = fs::read_dir(&home).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["libvlc-2", "settings.json", "something-else"]);
        fs::remove_dir_all(home).unwrap();
    }
}
