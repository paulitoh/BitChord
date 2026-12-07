"""Comprueba que la captura del smoke test no sea una ventana negra.

BitChord usa tema oscuro (#1f1f1f de fondo, que es 31,31,31), así que
una pantalla legítima nunca es casi negra: solo se falla si más del
95 % de los píxeles tienen los tres canales por debajo de 10, lo que
significa que la ventana no llegó a pintar nada (o el proceso murió
con la ventana en negro).

Uso:  python scripts/smoke_check.py <captura.png>
Salida: 0 si la captura es válida, 1 si es casi negra.
"""
import sys
from pathlib import Path

from PIL import Image

NEAR_BLACK = 10
MAX_NEAR_BLACK_FRACTION = 0.95


def main() -> int:
    if len(sys.argv) != 2:
        print("Uso: python scripts/smoke_check.py <captura.png>", file=sys.stderr)
        return 2
    path = Path(sys.argv[1])
    if not path.is_file():
        print(f"No existe la captura: {path}", file=sys.stderr)
        return 2
    image = Image.open(path).convert("RGB")
    pixels = list(image.getdata())
    near_black = sum(1 for r, g, b in pixels if r < NEAR_BLACK and g < NEAR_BLACK and b < NEAR_BLACK)
    fraction = near_black / max(len(pixels), 1)
    print(f"Captura {path}: {image.size[0]}x{image.size[1]}, píxeles casi negros: {fraction:.1%}")
    if fraction > MAX_NEAR_BLACK_FRACTION:
        print(f"FALLO: más del {MAX_NEAR_BLACK_FRACTION:.0%} de la captura es casi negra: la ventana no pintó.", file=sys.stderr)
        return 1
    print("OK: la ventana pintó contenido.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
