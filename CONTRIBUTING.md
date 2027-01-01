# Contributing

The bot is written in Rust, in `src/`.

## Building

You need [Rust](https://rustup.rs), which installs the version in
`rust-toolchain.toml` by itself, a C compiler and CMake. FreeType is built
from source with the bot, because another version could draw different pixels.

    cargo build

## Testing

These are the checks that CI runs on every pull request:

    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    cargo deny check advisories sources

The last one needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny).
The tests need neither network nor a bot token.

- `tests/renderer.rs` compares quote images with the reference images in
  `tests/reference`, pixel by pixel. When they differ, it reports how many
  pixels do, and saves the image and the difference in
  `target/tmp/reference-failures`.
- `tests/webhook.rs` sends updates to the bot and checks what a fake Telegram
  server receives.

The reference images were generated once with the original Python renderer, from
commit `a2d18a6`, which is no longer in the tree but stays in the git history.
A failure means that the Rust code is wrong, not the images. See
[ADR-0001](docs/adr/0001-deployed-renderer-is-the-reference.md). To add a case,
edit `tests/reference/generate.py` and run it as explained at its top.

## Fonts

Text uses `assets/Roboto-Regular.ttf`, the font of the deployed Python bot. Emoji
use `assets/NotoEmoji-Regular.ttf`, which is the regular weight of
[Noto Emoji](https://github.com/google/fonts/tree/b979dba422e445492b0eb9951ac52ee0b4d648c3/ofl/notoemoji)
(`NotoEmoji[wght].ttf`). To support newer emoji, take the
file from a newer commit, update the link above and run:

    uvx fonttools@4.61.1 varLib.instancer "NotoEmoji[wght].ttf" wght=400 \
        -o assets/NotoEmoji-Regular.ttf

Its license, in `assets/NotoEmoji-OFL.txt`, must stay with it.

## Running

The bot is a Lambda function that receives updates from a webhook. To try it
with Telegram, create a bot with [BotFather](https://t.me/BotFather) and
install [cargo-lambda](https://www.cargo-lambda.info). Start the bot with its
token, its username and a webhook secret that you make up (letters, digits,
`_` and `-`):

    export CITADOR_TOKEN="your bot token"
    export CITADOR_WEBHOOK_SECRET="a secret"
    export CITADOR_USERNAME="your_test_bot"
    cargo lambda watch

If it stops right away, your computer may not have IPv6. Add
`--invoke-address 127.0.0.1`.

Telegram needs a public HTTPS address to reach it, so open a tunnel to port
9000 with a tool such as `cloudflared tunnel --url http://localhost:9000`, and
register its address as in the
[deployment guide](docs/deployment.md#3-register-the-webhook).

## Building the Lambda package

Install [cargo-lambda](https://www.cargo-lambda.info) and Zig, which it uses to
link. The easiest way is in a virtual environment, which has to be active when
you build:

    python3 -m venv venv
    source venv/bin/activate
    pip install cargo-lambda

Then run:

    cargo lambda build --locked --release --x86-64 --output-format zip

The package is `target/lambda/bootstrap/bootstrap.zip`, and the fonts are inside
its only file. With Docker, you can run it with the limits that it has in AWS,
against a fake Telegram, and measure its memory and time:

    python3 tests/package/check.py

To put it live, see the [deployment guide](docs/deployment.md).
