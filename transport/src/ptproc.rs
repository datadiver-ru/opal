//! Процессы мостов (lyrebird), запущенные этим Опалом.
//!
//! Arti запускает программу моста и закрывает её, только когда та что-нибудь
//! напишет после того, как клиент Tor стал не нужен. Молчащий lyrebird так и
//! живёт до выхода из Опала: после неудачной ступени лестницы или после
//! перехода со Snowflake на свежий WebTunnel. Поэтому закрываем сами — и только
//! свои: дочерние процессы Опала с именем программы моста. Чужой lyrebird
//! (например, у Tor Browser) не наш ребёнок и не трогается.

use std::collections::HashSet;
use std::path::Path;

/// Мосты, запущенные Опалом на момент снимка.
#[derive(Clone, Debug, Default)]
pub struct PtProcesses {
    names: Vec<String>,
    pids: HashSet<u32>,
}

impl PtProcesses {
    /// Снимок: какие программы мостов из `binaries` сейчас запущены Опалом.
    pub fn snapshot<'a>(binaries: impl IntoIterator<Item = &'a Path>) -> Self {
        let mut names: Vec<String> = binaries.into_iter().filter_map(file_name).collect();
        names.sort();
        names.dedup();
        let pids = if names.is_empty() { HashSet::new() } else { own_children(&names).into_iter().collect() };
        Self { names, pids }
    }

    /// Сколько процессов в снимке.
    pub fn len(&self) -> usize {
        self.pids.len()
    }

    /// В снимке нет процессов.
    pub fn is_empty(&self) -> bool {
        self.pids.is_empty()
    }

    /// Мосты, появившиеся после этого снимка.
    pub fn newer(&self) -> Self {
        let now = own_children(&self.names);
        Self { names: self.names.clone(), pids: now.into_iter().filter(|p| !self.pids.contains(p)).collect() }
    }

    /// Закрывает процессы снимка, которые всё ещё живы и всё ещё наши (номер
    /// процесса мог достаться другой программе). Возвращает, сколько закрыто.
    pub fn stop(&self) -> usize {
        if self.pids.is_empty() {
            return 0;
        }
        let alive: HashSet<u32> = own_children(&self.names).into_iter().collect();
        self.pids.iter().filter(|p| alive.contains(p)).filter(|p| kill(**p)).count()
    }
}

fn file_name(p: &Path) -> Option<String> {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase())
}

#[cfg(windows)]
fn own_children(names: &[String]) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let me = std::process::id();
    let mut out = Vec::new();
    // SAFETY: снимок процессов; закрывается ниже.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return out;
    }
    let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: e — структура с заполненным dwSize.
    let mut ok = unsafe { Process32FirstW(snap, &mut e) };
    while ok != 0 {
        if e.th32ParentProcessID == me {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            if names.contains(&exe) {
                out.push(e.th32ProcessID);
            }
        }
        // SAFETY: то же.
        ok = unsafe { Process32NextW(snap, &mut e) };
    }
    // SAFETY: снимок получен выше.
    unsafe { CloseHandle(snap) };
    out
}

#[cfg(windows)]
fn kill(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: обычный вызов WinAPI; нулевой дескриптор — процесс недоступен.
    let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if h.is_null() {
        return false;
    }
    // SAFETY: дескриптор открыт с правом PROCESS_TERMINATE и закрывается сразу после.
    unsafe {
        let ok = TerminateProcess(h, 1) != 0;
        CloseHandle(h);
        ok
    }
}

/// Linux и Android: /proc/<pid>/stat — «pid (имя) состояние ppid …». Имя там
/// обрезано до 15 байт, поэтому сравниваем с таким же обрезанным.
#[cfg(unix)]
fn own_children(names: &[String]) -> Vec<u32> {
    let me = std::process::id();
    let short: Vec<&str> = names.iter().map(|n| &n[..n.len().min(15)]).collect();
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else { continue };
        let comm = stat[open + 1..close].to_lowercase();
        let ppid = stat[close + 1..].split_whitespace().nth(1).and_then(|s| s.parse::<u32>().ok());
        if ppid == Some(me) && short.iter().any(|n| *n == comm) {
            out.push(pid);
        }
    }
    out
}

#[cfg(unix)]
fn kill(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: сигнал своему дочернему процессу; lyrebird по SIGTERM выходит сам.
    unsafe { libc::kill(pid, libc::SIGTERM) == 0 }
}

#[cfg(not(any(windows, unix)))]
fn own_children(_: &[String]) -> Vec<u32> {
    Vec::new()
}

#[cfg(not(any(windows, unix)))]
fn kill(_: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Долгоживущий дочерний процесс, похожий на мост: запускается копия
    /// системной программы под своим именем.
    fn fake_bridge(dir: &Path) -> (PathBuf, std::process::Child) {
        #[cfg(windows)]
        let (src, name, args) = (PathBuf::from(r"C:\Windows\System32\PING.EXE"), "fakebridge.exe", vec!["-n", "60", "127.0.0.1"]);
        #[cfg(unix)]
        let (src, name, args) = (PathBuf::from("/bin/sleep"), "fakebridge", vec!["60"]);
        let exe = dir.join(name);
        std::fs::copy(&src, &exe).unwrap();
        let child = Command::new(&exe).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        (exe, child)
    }

    #[test]
    fn stops_only_own_bridges_from_the_snapshot() {
        let dir = std::env::temp_dir().join(format!("opal-ptproc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, mut old) = fake_bridge(&dir);
        let before = PtProcesses::snapshot([exe.as_path()]);
        assert_eq!(before.len(), 1, "свой мост виден в снимке");

        // «Новый» мост после снимка в старый снимок не попадает.
        let mut new = Command::new(&exe)
            .args(if cfg!(windows) { vec!["-n", "60", "127.0.0.1"] } else { vec!["60"] })
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert_eq!(before.newer().len(), 1);

        assert_eq!(before.stop(), 1);
        let t = Instant::now();
        while old.try_wait().unwrap().is_none() {
            assert!(t.elapsed() < Duration::from_secs(5), "старый мост не закрылся");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(new.try_wait().unwrap().is_none(), "новый мост жив");
        assert_eq!(before.stop(), 0, "повторно закрывать нечего");

        let _ = new.kill();
        let _ = new.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn foreign_names_are_ignored() {
        let none = PtProcesses::snapshot([Path::new("/nowhere/not-a-bridge-at-all.exe")]);
        assert!(none.is_empty());
        assert_eq!(none.stop(), 0);
    }
}
