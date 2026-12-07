"""Genera los iconos de la app a partir del icono oficial de BitChord.

Lee web/desktop/build/icon.png (1024x1024, el icono que el propio
proyecto ya publica) y escribe en src-tauri/icons/:
  - icon.png (512x512, para la ventana y el instalador)
  - icon.ico (16, 24, 32, 48, 64, 128 y 256 px, para Windows)

Los iconos son binarios y no se pueden subir por la API de GitHub, así
que no van al repo: este script corre en CI antes de compilar.
Uso:  python scripts/make_icons.py
"""
import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
FORK_ROOT = ROOT.parent
SOURCE = FORK_ROOT / "web" / "desktop" / "build" / "icon.png"
OUT_DIR = ROOT / "src-tauri" / "icons"
SIZES = [16, 24, 32, 48, 64, 128, 256]


def main() -> int:
    if not SOURCE.is_file():
        print(f"No existe el icono de origen: {SOURCE}", file=sys.stderr)
        return 1
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    image = Image.open(SOURCE).convert("RGBA")
    image.resize((512, 512), Image.LANCZOS).save(OUT_DIR / "icon.png")
    image.save(OUT_DIR / "icon.ico", sizes=[(s, s) for s in SIZES])
    print(f"Iconos generados en {OUT_DIR} (icon.png 512 + icon.ico {SIZES}).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
