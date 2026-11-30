# Опал — приложение

Интерфейс на Flutter поверх ядра на Rust (`../ffi`, своё C ABI с JSON).

## Сборка

```powershell
# 1. Нативная библиотека (и мосты Tor для Windows)
..\tools\build-native.ps1 -Target windows   # или -Target android

# 2. Приложение
flutter build windows
flutter build apk --release --target-platform android-arm64
```

## Картинки и звуки

- `assets/*.webp` — из `../art/` через `python ../tools/make-art.py` (промпты — `../art/PROMPTS.md`).
- `assets/sounds/*.wav` — синтезируются `python ../tools/make-sounds.py`, ничего не скачивается.

## Отладка

Только в отладочной сборке: `OPAL_TEST_RELAY=ws://127.0.0.1:7777` (локальный релей
`cargo run -p opal-ffi --example mock_relay -- 7777`, без Tor), `OPAL_DATA_DIR` — отдельная
папка данных, `OPAL_SPLASH_SLOW=1` — медленная заставка.
