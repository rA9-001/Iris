//! Copying a frame: libvlc writes a PNG, and this puts it on the clipboard.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    core::{Error, Result, HSTRING},
    Win32::{
        Foundation::{E_FAIL, GENERIC_READ, HANDLE},
        Graphics::{Gdi::*, Imaging::*},
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
            DataExchange::*,
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
            Ole::CF_DIB,
        },
    },
};

/// Where this process puts its nth snapshot until it has been copied.
pub fn file(number: u32) -> PathBuf {
    std::env::temp_dir().join(format!("iris-frame-{}-{number}.png", std::process::id()))
}

/// The other way round.
pub fn number(file: &str) -> Option<u32> {
    file.strip_suffix(".png")?.rsplit('-').next()?.parse().ok()
}

/// Decodes the snapshot, puts it on the clipboard and deletes the file. Runs on a worker.
pub fn copy(file: &Path) -> bool {
    let copied = unsafe { decode(file).and_then(|dib| put_on_clipboard(&dib)) }.is_ok();
    let _ = std::fs::remove_file(file);
    copied
}

/// The image as a clipboard bitmap: a header followed by bottom-up 32-bit rows.
unsafe fn decode(file: &Path) -> Result<Vec<u8>> {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let imaging: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let decoder = imaging.CreateDecoderFromFilename(
        &HSTRING::from(file.as_os_str()),
        None,
        GENERIC_READ,
        WICDecodeMetadataCacheOnDemand,
    )?;
    let image = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGR, &decoder.GetFrame(0)?)?;
    let (mut width, mut height) = (0, 0);
    image.GetSize(&mut width, &mut height)?;

    let stride = width as usize * 4;
    let mut rows = vec![0u8; stride * height as usize];
    image.CopyPixels(std::ptr::null(), stride as u32, &mut rows)?;

    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biSizeImage: rows.len() as u32,
        ..Default::default()
    };
    let mut dib = Vec::with_capacity(size_of_val(&header) + rows.len());
    dib.extend_from_slice(std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of_val(&header)));
    for row in rows.chunks_exact(stride).rev() {
        dib.extend_from_slice(row);
    }
    Ok(dib)
}

unsafe fn put_on_clipboard(dib: &[u8]) -> Result<()> {
    // The clipboard is shared, and another program can have it open for a moment, so one
    // refusal says nothing.
    let mut tries = 0;
    while let Err(error) = OpenClipboard(None) {
        tries += 1;
        if tries == 5 {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let result = (|| {
        EmptyClipboard()?;
        let memory = GlobalAlloc(GMEM_MOVEABLE, dib.len())?;
        let target = GlobalLock(memory);
        if target.is_null() {
            return Err(Error::from(E_FAIL));
        }
        std::ptr::copy_nonoverlapping(dib.as_ptr(), target.cast(), dib.len());
        let _ = GlobalUnlock(memory);
        // From here the memory belongs to the clipboard.
        SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(memory.0)))?;
        Ok(())
    })();
    let _ = CloseClipboard();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_are_told_apart_by_name() {
        assert_eq!(number(&file(12).to_string_lossy()), Some(12));
        assert_eq!(number("holiday.png"), None);
    }
}
