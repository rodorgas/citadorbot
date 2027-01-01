#!/usr/bin/env python3
"""Generate the reference images with the original Python renderer.

This was run once; the results are committed and the Rust tests compare against
them. The drawing code and the font are read from git history, not copied here,
so that what runs is exactly what was deployed (see docs/adr/0001):

- make_image.py and Roboto-Regular.ttf come from RENDERER_COMMIT.
- That commit has no Pillow code that puts the whole image together. The function
  that does, make_image_quote, comes from bot.py at COMPOSER_COMMIT, the last
  commit that still has the same make_image.py and font.

Run it from a full clone, with the versions checked below:

    uv venv --python 3.8 /tmp/reference
    uv pip install --python /tmp/reference/bin/python pillow==8.3.2
    /tmp/reference/bin/python tests/reference/generate.py
"""

import ast
import io
import json
import math
import os
import platform
import subprocess
import sys
import tempfile
import types
from pathlib import Path

import PIL
from PIL import Image, ImageFont, features

RENDERER_COMMIT = "a2d18a631d17f15740321328810ba232e59c1e38"
COMPOSER_COMMIT = "d855dc06b8c6387ca1b7f632913d849933f6d120"

HERE = Path(__file__).resolve().parent

# textwrap breaks long hyphenated words differently in newer versions of Python.
assert sys.version_info[:2] == (3, 8), "use Python 3.8, as the deployed bot does"
assert PIL.__version__ == "8.3.2", "use Pillow 8.3.2"

# The code asks for Raqm. The deployed bot does not have it, so Pillow silently
# falls back to basic layout. Take the same path here.
ImageFont.core.HAVE_RAQM = False


def git_show(revision, path):
    return subprocess.check_output(["git", "show", f"{revision}:{path}"], cwd=HERE)


def load_renderer():
    make_image = types.ModuleType("make_image")
    exec(git_show(RENDERER_COMMIT, "make_image.py"), make_image.__dict__)
    assert git_show(COMPOSER_COMMIT, "make_image.py") == git_show(
        RENDERER_COMMIT, "make_image.py"
    )

    # bot.py imports the Telegram library, so take only the function we need.
    tree = ast.parse(git_show(COMPOSER_COMMIT, "bot.py"))
    tree.body = [
        node
        for node in tree.body
        if isinstance(node, ast.FunctionDef) and node.name == "make_image_quote"
    ]
    composer = {"make_image": make_image, "BytesIO": io.BytesIO}
    exec(compile(tree, "bot.py", "exec"), composer)
    return composer["make_image_quote"]


def make_photo(width, height):
    """A colourful synthetic photo, with smooth areas and hard edges."""
    photo = Image.new("RGB", (width, height))
    pixels = photo.load()
    for y in range(height):
        for x in range(width):
            u, v = x / width, y / height
            r = int(127 + 127 * math.sin(7 * u + 3 * v))
            g = int(255 * v)
            b = int(127 + 127 * math.cos(9 * u * v + 2))
            if (u - 0.5) ** 2 + (v - 0.4) ** 2 < 0.05:
                r, g, b = 255 - r, 255 - b, 255 - g
            pixels[x, y] = (r, g, b)
    return photo


PHOTOS = {
    "square-640": (640, 640),
    "square-160": (160, 160),
    "portrait-481x640": (481, 640),
    "landscape-1280x719": (1280, 719),
    "tall-900x2000": (900, 2000),
}

LOREM = (
    "Não é que eu não goste de café, é que o café não gosta de mim; mesmo assim, "
    "toda manhã, às sete em ponto, lá vou eu pôr a água no fogo. "
)

SHORT = "Bom dia, grupo!"
AUTHOR = "SILVA, Ana"


def case(name, quote, author=AUTHOR, context=None, photo="square-640"):
    return {
        "name": name,
        "quote": quote,
        "author": author,
        "context": context,
        "photo": photo,
    }


