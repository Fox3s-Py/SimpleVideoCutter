//! То немногое, что нужно от Windows напрямую.
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(w: isize) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(f: u32, h: isize) -> isize;
    fn CloseClipboard() -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(f: u32, n: usize) -> isize;
    fn GlobalLock(h: isize) -> *mut u8;
    fn GlobalUnlock(h: isize) -> i32;
    fn GlobalFree(h: isize) -> isize;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(w: isize, attr: u32, v: *const u32, n: u32) -> i32;
}
/// Заголовок окна в цвет программы. На Windows 10 цвет задать нельзя, там он просто тёмный.
pub fn dark_title(w: &impl raw_window_handle::HasWindowHandle) {
    let Ok(h) = w.window_handle() else { return };
    if let raw_window_handle::RawWindowHandle::Win32(h) = h.as_raw() {
        // Тёмный режим, цвет заголовка, цвет рамки, цвет текста (порядок байтов BGR).
        for (attr, v) in [(20u32, 1u32), (35, 0x000F0F0F), (34, 0x002A2A2A), (36, 0x00B4B4B4)] {
            unsafe { DwmSetWindowAttribute(h.hwnd.get(), attr, &v, 4) };
        }
    }
}

/// Кладёт сам файл в буфер обмена: в Discord или Telegram его остаётся вставить через Ctrl+V.
pub fn copy_file(p: &Path) -> bool {
    // DROPFILES: смещение списка, точка, флаг, признак UTF-16, затем пути с двойным нулём в конце.
    let mut d: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|x| x.to_le_bytes()).collect();
    d.extend(p.as_os_str().encode_wide().chain([0, 0]).flat_map(|c| c.to_le_bytes()));
    unsafe {
        let h = GlobalAlloc(0x0002, d.len());
        if h == 0 {
            return false;
        }
        let m = GlobalLock(h);
        if m.is_null() {
            GlobalFree(h);
            return false;
        }
        std::ptr::copy_nonoverlapping(d.as_ptr(), m, d.len());
        GlobalUnlock(h);
        if OpenClipboard(0) == 0 {
            GlobalFree(h);
            return false;
        }
        EmptyClipboard();
        const CF_HDROP: u32 = 15;
        let ok = SetClipboardData(CF_HDROP, h) != 0;
        if !ok {
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}

/// Открывает папку и выделяет файл.
pub fn reveal(p: &Path) {
    use std::os::windows::process::CommandExt;
    // Проводник разбирает строку сам, обычное экранирование аргументов он не понимает.
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowStationW(n: *const u16, f: u32, a: u32, s: *const u8) -> isize;
        fn SetProcessWindowStation(h: isize) -> i32;
        fn GetClipboardData(f: u32) -> isize;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn DragQueryFileW(h: isize, i: u32, b: *mut u16, n: u32) -> u32;
    }
    /// Проверяем в отдельной оконной станции: у неё свой буфер обмена, настоящий не трогаем.
    #[test]
    fn file_lands_in_clipboard() {
        unsafe {
            let w = CreateWindowStationW(std::ptr::null(), 0, 0x37F, std::ptr::null());
            assert!(w != 0 && SetProcessWindowStation(w) != 0);
            let p = Path::new(r"C:\Видео\мой ролик 1.mp4");
            assert!(copy_file(p));
            assert!(OpenClipboard(0) != 0);
            let h = GetClipboardData(15);
            assert!(h != 0);
            assert_eq!(DragQueryFileW(h, u32::MAX, std::ptr::null_mut(), 0), 1);
            let mut b = [0u16; 300];
            let n = DragQueryFileW(h, 0, b.as_mut_ptr(), 300) as usize;
            assert_eq!(String::from_utf16_lossy(&b[..n]), p.to_str().unwrap());
            CloseClipboard();
        }
    }
}
