# Markdown and images in every view: design

Approved in conversation on 2026-12-18.

## Intent

The user wants the formatted Markdown and the images an agent writes to be
readable wherever they look at a session:

- in a Native session's terminal look;
- in the viewer's chat look and terminal look for sessions in an external
  terminal;
- in Maya's own chat;
- on the phone.

Today a Native session's terminal look shows only the live terminal, where
the agent's program draws its own text. Every Markdown view drops images on
purpose.

## Goals

- **The Native terminal look gets a reply panel.** It keeps the live terminal
  and adds a panel above it with the session's latest reply, rendered as
  Markdown with its images. A button folds the panel away and opens it again,
  and the choice is remembered.
- **Every Markdown view shows images:** the viewer's two looks, the reply
  panel, Maya's chat and the phone.
  - **Image files** that the agent names by an absolute path, or by a path
    inside the session's folder, show at once. The kinds are PNG, JPEG, GIF
    and WebP, at most 10 MB each.
  - Maya reads each file herself and checks its kind from its first bytes,
    not from its name. A reply cannot use an image link to reach any other
    file.
  - **The phone, and a Maya showing another machine's session,** get the
    image from the machine that has the file.
  - **Web images** (`https://`) show as a button, "Load image from
    \<host\>". Nothing is fetched until the user clicks it, and only that
    image loads.
  - **Display:** each image fits the width of its view. A click opens it full
    size in Maya.

## Non-goals

- Restyling text inside the live terminal itself.
- Images in tool output, in diffs, or in what the user typed.
- Remote images that load without a click.
- SVG, which can carry script.

## Anti-goals

- A reply that silently reports to a web server that the user read it, or
  that sends text out in an image's address.
- A Markdown image link that becomes a way to read any file on the machine,
  or to copy one to another machine.

## Constraints

- The Markdown sanitiser stays strict. Images come back only as an element
  that Maya builds herself, never as raw `<img>` from the text.
- An image fetched over the network goes through the existing protocol and
  its frame limit (64 MB). A Maya or phone that doesn't have the new
  capability shows the image's alt text and path.
- Repaints use `morph`, so an image that has loaded is not fetched again on
  each repaint.

## Approaches considered

1. **The chosen design:** a reply panel over the live terminal, plus images
   read by Maya and remote images loaded on a click. The terminal stays
   typeable and the latest reply is readable.
2. **Switching the Native terminal look to the transcript.** This was
   dropped: you would lose typing into the terminal, and the chat look
   already shows the transcript.
3. **Drawing images inside the terminal** (inline image protocols in
   xterm.js). This was dropped: agents don't print those protocols, and it
   would not cover the other views.

## Left to the builder

- The panel's height and look, and where the fold button sits.
- How images are cached between repaints.
- The exact name and shape of the new request and capability.
- How a full-size image is shown (an overlay, for example).

## Built

Built in 0.78.0 on branch feat/markdown-images. Rulings made during the build:

- Network paths are refused: Windows UNC and device paths, and the automounted roots /net, /Network and /afs elsewhere.
- The network gate matches whole link targets only.
- A Maya or phone asks a main only when the main announced it can send images.
- The open reply panel has a fixed 40% height, so new replies do not resize the terminal.
- Web images never show in views without images.
