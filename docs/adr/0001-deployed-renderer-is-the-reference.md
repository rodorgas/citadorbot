# The deployed renderer is the reference for the Rust rewrite

The Rust rewrite must produce the same images as the Python bot, but the deployed bot is not `master`: its `make_image.py` and `Roboto-Regular.ttf` are those of commit `a2d18a6`, and it draws the author name at half the quote's font size. We take the deployed version as the reference, because it is what people see and because `master` clips the end of some quotes. Reference images are generated once with that code, and the Rust tests require zero differing pixels before JPEG encoding.

## Considered Options

- **`master` as the reference**: rejected. It was never deployed in this form, and its text width calculation ignores spaces, which cuts off text.
- **FreeType 2.10.3, as deployed**: rejected. Reference images use FreeType 2.11 (Pillow 8.3.2) instead. A Rust experiment with FreeType 2.13 matched those in all six full images compared, while it differed from 2.10.3 by at most 2 of 255 levels in a few hundred pixels. This avoids tying the Rust build to an old library.

## Consequences

- The references must be generated with Pillow's basic text layout. The code asks for Raqm, but the deployed bot has no libraqm and silently falls back to basic layout. A machine that has libraqm would use a different layout.
- Emoji have no reference, since the deployed bot draws them as boxes. The Rust renderer draws them with a monochrome font instead, which suits an image in shades of gray and keeps dark emoji visible on the black background. Text without emoji must still match the references.
- Cases where the Python bot fails are not compared against it. The Rust tests describe the wanted behaviour instead.
- The author name is formatted before it reaches the renderer, so its format may differ from the Python bot's. It now starts with the surname (see GLOSSARY.md).
