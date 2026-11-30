"""Значки Android из art/opal-source.webp (камень на прозрачном фоне).

    python tools/make-android-icons.py

Делает адаптивный значок (Android 8+): графитовый фон + камень в безопасной зоне,
монохромный силуэт для тематических значков (Android 13+) и обычный ic_launcher.png
для старых лаунчеров.
"""

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
RES = ROOT / "app" / "android" / "app" / "src" / "main" / "res"
GRAPHITE = (0x11, 0x13, 0x16, 255)
DENSITY = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}


def stone() -> Image.Image:
    img = Image.open(ROOT / "art" / "opal-source.webp").convert("RGBA")
    return img.crop(img.getchannel("A").getbbox())


def place(src: Image.Image, canvas: int, share: float) -> Image.Image:
    """Камень по центру квадрата canvas, наибольшая сторона — share от него."""
    k = canvas * share / max(src.size)
    s = src.resize((max(1, round(src.width * k)), max(1, round(src.height * k))), Image.LANCZOS)
    out = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
    out.alpha_composite(s, ((canvas - s.width) // 2, (canvas - s.height) // 2))
    return out


def main() -> None:
    src = stone()
    for name, d in DENSITY.items():
        folder = RES / f"mipmap-{name}"
        folder.mkdir(parents=True, exist_ok=True)
        # Адаптивный слой — 108 dp, видимая часть — круг 66 dp: камень в ~56 %.
        fg = place(src, round(108 * d), 0.56)
        fg.save(folder / "ic_launcher_foreground.png", optimize=True)
        mono = Image.new("RGBA", fg.size, (255, 255, 255, 0))
        mono.putalpha(fg.getchannel("A").point(lambda a: 255 if a > 40 else 0))
        mono.save(folder / "ic_launcher_monochrome.png", optimize=True)
        # Старый значок — 48 dp: графитовый скруглённый квадрат и камень.
        size = round(48 * d)
        legacy = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        ImageDraw.Draw(legacy).rounded_rectangle((0, 0, size - 1, size - 1), radius=size * 0.22, fill=GRAPHITE)
        legacy.alpha_composite(place(src, size, 0.72))
        legacy.save(folder / "ic_launcher.png", optimize=True)
        print(f"{name}: {fg.width}px слой, {size}px значок")

    anydpi = RES / "mipmap-anydpi-v26"
    anydpi.mkdir(exist_ok=True)
    (anydpi / "ic_launcher.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
        '    <background android:drawable="@color/ic_launcher_background"/>\n'
        '    <foreground android:drawable="@mipmap/ic_launcher_foreground"/>\n'
        '    <monochrome android:drawable="@mipmap/ic_launcher_monochrome"/>\n'
        "</adaptive-icon>\n",
        encoding="utf-8",
        newline="\n",
    )
    (RES / "values" / "colors.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<resources>\n"
        '    <color name="ic_launcher_background">#111316</color>\n'
        "</resources>\n",
        encoding="utf-8",
        newline="\n",
    )


if __name__ == "__main__":
    main()
