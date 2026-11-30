//! Фото без метаданных и видео без места съёмки.

use opal_media::{mp4, photo, video, MediaError};

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// `mvhd`/`tkhd`/`mdhd` версии 0: [версия+флаги][создано][изменено][остальное].
fn timed(kind: &[u8; 4], rest: usize) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0];
    body.extend_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
    body.extend_from_slice(&0xCAFE_F00Du32.to_be_bytes());
    body.extend(std::iter::repeat_n(7u8, rest));
    bx(kind, &body)
}

const GPS: &[u8] = b"+55.7558+037.6173/";

/// Похоже на видео с телефона: место в `udta/©xyz`, в `meta`, в XMP-боксе `uuid`,
/// время создания в трёх заголовках, `moov` перед `mdat` (смещения кадров важны).
fn phone_video() -> Vec<u8> {
    let xyz = bx(b"\xa9xyz", GPS);
    let udta = bx(b"udta", &[xyz.clone(), bx(b"\xa9mod", b"Pixel 10a")].concat());
    let meta = bx(b"meta", &[vec![0, 0, 0, 0], bx(b"keys", b"com.apple.quicktime.location.ISO6709"), bx(b"ilst", GPS)].concat());
    let mdia = bx(b"mdia", &[timed(b"mdhd", 12), bx(b"hdlr", b"\0\0\0\0\0\0\0\0vide"), bx(b"minf", b"frames-index")].concat());
    let trak = bx(b"trak", &[timed(b"tkhd", 72), mdia, bx(b"udta", &xyz)].concat());
    let moov = bx(b"moov", &[timed(b"mvhd", 88), trak, udta, meta].concat());
    [
        bx(b"ftyp", b"isom\0\0\x02\0isomiso2mp41"),
        moov,
        bx(b"mdat", b"VIDEO-FRAMES-0123456789"),
        bx(b"uuid", &[[0xBE; 16].as_slice(), b"<x:xmpmeta>GPS 55.75</x:xmpmeta>"].concat()),
        b"SEFHtrailer-from-the-phone".to_vec(),
    ]
    .concat()
}

fn find(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn video_loses_location_model_and_dates_but_keeps_frames() {
    let original = phone_video();
    let clean = video(original.clone()).unwrap();
    assert_eq!(clean.len(), original.len(), "размер не меняется — смещения кадров верны");
    for secret in [GPS, b"Pixel 10a".as_slice(), b"ISO6709", b"xmpmeta", b"SEFH", &0xDEAD_BEEFu32.to_be_bytes(), &0xCAFE_F00Du32.to_be_bytes()] {
        assert!(!find(&clean, secret), "осталось: {}", String::from_utf8_lossy(secret));
    }
    assert!(find(&clean, b"VIDEO-FRAMES-0123456789"));
    assert!(find(&clean, b"frames-index"));
    assert!(find(&clean, b"ftypisom"));
    // На месте `mdat` — по тому же смещению.
    let at = |d: &[u8]| d.windows(4).position(|w| w == b"mdat").unwrap();
    assert_eq!(at(&clean), at(&original));
}

#[test]
fn not_mp4_is_refused() {
    assert_eq!(video(b"\x1aE\xdf\xa3webm-or-mkv-header....".to_vec()), Err(MediaError::NotMp4));
    assert_eq!(video(bx(b"ftyp", b"isom")), Err(MediaError::Malformed));
    let mut broken = phone_video();
    broken[8 + 20 + 3] = 0xFF; // размер moov больше файла
    assert!(mp4::clean(&mut broken).is_err());
    assert_eq!(video(vec![0; opal_media::MAX_VIDEO + 1]), Err(MediaError::TooLarge));
}

#[test]
fn photo_is_a_fresh_jpeg_without_metadata() {
    let (w, h) = (2000u32, 1500u32);
    let rgba: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).flat_map(move |x| [(x * 255 / w) as u8, (y * 255 / h) as u8, ((x + y) % 256) as u8, 255]))
        .collect();
    let p = photo(&rgba, w, h).unwrap();
    assert_eq!((p.width, p.height), (1600, 1200));
    assert_eq!(&p.jpeg[..2], &[0xFF, 0xD8]);
    assert_eq!(&p.jpeg[p.jpeg.len() - 2..], &[0xFF, 0xD9]);
    // Сегменты до начала данных: только JFIF, таблицы и заголовок кадра.
    let mut at = 2;
    let mut markers = vec![];
    loop {
        assert_eq!(p.jpeg[at], 0xFF);
        let m = p.jpeg[at + 1];
        markers.push(m);
        if m == 0xDA {
            break;
        }
        at += 2 + u16::from_be_bytes([p.jpeg[at + 2], p.jpeg[at + 3]]) as usize;
    }
    assert!(markers.iter().all(|m| [0xE0, 0xDB, 0xC0, 0xC4, 0xDA].contains(m)), "{markers:x?}");
    assert!(p.jpeg.len() < 600_000, "{} байт", p.jpeg.len());
    assert!(p.thumb.len() < 4_000, "{} байт", p.thumb.len());

    // Для проверки сторонним декодером: OPAL_MEDIA_OUT=папка cargo test -p opal-media
    if let Ok(dir) = std::env::var("OPAL_MEDIA_OUT") {
        std::fs::write(format!("{dir}/photo.jpg"), &p.jpeg).unwrap();
        std::fs::write(format!("{dir}/thumb.jpg"), &p.thumb).unwrap();
        let odd: Vec<u8> = (0..37 * 23).flat_map(|i| [(i * 7 % 256) as u8, 128, (i % 256) as u8, (i % 256) as u8]).collect();
        std::fs::write(format!("{dir}/odd.jpg"), opal_media::jpeg::encode_rgba(&odd, 37, 23, 90)).unwrap();
    }
}

#[test]
fn bad_sizes_are_refused() {
    assert!(photo(&[0; 12], 2, 2).is_err());
    assert!(photo(&[], 0, 0).is_err());
}
