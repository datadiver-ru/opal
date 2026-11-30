//! Закрыть Опал и его мосты перед удалением файлов (Windows): запущенные
//! процессы держат открытыми базу и каталог Tor.
//!
//! Процесс считается Опалом только по пути к программе: `opal.exe`, рядом с
//! которым лежит `opal_ffi.dll`, и `lyrebird.exe` в папке `pt` такого Опала.
//! Чужой `lyrebird.exe` (например, Tor Browser) не трогаем.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE,
};

/// Это программа Опала: `opal.exe` рядом с движком.
pub fn is_opal(exe: &Path) -> bool {
    named(exe, "opal.exe") && exe.parent().is_some_and(|d| d.join("opal_ffi.dll").is_file())
}

/// Это мост Опала: `<папка Опала>\pt\lyrebird.exe`.
pub fn is_opal_bridge(exe: &Path) -> bool {
    named(exe, "lyrebird.exe")
        && exe.parent().is_some_and(|pt| named(pt, "pt") && pt.parent().is_some_and(|d| d.join("opal_ffi.dll").is_file()))
}

fn named(p: &Path, name: &str) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
}

/// Закрывает все копии Опала, потом их мосты. Возвращает, сколько процессов закрыто.
pub fn stop_opal() -> usize {
    stop(is_opal) + stop(is_opal_bridge)
}

/// Закрывает мосты только этой копии Опала (после «Расколоть камень»).
pub fn stop_own_bridges() -> usize {
    let Some(pt) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("pt"))) else { return 0 };
    stop(|exe| is_opal_bridge(exe) && exe.parent() == Some(pt.as_path()))
}

/// Закрывает процессы, путь к программе которых подходит под `pick`.
fn stop(pick: impl Fn(&Path) -> bool) -> usize {
    let me = std::process::id();
    let mut handles = Vec::new();
    for pid in processes() {
        if pid == me || pid == 0 {
            continue;
        }
        // SAFETY: обычный вызов WinAPI; нулевой дескриптор — процесс недоступен.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid) };
        if h.is_null() {
            continue;
        }
        if image(h).is_some_and(|p| pick(&p)) {
            // SAFETY: дескриптор открыт с правом PROCESS_TERMINATE.
            if unsafe { TerminateProcess(h, 1) } != 0 {
                handles.push(h);
                continue;
            }
        }
        // SAFETY: дескриптор получен из OpenProcess.
        unsafe { CloseHandle(h) };
    }
    let n = handles.len();
    for h in handles {
        // SAFETY: ждём завершения (до 5 с), чтобы файлы освободились, и закрываем дескриптор.
        unsafe {
            WaitForSingleObject(h, 5000);
            CloseHandle(h);
        }
    }
    n
}

fn processes() -> Vec<u32> {
    let mut out = Vec::new();
    // SAFETY: снимок процессов; закрывается ниже.
    let snap: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return out;
    }
    let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: e — корректно размеченная структура с dwSize.
    let mut ok = unsafe { Process32FirstW(snap, &mut e) };
    while ok != 0 {
        out.push(e.th32ProcessID);
        // SAFETY: то же.
        ok = unsafe { Process32NextW(snap, &mut e) };
    }
    // SAFETY: снимок получен выше.
    unsafe { CloseHandle(snap) };
    out
}

fn image(h: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: буфер на len символов.
    let ok = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_opal_programs_are_recognised() {
        let dir = std::env::temp_dir().join(format!("opal-procs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pt")).unwrap();
        assert!(!is_opal(&dir.join("opal.exe")), "без движка рядом — не Опал");
        std::fs::write(dir.join("opal_ffi.dll"), b"").unwrap();
        assert!(is_opal(&dir.join("Opal.EXE")));
        assert!(is_opal_bridge(&dir.join("pt").join("lyrebird.exe")));
        assert!(!is_opal_bridge(&dir.join("lyrebird.exe")), "мост не в pt — не наш");
        assert!(!is_opal_bridge(Path::new("C:\\Tor Browser\\Browser\\TorBrowser\\Tor\\PluggableTransports\\lyrebird.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