# No emoji: the Python renderer draws them as boxes, and the Rust one does not.
CASES = [
    case("short", SHORT),
    case("one-character", "É"),
    # The quotation marks take two of the 30 characters.
    case("wrap-at-29", "Este texto tem só vinte e s"),
    case("wrap-at-30", "Este texto cabe em uma linha"),
    case("wrap-at-31", "Este texto não cabe em 1 lin."),
    case("several-lines", LOREM.strip()),
    case("line-breaks", "Batatinha quando nasce\nespalha a rama pelo chão\nMenininha"),
    case("line-break-in-long-text", "Primeira linha\n" + LOREM + "\nÚltima linha"),
    case("blank-lines", "Um\n\nDois\n\n\nTrês"),
    case("surrounding-blank-space", "\n  Texto com espaços  \n"),
    case("tabs", "um\tdois\ttrês\n\tquatro\tcinco e mais algumas palavras"),
    case("carriage-returns", "um\r\ndois\r\ntrês"),
    case("repeated-spaces", "muitos      espaços      no      meio      do texto"),
    case("no-break-spaces", "vale R$\u00a010,00 cada\u00a0um \u00a0 desses pacotes de arroz"),
    case("long-word", "Pneumoultramicroscopicossilicovulcanoconiótico é uma palavra"),
    case("very-long-word", "k" * 200),
    case("long-url", "veja https://example.com/um-caminho/bem-comprido?com=parametros&e=mais"),
    case("hyphens", "O guarda-chuva do vice-presidente é um bem-te-vi pós-moderno"),
    case("long-hyphenated-word", "disse-me-disse-que-te-disse-que-lhe-disse-assim"),
    case("dashes", "Ele veio--ou não veio?--e disse: -- nada -b x---y 2020-10-21 a-b"),
    case("accents", "ÀÁÂÃÇÉÊÍÓÔÕÚÜ àáâãçéêíóôõúü ñ ß ø Å Ž"),
    case("punctuation", "“Quê?!” — disse… ‘não’; (talvez) [sim] {ok} 50% @você #1 R$ 2,00 *_~`^|\\/<>"),
    case("kerning", "AVATAR, To. Wa Ty P. LT VA r, f) \"AY\" 11 Yo"),
    case("descenders-over-ascenders", "gjpqy ÇÇÇ\nÂÊÔ ÀÉÍ\ngjpqyç,;\nÂÊÔ ÀÉÍ"),
    case("other-scripts-in-roboto", "Привет Γειά σου Việt Nam ẤẦ"),
    case("missing-glyphs", "日本 한국 fim"),
    case("context", SHORT, context="depois do café"),
    case("long-context", SHORT, context="quando " + LOREM.strip()),
    case("context-with-line-breaks", SHORT, context="no grupo\nda família\n\nontem"),
    case("context-and-several-lines", LOREM.strip(), context="na reunião de segunda"),
    case("author-single-word", SHORT, author="Ana"),
    case("author-long", SHORT, author="WOLFESCHLEGELSTEINHAUSENBERGERDORFF, Maximiliano"),
    case("author-wider-than-quote", "Oi", author="ALBUQUERQUE, Wanderleia"),
    case("author-empty-second-word", SHORT, author=", Ana"),
    case("taller-than-photo", LOREM * 3),
    case("taller-than-photo-with-context", LOREM * 3, context="de novo"),
    case("photo-small", SHORT, photo="square-160"),
    case("photo-small-long-quote", LOREM * 4, photo="square-160"),
    case("photo-portrait", LOREM, photo="portrait-481x640"),
    case("photo-landscape", LOREM * 2, photo="landscape-1280x719"),
    case("photo-taller-than-text", LOREM, context="ontem", photo="tall-900x2000"),
    case("maximum-length", (LOREM * 40)[:4096]),
    case("maximum-length-with-context", (LOREM * 40)[:4096], context=(LOREM * 40)[:4089]),
    case("many-short-lines", "\n".join("abcdefghij"[i % 10] for i in range(300))),
]


def main():
    make_image_quote = load_renderer()

    photos = {}
    for name, (width, height) in PHOTOS.items():
        buffer = io.BytesIO()
        make_photo(width, height).save(buffer, "PNG", optimize=True)
        photos[name] = buffer.getvalue()
        (HERE / "photos" / f"{name}.png").write_bytes(photos[name])

    with tempfile.TemporaryDirectory() as directory:
        # make_image.py opens the font by a path relative to the current directory.
        font = git_show(RENDERER_COMMIT, "Roboto-Regular.ttf")
        (Path(directory) / "Roboto-Regular.ttf").write_bytes(font)
        os.chdir(directory)
        for c in CASES:
            image = make_image_quote(
                photos[c["photo"]], c["quote"], c["author"], c["context"]
            )
            assert image.mode == "RGB"
            image.save(HERE / "images" / f"{c['name']}.png", optimize=True)
        os.chdir(HERE)

    manifest = {
        "generated_with": {
            "renderer_commit": RENDERER_COMMIT,
            "composer_commit": COMPOSER_COMMIT,
            "python": platform.python_version(),
            "pillow": PIL.__version__,
            "freetype": features.version("freetype2"),
            "layout": "basic",
        },
        "cases": CASES,
    }
    text = json.dumps(manifest, ensure_ascii=False, indent=2) + "\n"
    (HERE / "cases.json").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
