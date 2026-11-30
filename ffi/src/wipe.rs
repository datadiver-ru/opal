//! Уничтожение данных Опала на Windows («Камни: защита данных», этап 2,
//! Desktop\profile\КАМНИ-ЗАЩИТА-ДАННЫХ.md).
//!
//! Данные Опала зашифрованы, поэтому «уничтожить» значит уничтожить ключи:
//! ключ устройства (`device.key`) перезаписывается случайными байтами и
//! удаляется, мастер-ключ в `opal.db` затирается. Без них файлы не прочитать даже
//! с PIN, а сами файлы удаляются уже для порядка: на SSD удаление файла не
//! гарантирует, что байты исчезли.
//!
//! Порядок (`opal-wipe.exe --wipe-all --yes`): ключи → закрыть Опал и его мосты →
//! удалить папку данных целиком (`opal.db*`, `device.key`, `tor/`), чтобы не
//! осталось следов. Что удалить не вышло — в `filesLeft`.
//!
//! Здесь же регистрация камня: `%LOCALAPPDATA%\DataDiver\stones\opal.json`, по
//! которому «Тревога» Адаманта (этап 3) найдёт команду уничтожения.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use opal_store::Store;
use rand_core::{OsRng, RngCore};
use serde_json::json;

pub const STORE_FILE: &str = "opal.db";
pub const DEVICE_KEY_FILE: &str = "device.key";
pub const TOR_DIR: &str = "tor";
/// Папка данных Опала в `%LOCALAPPDATA%`.
pub const DATA_DIR_NAME: &str = "Opal";
/// Сколько путей сообщать в `filesLeft`.
const MAX_LEFT: usize = 50;

/// Итог уничтожения.
#[derive(Debug, Default)]
pub struct Report {
    /// Ключи уничтожены: данные больше не расшифровать.
    pub keys_destroyed: bool,
    /// Что осталось на диске.
    pub files_left: Vec<String>,
}

impl Report {
    /// Одна строка JSON по договору камней.
    pub fn to_json(&self) -> String {
        let mut v = json!({
            "ok": self.keys_destroyed,
            "keysDestroyed": self.keys_destroyed,
            "filesLeft": self.files_left.iter().take(MAX_LEFT).collect::<Vec<_>>(),
        });
        if self.files_left.len() > MAX_LEFT {
            v["more"] = json!(self.files_left.len() - MAX_LEFT);
        }
        v.to_string()
    }
}

/// Папка данных, которую видит Опал при обычном запуске: `%LOCALAPPDATA%\Opal`.
pub fn default_data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"))?;
    Some(PathBuf::from(base).join(DATA_DIR_NAME))
}

/// Затирает ключ устройства: случайные байты поверх (на диск), потом удаляет файл.
/// Нет файла — нечего и затирать.
pub fn destroy_device_key(file: &Path) -> std::io::Result<()> {
    for f in [file.to_path_buf(), file.with_extension("tmp")] {
        let Ok(meta) = fs::metadata(&f) else { continue };
        let mut junk = vec![0u8; (meta.len() as usize).clamp(32, 1 << 20)];
        OsRng.fill_bytes(&mut junk);
        let mut out = fs::OpenOptions::new().write(true).open(&f)?;
        out.write_all(&junk)?;
        out.sync_all()?;
        drop(out);
        fs::remove_file(&f)?;
    }
    Ok(())
}

/// Уничтожает ключи в папке данных. Возвращает то, что уничтожить не вышло.
pub fn destroy_keys(dir: &Path) -> Vec<String> {
    let mut left = Vec::new();
    let key = dir.join(DEVICE_KEY_FILE);
    if destroy_device_key(&key).is_err() {
        left.push(key.display().to_string());
    }
    let store = dir.join(STORE_FILE);
    if Store::destroy_key(&store).is_err() {
        left.push(store.display().to_string());
    }
    left
}

