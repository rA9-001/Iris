//! Windows' own file dialogs, and files dropped on the window.

use super::player::app;
use crate::{
    engine, media,
    loc::{t, Key},
};
use std::{
    cell::Cell,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
};
use windows::{
    core::{implement, Interface, Ref, Result, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{HANDLE, HWND, POINTL, WAIT_OBJECT_0},
        System::{Com::*, Ole::*, SystemServices::MODIFIERKEYS_FLAGS, Threading::INFINITE},
        UI::{
            Shell::{Common::COMDLG_FILTERSPEC, *},
            WindowsAndMessaging::*,
        },
    },
};

/// Runs a file dialog on a thread of its own and keeps the window alive meanwhile. The
/// window's thread has text input switched off, and people type into these.
fn beside_window<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let dialog = std::thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = run();
        CoUninitialize();
        result
    });
    let done = [HANDLE(dialog.as_raw_handle())];
    let mut quit = None;
    unsafe {
        while MsgWaitForMultipleObjectsEx(Some(&done), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) != WAIT_OBJECT_0 {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    quit = Some(message.wParam);
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if let Some(code) = quit {
            PostQuitMessage(code.0 as i32);
        }
    }
    dialog.join().expect("file dialogs do not panic")
}

fn show(dialog: &IFileDialog, owner: isize, folder: Option<&Path>, filters: &[(&str, String)]) -> Result<PathBuf> {
    let text: Vec<_> = filters.iter().map(|(name, types)| (HSTRING::from(*name), HSTRING::from(types))).collect();
    let specs: Vec<_> = text
        .iter()
        .map(|(name, types)| COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(types.as_ptr()) })
        .collect();
    unsafe {
        dialog.SetFileTypes(&specs)?;
        if let Some(folder) = folder.filter(|f| f.is_dir()) {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_os_str()), None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        dialog.Show(Some(HWND(owner as _)))?;
        path_of(dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?)
    }
}

fn path_of(text: PWSTR) -> Result<PathBuf> {
    unsafe {
        let path = PathBuf::from(HSTRING::from_wide(text.as_wide()).to_os_string());
        CoTaskMemFree(Some(text.0.cast()));
        Ok(path)
    }
}

/// Asks for a file to play. None when the dialog is dismissed.
pub fn pick_video(owner: HWND, folder: Option<&str>) -> Option<PathBuf> {
    let (owner, folder) = (owner.0 as isize, folder.map(PathBuf::from));
    beside_window(move || unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(t(Key::OpenDialogTitle)));
        show(&dialog.cast().ok()?, owner, folder.as_deref(), &media::dialog_filters()).ok()
    })
}

/// Asks where to put a clip. Windows confirms before anything is overwritten.
pub fn pick_clip(owner: HWND, folder: Option<&Path>, name: &str) -> Option<PathBuf> {
    let (owner, folder, name) = (owner.0 as isize, folder.map(PathBuf::from), HSTRING::from(name));
    beside_window(move || unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(t(Key::TrimSaveClip)));
        let _ = dialog.SetFileName(&name);
        let _ = dialog.SetDefaultExtension(&HSTRING::from("mp4"));
        let filters = [(t(Key::TrimMp4Filter), "*.mp4".into()), (t(Key::FilterAll), "*.*".into())];
        show(&dialog.cast().ok()?, owner, folder.as_deref(), &filters).ok()
    })
}

// ----------------------------------------------------------------------
//  Drag and drop
// ----------------------------------------------------------------------

pub fn accept_drops(window: HWND) {
    let target: IDropTarget = DropTarget { file: Cell::new(None) }.into();
    unsafe {
        let _ = OleInitialize(None);
        let _ = RegisterDragDrop(window, &target);
    }
}

#[implement(IDropTarget)]
struct DropTarget {
    /// The file being held over the window, if it is one Iris plays.
    file: Cell<Option<PathBuf>>,
}

impl DropTarget {
    fn offer(&self, effect: *mut DROPEFFECT) {
        let file = self.file.take();
        // OLE passes a valid pointer to every one of these calls.
        unsafe { *effect = if file.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        self.file.set(file);
    }
}

fn dropped_file(data: &IDataObject) -> Option<PathBuf> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe {
        let mut medium = data.GetData(&format).ok()?;
        let files = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(files, u32::MAX, None);
        let found = (0..count).find_map(|i| {
            let mut name = vec![0u16; DragQueryFileW(files, i, None) as usize + 1];
            let length = DragQueryFileW(files, i, Some(&mut name)) as usize;
            let path = PathBuf::from(HSTRING::from_wide(&name[..length]).to_os_string());
            (media::is_supported(&path) && path.is_file()).then_some(path)
        });
        ReleaseStgMedium(&mut medium);
        found
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let file = data.as_ref().and_then(dropped_file);
        if file.is_some() {
            app().show_drop_hint(true);
            // The drop is a moment away; have the graphics driver ready for it.
            engine::warm_up_graphics();
        }
        self.file.set(file);
        self.offer(effect);
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.offer(effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.file.set(None);
        app().show_drop_hint(false);
        Ok(())
    }

    fn Drop(&self, _: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.offer(effect);
        app().show_drop_hint(false);
        if let Some(file) = self.file.take() {
            app().open(&file);
        }
        Ok(())
    }
}
