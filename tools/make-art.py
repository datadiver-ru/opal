"""Готовит картинки для приложения: art/*.png -> app/assets/*.webp.

    python tools/make-art.py

Исходники (как их сгенерировать — art/PROMPTS.md) лежат в art/; в сборку идут сжатые
webp: фон виден сквозь сильное затемнение, поэтому качество 80 неотличимо от исходника.
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ART = ROOT / "art"
OUT = ROOT / "app" / "assets"

# Имя исходника -> наибольшая сторона в сборке (крупнее не растягиваем).
PICTURES = {
    "vein-wide": 1920,
    "vein-tall": 1920,
    "kira-shadow": 1920,
}


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for name, longest in PICTURES.items():
        src = next((p for p in (ART / f"{name}.png", ART / f"{name}.webp", ART / f"{name}.jpg") if p.is_file()), None)
        if src is None:
            print(f"нет art/{name}.png — пропускаю")
            continue
        img = Image.open(src).convert("RGB")
        scale = min(1.0, longest / max(img.size))
        if scale < 1:
            img = img.resize((round(img.width * scale), round(img.height * scale)), Image.LANCZOS)
        dst = OUT / f"{name}.webp"
        img.save(dst, "WEBP", quality=80, method=6)
        print(f"{src.name} {img.width}x{img.height} -> {dst.relative_to(ROOT)} ({dst.stat().st_size // 1024} КБ)")


if __name__ == "__main__":
    main()
