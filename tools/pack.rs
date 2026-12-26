//! Puts libvlc into Iris.exe. Run by `build.ps1`:
//!
//!   cargo run --release --example pack -- <exe> <libvlc folder> <finished exe>
//!
//! The format is described in `src/bundle.rs`, which reads it.

use std::{fs, path::Path};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{Storage::Compression::*, System::LibraryLoader::*},
};

/// Big enough to find what files have in common, small enough to have several at a time.
const BLOCK: usize = 8 << 20;

#[allow(dead_code)]
fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [exe, folder, finished] = &arguments[..] else { panic!("pack <exe> <libvlc folder> <finished exe>") };

    let mut files = Vec::new();
    collect(Path::new(folder), "", &mut files);
    // Plugins of the same kind share code, and share a name more than a folder.
    files.sort_by_cached_key(|(name, _)| name.rsplit('\\').next().unwrap().replace("access_output_", "access_"));
    let bundle = pack(&files, BLOCK);

    fs::copy(exe, finished).unwrap();
    unsafe {
        let update = BeginUpdateResourceW(&HSTRING::from(finished), false).unwrap();
        let (kind, name) = (PCWSTR(10 as _), w!("LIBVLC"));
        UpdateResourceW(update, kind, name, 0, Some(bundle.as_ptr().cast()), bundle.len() as u32).unwrap();
        EndUpdateResourceW(update, false).unwrap();
    }
    println!("{} files in {:.1} MB", files.len(), bundle.len() as f64 / 1048576.0);
}

fn collect(folder: &Path, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = format!("{prefix}{}", path.file_name().unwrap().to_str().unwrap());
        if path.is_dir() {
            collect(&path, &format!("{name}\\"), files);
        } else {
            files.push((name, fs::read(path).unwrap()));
        }
    }
}

pub fn pack(files: &[(String, Vec<u8>)], block_size: usize) -> Vec<u8> {
    let mut blocks = vec![Vec::new()];
    for (name, content) in files {
        if blocks.last().unwrap().len() >= block_size {
            blocks.push(Vec::new());
        }
        let block = blocks.last_mut().unwrap();
        for part in [name.as_bytes(), content] {
            block.extend((part.len() as u32).to_le_bytes());
            block.extend(part);
        }
    }
    let packed: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let running: Vec<_> = blocks.iter().map(|block| scope.spawn(|| compress(block))).collect();
        running.into_iter().map(|r| r.join().unwrap()).collect()
    });

    let mut out = (blocks.len() as u32).to_le_bytes().to_vec();
    for (packed, block) in packed.iter().zip(&blocks) {
        out.extend((packed.len() as u32).to_le_bytes());
        out.extend((block.len() as u32).to_le_bytes());
    }
    packed.iter().for_each(|p| out.extend(p));
    // FNV-1a. It only has to tell one build of libvlc from another.
    let id = out.iter().fold(0xcbf2_9ce4_8422_2325u64, |id, &b| (id ^ b as u64).wrapping_mul(0x100_0000_01b3));
    [&id.to_le_bytes()[..], &out].concat()
}

fn compress(data: &[u8]) -> Vec<u8> {
    let window = BLOCK as u32 * 4;
    let mut size = 0;
    unsafe {
        let mut handle = COMPRESSOR_HANDLE::default();
        CreateCompressor(COMPRESS_ALGORITHM_LZMS, None, &mut handle).unwrap();
        SetCompressorInformation(handle, COMPRESS_INFORMATION_CLASS_BLOCK_SIZE, (&raw const window).cast(), 4).unwrap();
        // The answer to an empty buffer is an error and the size it should have.
        let _ = Compress(handle, Some(data.as_ptr().cast()), data.len(), None, 0, &mut size);
        let mut out = vec![0u8; size];
        let to = out.as_mut_ptr().cast();
        Compress(handle, Some(data.as_ptr().cast()), data.len(), Some(to), out.len(), &mut size).unwrap();
        let _ = CloseCompressor(handle);
        out.truncate(size);
        out
    }
}
