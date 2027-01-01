# CitadorBot

A Telegram bot that turns a message into an image quoting its author.

## Language

**Quote**:
The text of a message, attributed to its author.
_Avoid_: Caption, phrase

**Author**:
The person who wrote the quoted message, who is not necessarily the person who asked for the quote or forwarded the message. A message written in the name of a group or channel has that chat as its author.
_Avoid_: User, sender

**Author name**:
The author's name as shown under the quote: the surname in capitals, a comma, then the rest of the name ("Ana Maria Silva" becomes "SILVA, Ana Maria"). The surname is the last word, together with the one before it when the last is Júnior (or Jr.), Filho, Neto or Sobrinho and the name has at least three words ("SILVA JÚNIOR, João", but "NETO, João"). Words without letters, such as emoji, are dropped when the name has other words. A single-word name is shown unchanged, and so is the title of a group or channel.

**Context**:
Optional text that the person asking for a quote adds to explain the situation in which it was said.
_Avoid_: Comment, description

**Quote image**:
The picture the bot sends: the quote, the author name, the context if any, and the author's profile photo in grayscale if they have one. An author who hides their account, or who is a group or channel, appears without a photo.
_Avoid_: Overlay, result

**Reference image**:
A quote image produced by the original Python renderer, which the Rust renderer must reproduce exactly.
_Avoid_: Golden, snapshot
