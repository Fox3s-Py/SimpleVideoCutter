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
