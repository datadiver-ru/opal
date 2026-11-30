"""Синтезирует звуки Опала: app/assets/sounds/*.wav.

    python tools/make-sounds.py

Ничего не скачивается: каждый звук собран из синусов и шума прямо здесь, поэтому
у звуков нет чужих лицензий и их легко поправить. Звуки «каменные»:

- incoming — входящее сообщение: два коротких удара по кристаллу (ми и си шестой
  октавы) с негармоничными обертонами, как у камня, а не у колокольчика;
- key1…key4 — стук камешка при наборе (четыре оттенка, чтобы не звучало машинно);
- key-space — пробел и Enter: тот же стук, но ниже и мягче.

Формат: WAV, 44,1 кГц, моно, 16 бит — его без кодеков играет и Windows (PlaySound),
и Android (SoundPool).
"""

import math
import random
import struct
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "app" / "assets" / "sounds"
SR = 44100


def save(name: str, samples: list[float], peak: float) -> None:
    top = max(abs(s) for s in samples) or 1.0
    k = peak / top
    # Короткое затухание в самом конце — без щелчка.
    tail = min(len(samples), int(SR * 0.01))
    for i in range(tail):
        samples[-1 - i] *= i / tail
    data = b"".join(struct.pack("<h", round(max(-1.0, min(1.0, s * k)) * 32767)) for s in samples)
    path = OUT / f"{name}.wav"
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(data)
    print(f"{path.relative_to(ROOT)}: {len(samples) / SR * 1000:.0f} мс, {path.stat().st_size // 1024} КБ")


def strike(buf: list[float], start: float, freq: float, gain: float) -> None:
    """Удар по камню: основной тон и негармоничные обертоны, высокие гаснут быстрее."""
    partials = [(1.0, 1.0, 3.2), (2.0, 0.30, 5.5), (2.76, 0.22, 8.0), (5.40, 0.07, 14.0)]
    s0 = int(start * SR)
    for n in range(s0, len(buf)):
        t = (n - s0) / SR
        attack = min(1.0, t / 0.003)
        buf[n] += gain * attack * sum(a * math.exp(-t * d) * math.sin(2 * math.pi * freq * m * t) for m, a, d in partials)


def incoming() -> list[float]:
    buf = [0.0] * int(SR * 0.9)
    strike(buf, 0.0, 1318.5, 1.0)  # E6
    strike(buf, 0.11, 1975.5, 0.8)  # B6
    return buf


def tick(rng: random.Random, fc: float, thump_hz: float, length: float = 0.045, body: float = 0.006) -> list[float]:
    """Стук камешка: шум через резонатор (щелчок) и короткий низкий «тук»."""
    n = int(SR * length)
    r = math.exp(-math.pi * (fc / 5.0) / SR)
    c1, c2 = 2 * r * math.cos(2 * math.pi * fc / SR), -r * r
    y1 = y2 = 0.0
    out = []
    for i in range(n):
        t = i / SR
        x = rng.uniform(-1, 1) * math.exp(-t / body)
        y = x + c1 * y1 + c2 * y2
        y2, y1 = y1, y
        thump = 0.4 * math.exp(-t / (body * 2)) * math.sin(2 * math.pi * thump_hz * t)
        out.append(y * (1 - r) * 6 + thump)
    return out


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    rng = random.Random(7)  # одинаковый результат при каждом запуске
    save("incoming", incoming(), peak=0.32)
    for i, (fc, thump) in enumerate([(2300, 210), (2700, 190), (3100, 220), (3500, 180)], start=1):
        save(f"key{i}", tick(rng, fc, thump), peak=0.12)
    save("key-space", tick(rng, 1500, 140, length=0.06, body=0.008), peak=0.11)


if __name__ == "__main__":
    main()