/// Папку удаляем целиком, поэтому сначала убеждаемся, что это папка данных Опала,
/// а не профиль пользователя, корень диска или `%LOCALAPPDATA%` (ошибка в
/// командной строке не должна стоить чужих файлов). `Ok(false)` — папки нет.
pub fn check_data_dir(dir: &Path) -> Result<bool, String> {
    if !dir.is_absolute() {
        return Err(format!("папка данных должна быть полным путём: {}", dir.display()));
    }
    if dir.components().count() < 4 {
        return Err(format!("слишком общая папка: {}", dir.display()));
    }
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    let d = norm(dir);
    for var in ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "ProgramData", "ProgramFiles", "ProgramFiles(x86)", "SystemRoot", "PUBLIC", "TEMP", "TMP"] {
        let Some(v) = std::env::var_os(var) else { continue };
        let f = norm(Path::new(&v));
        if f.is_empty() {
            continue;
        }
        if d == f || f.starts_with(&format!("{d}\\")) || f.starts_with(&format!("{d}/")) {
            return Err(format!("эту папку удалять нельзя: {}", dir.display()));
        }
    }
    if !dir.exists() {
        return Ok(false);
    }
    if !dir.is_dir() {
        return Err(format!("это не папка: {}", dir.display()));
    }
    let ours = [STORE_FILE, DEVICE_KEY_FILE, TOR_DIR].iter().any(|n| dir.join(n).exists());
    if !ours {
        // Пустая папка — тоже наша (например, после прошлого уничтожения).
        let empty = fs::read_dir(dir).map(|mut r| r.next().is_none()).unwrap_or(false);
        if !empty {
            return Err(format!("не похоже на папку данных Опала: {}", dir.display()));
        }
    }
    Ok(true)
}

/// Удаляет дерево; что не удалилось (файл открыт) — в ответе.
pub fn remove_tree(dir: &Path) -> Vec<String> {
    if !dir.exists() {
        return Vec::new();
    }
    if fs::remove_dir_all(dir).is_ok() {
        return Vec::new();
    }
    // Что-то занято: удаляем всё, что можно, и перечисляем остальное.
    let mut left = Vec::new();
    remove_each(dir, &mut left);
    if fs::remove_dir(dir).is_err() && left.is_empty() && dir.exists() {
        left.push(dir.display().to_string());
    }
    left
}

fn remove_each(dir: &Path, left: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        left.push(dir.display().to_string());
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            remove_each(&p, left);
            let _ = fs::remove_dir(&p);
        } else if fs::remove_file(&p).is_err() {
            left.push(p.display().to_string());
        }
    }
}

/// Полное уничтожение папки данных. `stop` закрывает Опал и его мосты — между
/// уничтожением ключей и удалением файлов.
pub fn wipe_all(dir: &Path, stop: impl FnOnce()) -> Result<Report, String> {
    if !check_data_dir(dir)? {
        stop();
        return Ok(Report { keys_destroyed: true, files_left: Vec::new() });
    }
    // Сначала ключи: перезапись работает и при открытом Опале.
    let mut keys_left = destroy_keys(dir);
    stop();
    // Закрытый Опал отпустил базу — ещё раз то, что не вышло.
    for _ in 0..3 {
        if keys_left.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        keys_left = destroy_keys(dir);
    }
    let mut files_left = Vec::new();
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        files_left = remove_tree(dir);
        if files_left.is_empty() {
            break;
        }
    }
    let mut left = keys_left.clone();
    left.extend(files_left.into_iter().filter(|f| !keys_left.contains(f)));
    Ok(Report { keys_destroyed: keys_left.is_empty(), files_left: left })
}

/// После «Расколоть камень» и PIN под принуждением: кроме хранилища — ключ
/// устройства (если он в файле, как на Windows) и каталог Tor, чтобы по ним
/// не было видно, что Опалом уже пользовались.
pub fn erase_traces(device_key_file: Option<&Path>, tor_dir: Option<&Path>) {
    if let Some(f) = device_key_file {
        let _ = destroy_device_key(f);
    }
    if let Some(t) = tor_dir {
        let _ = remove_tree(t);
    }
}

/// Файл регистрации камня.
pub fn stone_file() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("DataDiver").join("stones").join("opal.json"))
}

