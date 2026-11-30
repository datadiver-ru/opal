//! Ключ устройства: случайные 32 байта, которые вместе с PIN открывают хранилище.
//!
//! Смысл — файл хранилища, скопированный на другой компьютер, не открыть даже
//! при известном PIN. Поэтому сам ключ лежит рядом зашифрованным средствами ОС:
//! на Windows — DPAPI (привязан к учётной записи Windows), на Android — Keystore
//! (это делает код приложения на Kotlin, сюда приходит уже готовый ключ).

use std::path::Path;

/// Читает ключ устройства из `file` или создаёт новый.
pub fn load_or_create(file: &Path) -> Result<[u8; 32], String> {
    if file.is_file() {
        let sealed = std::fs::read(file).map_err(|e| format!("ключ устройства: {e}"))?;
        let plain = os::unprotect(&sealed)?;
        return <[u8; 32]>::try_from(plain.as_slice()).map_err(|_| "ключ устройства повреждён".to_string());
    }
    let mut key = [0u8; 32];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut key);
    let sealed = os::protect(&key)?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("каталог данных: {e}"))?;
    }
    // Сначала во временный файл: оборванная запись не должна оставить битый ключ.
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, &sealed).and_then(|()| std::fs::rename(&tmp, file)).map_err(|e| format!("ключ устройства: {e}"))?;
    Ok(key)
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    /// Дополнительная энтропия: чтобы чужая программа под тем же пользователем,
    /// вызвав DPAPI «вслепую», не расшифровала наш файл без знания этой строки.
    const ENTROPY: &[u8] = b"opal device key v1";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() }
    }

    fn run(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: входные буферы живут до конца вызова, выходной освобождаем LocalFree.
        let ok = unsafe {
            if protect {
                CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            }
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(if protect { "Windows не смогла защитить ключ устройства" } else { "ключ устройства с другого компьютера или учётной записи" }.into());
        }
        // SAFETY: DPAPI вернула буфер длиной cbData.
        let out = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        // SAFETY: буфер выделен DPAPI через LocalAlloc.
        unsafe { LocalFree(output.pbData.cast()) };
        Ok(out)
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        run(data, true)
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
        run(data, false)
    }
}

#[cfg(not(windows))]
mod os {
    // На Android ключ хранит Keystore через код приложения, а не эта функция.
    pub fn protect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("на этой платформе ключ устройства хранит приложение".into())
    }

    pub fn unprotect(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("на этой платформе ключ устройства хранит приложение".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn key_survives_reload_and_file_is_not_plain() {
        let file = std::env::temp_dir().join(format!("opal-device-{}.key", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let k1 = super::load_or_create(&file).unwrap();
        let k2 = super::load_or_create(&file).unwrap();
        assert_eq!(k1, k2);
        let raw = std::fs::read(&file).unwrap();
        assert!(!raw.windows(32).any(|w| w == k1), "ключ не лежит в файле открыто");
        std::fs::write(&file, &raw[..raw.len() - 1]).unwrap();
        assert!(super::load_or_create(&file).is_err(), "испорченный файл не принимается");
        std::fs::remove_file(&file).unwrap();
    }
}
