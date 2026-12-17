#!/usr/bin/env python3
"""Gera a arte do instalador NSIS (sidebar + header) a partir do ícone.

A arte NÃO leva número de versão de propósito: a versão aparece nas
telas do próprio instalador, então a imagem nunca precisa mudar por
causa de bump. Rode de novo só se o ícone ou a identidade mudarem:

    python scripts/installer-art.py

Saída: apps/ui/src-tauri/installer/sidebar.bmp (164x314)
       apps/ui/src-tauri/installer/header.bmp  (150x57)
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ICON = ROOT / "apps/ui/src-tauri/icons/icon.png"
OUT = ROOT / "apps/ui/src-tauri/installer"

BLACK = (10, 10, 12)
WHITE = (245, 245, 247)
GRAY = (150, 150, 158)
RED = (194, 1, 20)  # #c20114, a cor de destaque padrão do ClipaAe

FONT_CANDIDATES_BOLD = [
    "C:/Windows/Fonts/arialbd.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
]
FONT_CANDIDATES_REGULAR = [
    "C:/Windows/Fonts/arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
]


def font(candidates, size):
    for path in candidates:
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


def centered(draw, text, y, fnt, fill, width, parts=None):
    """Desenha texto centralizado; parts = [(trecho, cor), ...] opcional."""
    if parts is None:
        parts = [(text, fill)]
    total = sum(draw.textlength(part, font=fnt) for part, _ in parts)
    x = (width - total) / 2
    for part, color in parts:
        draw.text((x, y), part, font=fnt, fill=color)
        x += draw.textlength(part, font=fnt)


def wordmark(draw, y, size, width):
    fnt = font(FONT_CANDIDATES_BOLD, size)
    centered(draw, "", y, fnt, WHITE, width, parts=[("ClipaAe", WHITE), ("!", RED)])


def sidebar():
    img = Image.new("RGB", (164, 314), BLACK)
    draw = ImageDraw.Draw(img)
    icon = Image.open(ICON).convert("RGBA").resize((104, 104), Image.LANCZOS)
    img.paste(icon, ((164 - 104) // 2, 52), icon)
    wordmark(draw, 172, 30, 164)
    centered(draw, "Seus clips, do seu jeito", 214, font(FONT_CANDIDATES_REGULAR, 11), GRAY, 164)
    draw.rectangle([0, 306, 164, 314], fill=RED)
    img.save(OUT / "sidebar.bmp")


def header():
    img = Image.new("RGB", (150, 57), BLACK)
    draw = ImageDraw.Draw(img)
    icon = Image.open(ICON).convert("RGBA").resize((38, 38), Image.LANCZOS)
    img.paste(icon, (7, 6), icon)
    fnt = font(FONT_CANDIDATES_BOLD, 16)
    x = 52
    draw.text((x, 17), "ClipaAe", font=fnt, fill=WHITE)
    x += draw.textlength("ClipaAe", font=fnt)
    draw.text((x, 17), "!", font=fnt, fill=RED)
    draw.rectangle([0, 53, 150, 57], fill=RED)
    img.save(OUT / "header.bmp")


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    sidebar()
    header()
    print("Arte gerada: sidebar.bmp + header.bmp (sem número de versão)")