/// Описание камня для «Тревоги» Адаманта: как вызвать уничтожение и где данные.
pub fn stone_json(wipe_exe: &Path, data_dir: &Path) -> String {
    let data = data_dir.display().to_string();
    let v = json!({
        "id": "opal",
        "name": "Опал",
        "version": env!("CARGO_PKG_VERSION"),
        "wipe": [wipe_exe.display().to_string(), "--wipe-all", "--yes", format!("--data={data}")],
        "dataDirs": [data],
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Регистрирует Опал, если он работает с обычной папкой данных и рядом с ним
/// лежит `opal-wipe.exe`. Пишет, только если что-то изменилось. `true` — записан.
pub fn register(data_dir: &Path) -> std::io::Result<bool> {
    let (Some(file), Some(default)) = (stone_file(), default_data_dir()) else { return Ok(false) };
    if data_dir != default {
        // Отладочные копии со своей папкой (OPAL_DATA_DIR) не регистрируем.
        return Ok(false);
    }
    let exe = std::env::current_exe()?;
    let Some(wipe_exe) = exe.parent().map(|d| d.join("opal-wipe.exe")) else { return Ok(false) };
    if !wipe_exe.is_file() {
        return Ok(false);
    }
    let text = stone_json(&wipe_exe, data_dir);
    if fs::read_to_string(&file).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, &text)?;
    fs::rename(&tmp, &file)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opal_store::{KdfParams, StoreError};

    fn temp(name: &str) -> PathBuf {
        let mut b = [0u8; 6];
        OsRng.fill_bytes(&mut b);
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("opal-wipe-{name}-{hex}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_opal(dir: &Path) -> [u8; 32] {
        let key = [7u8; 32];
        fs::write(dir.join(DEVICE_KEY_FILE), b"sealed device key bytes").unwrap();
        Store::create(&dir.join(STORE_FILE), &key, Some("1234"), KdfParams::INSECURE_FAST).unwrap();
        fs::create_dir_all(dir.join(TOR_DIR).join("state").join("snowflake")).unwrap();
        fs::write(dir.join(TOR_DIR).join("state").join("snowflake").join("state"), b"guards").unwrap();
        key
    }

    #[test]
    fn wipe_all_destroys_keys_and_removes_everything() {
        let dir = temp("all");
        fake_opal(&dir);
        let mut stopped = false;
        let r = wipe_all(&dir, || stopped = true).unwrap();
        assert!(stopped, "Опал закрывается между ключами и файлами");
        assert!(r.keys_destroyed);
        assert!(r.files_left.is_empty(), "{:?}", r.files_left);
        assert!(!dir.exists(), "от Опала не осталось и папки");
        assert_eq!(r.to_json(), r#"{"filesLeft":[],"keysDestroyed":true,"ok":true}"#);
        // Повторный вызов — папки уже нет, это тоже успех.
        assert!(wipe_all(&dir, || {}).unwrap().keys_destroyed);
    }

    #[test]
    fn destroyed_key_cannot_open_the_store() {
        let dir = temp("key");
        let key = fake_opal(&dir);
        let store = dir.join(STORE_FILE);
        Store::destroy_key(&store).unwrap();
        assert!(store.exists(), "файл остаётся до удаления");
        match Store::open(&store, &key, Some("1234")) {
            Err(StoreError::WrongKey) => {}
            other => panic!("хранилище открылось без мастер-ключа: {:?}", other.map(|_| ())),
        }
        destroy_device_key(&dir.join(DEVICE_KEY_FILE)).unwrap();
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_foreign_and_general_folders() {
        let dir = temp("foreign");
        fs::write(dir.join("Документ.docx"), b"x").unwrap();
        assert!(wipe_all(&dir, || {}).is_err(), "чужую папку не трогаем");
        assert!(dir.join("Документ.docx").exists());
        let _ = fs::remove_dir_all(&dir);
        assert!(check_data_dir(Path::new("relative\\Opal")).is_err());
        assert!(check_data_dir(Path::new("C:\\")).is_err());
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            assert!(check_data_dir(Path::new(&local)).is_err());
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            assert!(check_data_dir(Path::new(&home)).is_err());
        }
    }

    #[test]
    fn traces_are_erased_after_in_app_wipe() {
        let dir = temp("traces");
        fake_opal(&dir);
        erase_traces(Some(&dir.join(DEVICE_KEY_FILE)), Some(&dir.join(TOR_DIR)));
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        assert!(!dir.join(TOR_DIR).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stone_json_follows_the_contract() {
        let text = stone_json(Path::new("C:\\Opal\\opal-wipe.exe"), Path::new("C:\\Users\\u\\AppData\\Local\\Opal"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["id"], "opal");
        assert_eq!(v["name"], "Опал");
        assert_eq!(v["wipe"][0], "C:\\Opal\\opal-wipe.exe");
        assert_eq!(v["wipe"][1], "--wipe-all");
        assert_eq!(v["wipe"][2], "--yes");
        assert_eq!(v["dataDirs"][0], "C:\\Users\\u\\AppData\\Local\\Opal");
    }
}
