# No fake quotes

The Python bot has a `/fake_quote` command that attributes any text to any name and picture. The Rust rewrite leaves it out on purpose, because it can be misused to put words in someone's mouth, even with the "fake quote" mark on the image. This is the one intentional feature gap between the two versions, so it should not be restored as a missing part of the port.
