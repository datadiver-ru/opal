//! Фото и видео для Опала — без метаданных.
//!
//! **Фото** никогда не пересылается как файл. Приложение раскодирует картинку
//! (с учётом поворота) в пиксели, а здесь из пикселей собирается новый JPEG:
//! в нём физически нет места для EXIF, координат, модели телефона, даты съёмки,
//! XMP, ICC-профиля и встроенной миниатюры исходного кадра.
//!
//! **Видео** перекодировать на телефоне долго, поэтому оно чистится на месте:
//! см. [`mp4`].

pub mod jpeg;
pub mod mp4;
pub mod voice;
mod scale;

pub use scale::scale_rgba;

/// Наибольшая сторона фото после сжатия.
pub const PHOTO_SIDE: u32 = 1600;
/// Качество JPEG фото.
pub const PHOTO_QUALITY: u8 = 82;
/// Наибольшая сторона миниатюры фото — она приходит раньше самого фото.
pub const PHOTO_THUMB_SIDE: u32 = 48;
/// Наибольшая сторона обложки видео.
pub const VIDEO_THUMB_SIDE: u32 = 320;
/// Предельный размер видео.
pub const MAX_VIDEO: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaError {
    /// Размеры картинки не сходятся с данными или нулевые.
    BadImage,
    /// Это не MP4/MOV.
    NotMp4,
    /// Файл повреждён.
    Malformed,
    /// Больше предела.
    TooLarge,
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MediaError::BadImage => "картинка повреждена",
            MediaError::NotMp4 => "пока можно отправлять только видео MP4 или MOV",
            MediaError::Malformed => "видеофайл повреждён",
            MediaError::TooLarge => "видео больше 20 МБ",
        })
    }
}

impl std::error::Error for MediaError {}

/// Готовое фото: JPEG, миниатюра, размеры.
pub struct Photo {
    pub jpeg: Vec<u8>,
    pub thumb: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn check(rgba: &[u8], w: u32, h: u32) -> Result<(), MediaError> {
    if w == 0 || h == 0 || w > 20_000 || h > 20_000 || rgba.len() != w as usize * h as usize * 4 {
        return Err(MediaError::BadImage);
    }
    Ok(())
}

/// Пиксели → фото для отправки (сторона не больше [`PHOTO_SIDE`]) и миниатюра.
pub fn photo(rgba: &[u8], w: u32, h: u32) -> Result<Photo, MediaError> {
    check(rgba, w, h)?;
    let (big, bw, bh) = scale_rgba(rgba, w, h, PHOTO_SIDE);
    let (small, sw, sh) = scale_rgba(&big, bw, bh, PHOTO_THUMB_SIDE);
    Ok(Photo { jpeg: jpeg::encode_rgba(&big, bw, bh, PHOTO_QUALITY), thumb: jpeg::encode_rgba(&small, sw, sh, 60), width: bw, height: bh })
}

/// Кадр видео → обложка JPEG.
pub fn video_thumb(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, MediaError> {
    check(rgba, w, h)?;
    let (small, sw, sh) = scale_rgba(rgba, w, h, VIDEO_THUMB_SIDE);
    Ok(jpeg::encode_rgba(&small, sw, sh, 70))
}

/// Видео → то же видео без метаданных.
pub fn video(mut data: Vec<u8>) -> Result<Vec<u8>, MediaError> {
    if data.len() > MAX_VIDEO {
        return Err(MediaError::TooLarge);
    }
    mp4::clean(&mut data)?;
    Ok(data)
}
