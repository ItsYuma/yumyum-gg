//! Modal error dialogs for failures that have no console to print to.

/// Shows a modal error dialog. No-op off Windows, where stderr is enough.
pub fn show_error_dialog(title: &str, message: &str) {
    #[cfg(windows)]
    {
        show_error_dialog_win32(title, message);
    }
    #[cfg(not(windows))]
    {
        let _ = (title, message);
    }
}

#[cfg(windows)]
fn show_error_dialog_win32(title: &str, message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };

    let title = wide_null(title);
    let message = wide_null(message);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

/// Opens a native file picker for a `.json` or `.json.gz` draft matrix.
/// Returns `None` when the dialog is cancelled or the platform has no picker.
pub fn open_draft_matrix_file() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        open_draft_matrix_file_win32()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn open_draft_matrix_file_win32() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;

    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let filter = wide_filter(&["Draft matrix", "*.json.gz;*.json", "All files", "*.*"]);
    let title = wide_null("Import draft matrix");
    let mut file = vec![0_u16; 32 * 1024];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: std::ptr::null_mut(),
        hInstance: std::ptr::null_mut(),
        lpstrFilter: filter.as_ptr(),
        lpstrCustomFilter: std::ptr::null_mut(),
        nMaxCustFilter: 0,
        nFilterIndex: 1,
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrFileTitle: std::ptr::null_mut(),
        nMaxFileTitle: 0,
        lpstrInitialDir: std::ptr::null_mut(),
        lpstrTitle: title.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY,
        nFileOffset: 0,
        nFileExtension: 0,
        lpstrDefExt: std::ptr::null(),
        lCustData: 0,
        lpfnHook: None,
        lpTemplateName: std::ptr::null(),
        pvReserved: std::ptr::null_mut(),
        dwReserved: 0,
        FlagsEx: 0,
    };
    let chosen = unsafe { GetOpenFileNameW(&mut dialog) };
    if chosen == 0 {
        return None;
    }
    let end = file
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(file.len());
    let path = String::from_utf16_lossy(&file[..end]);
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(windows)]
fn wide_filter(parts: &[&str]) -> Vec<u16> {
    let mut wide = Vec::new();
    for part in parts {
        wide.extend(wide_null(part));
    }
    wide.push(0);
    wide
}

#[cfg(windows)]
fn wide_null(text: &str) -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
