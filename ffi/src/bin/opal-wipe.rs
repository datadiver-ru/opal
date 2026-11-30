//! `opal-wipe.exe --wipe-all --yes [--data=<папка>]` — уничтожение данных Опала
//! на этом компьютере по договору камней (см. ffi/src/wipe.rs).
//!
//! Без окна и без вопросов: PIN спрашивает тот, кто вызывает (например,
//! «Тревога» Адаманта). Печатает одну строку JSON
//! `{"ok":true,"keysDestroyed":true,"filesLeft":[...]}`.
//! Код выхода: 0 — ключи уничтожены, 1 — нет, 2 — неверный вызов.

use std::path::PathBuf;
use std::process::ExitCode;

use opal_ffi::wipe;
use serde_json::json;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);
    if !has("--wipe-all") || !has("--yes") {
        println!("{}", json!({ "ok": false, "error": "usage: opal-wipe.exe --wipe-all --yes [--data=<папка>]" }));
        return ExitCode::from(2);
    }
    let dir = args.iter().find_map(|a| a.strip_prefix("--data=")).map(PathBuf::from).or_else(wipe::default_data_dir);
    let Some(dir) = dir else {
        println!("{}", json!({ "ok": false, "keysDestroyed": false, "error": "не найдена папка данных", "filesLeft": [] }));
        return ExitCode::from(2);
    };
    match wipe::wipe_all(&dir, stop) {
        Ok(report) => {
            println!("{}", report.to_json());
            ExitCode::from(if report.keys_destroyed { 0 } else { 1 })
        }
        Err(e) => {
            println!("{}", json!({ "ok": false, "keysDestroyed": false, "error": e, "filesLeft": [] }));
            ExitCode::from(1)
        }
    }
}

#[cfg(windows)]
fn stop() {
    opal_ffi::procs::stop_opal();
}

#[cfg(not(windows))]
fn stop() {}
