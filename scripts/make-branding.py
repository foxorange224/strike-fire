#!/usr/bin/env python3
"""Genera el icono y el banner de Strike Fire para Discord y la tienda.

Uso:
    python3 scripts/make-branding.py

Salida:
    branding/icon.png    1024×1024  (icono de la aplicación / imagen grande)
    branding/banner.png  1024×576   (banner de la aplicación)

La estética imita la del juego: fondo oscuro, acento naranja y texto con la
misma fuente bitmap 5×7 de `client/src/render/font.rs`, que se parsea aquí
para que el logotipo sea idéntico al del HUD. Todo el arte va sobre una
retícula de celdas enteras (pixel-art nítido al escalar con vecino más
próximo), salvo el degradado y el resplandor, que sí son suaves.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
FONT_RS = ROOT / "client" / "src" / "render" / "font.rs"
OUT_DIR = ROOT / "branding"

# Paleta: la misma familia que el menú (carbón) y el acento del juego.
BG_TOP = (23, 27, 34)
BG_BOTTOM = (10, 12, 16)
ACCENT = (255, 138, 31)  # naranja
ACCENT_DEEP = (232, 89, 12)
ACCENT_SOFT = (255, 197, 61)  # ámbar (llama interior)
TEXT = (242, 245, 247)
TEXT_DIM = (154, 164, 174)

# ----------------------------------------------------------------------
# Fuente bitmap del juego (5×7, una fila = 5 bits, MSB a la izquierda)
# ----------------------------------------------------------------------


def load_glyphs() -> dict[str, list[int]]:
    """Lee los glifos de `font.rs`: `'A' => &[0b01110, ...]`."""
    text = FONT_RS.read_text(encoding="utf-8")
    glyphs: dict[str, list[int]] = {}
    for match in re.finditer(r"'((?:\\.|[^'\\])*)'\s*=>\s*&\[\s*(.*?)\s*\]", text, re.S):
        body = match.group(2)
        rows = [int(bits, 2) for bits in re.findall(r"0b([01]{5})", body)]
        if len(rows) == 7:
            glyphs[match.group(1)] = rows
    if not glyphs:
        raise SystemExit(f"no se encontraron glifos en {FONT_RS}")
    return glyphs


GLYPHS = load_glyphs()


def text_layer(glyphs: dict[str, list[int]], text: str, scale: int, color) -> Image.Image:
    """Dibuja `text` con la fuente del juego; cada píxel de glifo mide `scale`."""
    advance = 6 * scale  # 5 de glifo + 1 de separación
    width = max(0, len(text) * advance - scale)
    height = 7 * scale
    layer = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    draw = ImageDraw.Draw(layer)
    x = 0
    for char in text:
        rows = glyphs.get(char) or glyphs.get(char.lower()) or glyphs.get("?")
        for ry, row in enumerate(rows):
            for rx in range(5):
                if row & (1 << (4 - rx)):
                    left = x + rx * scale
                    top = ry * scale
                    draw.rectangle(
                        [left, top, left + scale - 1, top + scale - 1], fill=color
                    )
        x += advance
    return layer


# ----------------------------------------------------------------------
# Fondos suaves (degradado + resplandor + tramas)
# ----------------------------------------------------------------------


def vertical_gradient(size: tuple[int, int], top, bottom) -> Image.Image:
    width, height = size
    base = Image.new("RGB", (1, height))
    pixels = base.load()
    for y in range(height):
        t = y / max(1, height - 1)
        pixels[0, y] = tuple(
            round(a + (b - a) * t) for a, b in zip(top, bottom)
        )
    return base.resize(size, Image.NEAREST)


def add_glow(image: Image.Image, center: tuple[int, int], radius: int, color, alpha: int) -> None:
    """Resplandor radial suave encima del degradado."""
    glow = Image.new("RGBA", image.size, (0, 0, 0, 0))
    draw = ImageDraw.Draw(glow)
    cx, cy = center
    draw.ellipse(
        [cx - radius, cy - radius, cx + radius, cy + radius],
        fill=(*color, alpha),
    )
    glow = glow.filter(ImageFilter.GaussianBlur(radius // 2))
    image.alpha_composite(glow)


def add_streaks(image: Image.Image, cell: int, seed: int = 7) -> None:
    """Rayas diagonales tenues + retícula de bloques, solo decorativas."""
    overlay = Image.new("RGBA", image.size, (0, 0, 0, 0))
    draw = ImageDraw.Draw(overlay)
    width, height = image.size
    state = seed
    for _ in range(14):
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF
        x = state % (width + 400) - 200
        length = 160 + state % 420
        draw.line(
            [x, height, x + length, height - length],
            fill=(*ACCENT, 26),
            width=cell,
        )
    # Retícula muy tenue, como el suelo de bloques del mundo.
    step = cell * 8
    for x in range(0, width, step):
        draw.line([x, 0, x, height], fill=(255, 255, 255, 7), width=1)
    for y in range(0, height, step):
        draw.line([0, y, width, y], fill=(255, 255, 255, 7), width=1)
    overlay = overlay.filter(ImageFilter.GaussianBlur(1.5))
    image.alpha_composite(overlay)


def add_vignette(image: Image.Image, strength: int = 150) -> None:
    width, height = image.size
    mask = Image.new("L", (width, height), 0)
    draw = ImageDraw.Draw(mask)
    draw.ellipse(
        [-width * 0.25, -height * 0.25, width * 1.25, height * 1.25],
        fill=255,
    )
    mask = mask.filter(ImageFilter.GaussianBlur(min(width, height) // 6))
    dark = Image.new("RGBA", image.size, (0, 0, 0, strength))
    dark.putalpha(Image.eval(mask, lambda v: 255 - v))
    image.alpha_composite(dark)


# ----------------------------------------------------------------------
# Emblema: mira + llama en píxeles
# ----------------------------------------------------------------------

# Silueta de la llama: 22 filas con las columnas inclusivas del cuerpo (`o`)
# y del núcleo ámbar (`i`), sobre un lienzo de 16 columnas.
FLAME_ROWS = [
    (7, 8, None, None),
    (6, 9, None, None),
    (6, 9, None, None),
    (5, 10, None, None),
    (4, 11, None, None),
    (4, 11, None, None),
    (3, 12, None, None),
    (3, 12, None, None),
    (2, 13, None, None),
    (1, 14, None, None),
    (1, 14, 7, 8),
    (1, 14, 6, 9),
    (1, 14, 5, 10),
    (1, 14, 5, 10),
    (1, 14, 5, 10),
    (2, 13, 6, 9),
    (2, 13, 6, 9),
    (3, 12, 7, 8),
    (3, 12, None, None),
    (4, 11, None, None),
    (5, 10, None, None),
    (6, 9, None, None),
]
FLAME_COLS = 16
FLAME_ROWS_N = len(FLAME_ROWS)


def emblem(cells: int, cell: int, ring_color=ACCENT, tick_color=TEXT) -> Image.Image:
    """Mira (anillo + cuatro guías) con una llama al centro, en píxeles.

    `cells` es el número de celdas del lienzo y `cell` los píxeles de cada
    celda: el resultado se escala con vecino más próximo para que todo el arte
    conserve bordes nítidos.
    """
    layer = Image.new("RGBA", (cells, cells), (0, 0, 0, 0))
    draw = ImageDraw.Draw(layer)
    cx = cy = (cells - 1) / 2
    radius = round(cells * 0.30)
    thickness = max(2, round(cells * 0.04))

    # Anillo: banda entre r-t y r+t (distancia en celdas enteras).
    for y in range(cells):
        for x in range(cells):
            dist = ((x - cx) ** 2 + (y - cy) ** 2) ** 0.5
            if radius - thickness <= dist <= radius + thickness:
                draw.point((x, y), fill=(*ring_color, 255))

    # Cuatro guías cortas hacia fuera, alineadas con los puntos cardinales.
    arm = max(2, round(cells * 0.04))
    inner = radius + thickness + max(2, round(cells * 0.025))
    outer = min(cells - 1, inner + round(cells * 0.08))
    for offset in range(inner, outer + 1):
        for d in range(-(arm // 2), arm - (arm // 2)):
            draw.point((cx + offset, cy + d), fill=(*tick_color, 255))
            draw.point((cx - offset, cy + d), fill=(*tick_color, 255))
            draw.point((cx + d, cy + offset), fill=(*tick_color, 255))
            draw.point((cx + d, cy - offset), fill=(*tick_color, 255))

    # Llama centrada, escalada al interior del anillo (con aire alrededor).
    flame_h = round(radius * 1.45)
    flame_w = round(flame_h * FLAME_COLS / FLAME_ROWS_N)
    fx = round(cx - flame_w / 2)
    fy = round(cy - flame_h / 2)
    outer_color = (*ACCENT, 255)
    core_color = (*ACCENT_SOFT, 255)
    for ry, (body0, body1, core0, core1) in enumerate(FLAME_ROWS):
        top = fy + ry * flame_h // FLAME_ROWS_N
        bottom = fy + (ry + 1) * flame_h // FLAME_ROWS_N - 1
        spans = [(body0, body1, outer_color)]
        if core0 is not None:
            spans.append((core0, core1, core_color))
        for col0, col1, color in spans:
            left = fx + col0 * flame_w // FLAME_COLS
            right = fx + (col1 + 1) * flame_w // FLAME_COLS - 1
            draw.rectangle([left, top, right, bottom], fill=color)

    return layer.resize((cells * cell, cells * cell), Image.NEAREST)


def with_glow(layer: Image.Image, color, radius: int, alpha: int) -> Image.Image:
    """Copia del arte desenfocada por detrás, para que el naranja resplandezca."""
    glow = Image.new("RGBA", layer.size, (0, 0, 0, 0))
    glow.paste((*color, alpha), (0, 0), layer.split()[3])
    glow = glow.filter(ImageFilter.GaussianBlur(radius))
    glow.alpha_composite(layer)
    return glow


# ----------------------------------------------------------------------
# Piezas
# ----------------------------------------------------------------------


def make_icon(glyphs: dict[str, list[int]]) -> Image.Image:
    size, cell = 1024, 8
    image = vertical_gradient((size, size), BG_TOP, BG_BOTTOM).convert("RGBA")
    add_glow(image, (size // 2, int(size * 0.32)), int(size * 0.42), ACCENT_DEEP, 120)
    add_streaks(image, cell)
    add_vignette(image)

    # 88 celdas (704 px): el anillo ocupa 420 px y las guías llegan a 624 px,
    # dejando hueco para el logotipo de abajo.
    art = with_glow(emblem(88, cell), ACCENT, cell * 3, 150)
    image.alpha_composite(art, ((size - art.width) // 2, 330 - art.height // 2))

    # Logotipo a dos líneas: el ancho entra en 1024 con margen.
    strike = text_layer(glyphs, "STRIKE", 16, TEXT)
    fire = text_layer(glyphs, "FIRE", 16, ACCENT)
    y = 681
    image.alpha_composite(strike, ((size - strike.width) // 2, y))
    image.alpha_composite(fire, ((size - fire.width) // 2, y + strike.height + 16))

    # Filete naranja bajo el logotipo.
    draw = ImageDraw.Draw(image)
    bar_w = strike.width
    bar_y = y + strike.height + 16 + fire.height + 24
    draw.rectangle(
        [(size - bar_w) // 2, bar_y, (size + bar_w) // 2, bar_y + 8], fill=ACCENT
    )
    return image


def make_banner(glyphs: dict[str, list[int]]) -> Image.Image:
    width, height, cell = 1024, 576, 4
    image = vertical_gradient((width, height), BG_TOP, BG_BOTTOM).convert("RGBA")
    add_glow(image, (width // 2, int(height * 0.34)), int(height * 0.66), ACCENT_DEEP, 110)
    add_streaks(image, cell, seed=19)
    add_vignette(image, strength=170)

    # El emblema vive en el cuadrado central (576×576) para que el recorte
    # circular/cuadrado de Discord no se lleve lo importante.
    art = with_glow(emblem(92, cell), ACCENT, cell * 4, 150)
    image.alpha_composite(art, ((width - art.width) // 2, 205 - art.height // 2))

    # Logotipo de una línea (528 px, cabe en el recorte central de 576 px).
    wordmark = text_layer(glyphs, "STRIKE FIRE", 8, TEXT)
    y = 392
    image.alpha_composite(wordmark, ((width - wordmark.width) // 2, y))

    tagline = text_layer(glyphs, "UN SHOOTER DE BLOQUES", 4, TEXT_DIM)
    image.alpha_composite(
        tagline, ((width - tagline.width) // 2, y + wordmark.height + 20)
    )

    # Filete a los lados del logotipo.
    draw = ImageDraw.Draw(image)
    rule_y = y + wordmark.height // 2
    for x0, x1 in (
        (width // 2 - wordmark.width // 2 - 60, width // 2 - wordmark.width // 2 - 20),
        (width // 2 + wordmark.width // 2 + 20, width // 2 + wordmark.width // 2 + 60),
    ):
        draw.rectangle([x0, rule_y, x1, rule_y + 4], fill=ACCENT)
    return image


def main() -> int:
    if not FONT_RS.exists():
        raise SystemExit(f"falta {FONT_RS}")
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    icon = make_icon(GLYPHS)
    banner = make_banner(GLYPHS)
    icon.save(OUT_DIR / "icon.png", optimize=True)
    banner.save(OUT_DIR / "banner.png", optimize=True)
    print(f"icono   {icon.size[0]}×{icon.size[1]}  ->  branding/icon.png")
    print(f"banner  {banner.size[0]}×{banner.size[1]}  ->  branding/banner.png")
    return 0


if __name__ == "__main__":
    sys.exit(main())
