# Composer icons and Enter on the phone: design

Approved in conversation on 2026-12-19.

## Intent

In a session's view, the Attach and Stop buttons take room with their words,
and the message box changes width each time Stop comes and goes. On the
phone, the keyboard's Enter sends the message when the user wants a new line.

## Goals

- **Icon buttons.** Attach shows a paperclip and Stop shows the stop icon, with
  no words. Each keeps a tooltip and an accessible name.
- **Reserved space.** Attach and Stop sit in a narrow column beside the message
  box, Attach above Stop. Stop's slot keeps its space when there is nothing to
  stop, so the box never changes width.
- **Send stays as it is**: "Send", or ⏎ in the terminal look.
- **Enter on the phone adds a new line** in every message box (the Chat tab, a
  session's box, the new-session prompt). The user sends with the Send
  button, and the hint in the box says to tap Send. In a one-line field (the
  folder path, a name) Enter still acts, since there is no line to add.
- On the desktop, Enter keeps following the key settings.

## Non-goals

- The Chat tab's own Stop button, which names the running job, keeps its words.
- The Stop button in a question's menu stays where it is.

## Approaches

1. **The chosen one:** a column of icon buttons between the box and Send, with
   a fixed Stop slot. It is what the user described, and the box keeps one
   width.
2. **One column holding Send, Attach and Stop:** dropped. Send's words would
   set the column's width, and the user asked about Attach and Stop only.

## Left to the builder

- The paperclip's drawing (stroke in `currentColor`, like the other icons).
- How the phone is detected, and the exact hint wording.
