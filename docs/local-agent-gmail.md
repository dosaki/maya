# Giving a local agent your Gmail

A routine can check your mail on a schedule. With Claude Code you can use the
Gmail connector from claude.ai. That connector belongs to your claude.ai
account and only works for Claude. A routine on OpenCode with a local model
(for example one served by Ollama) cannot use it, so the agent needs its own
Gmail tool server. Maya ships no Gmail code: you add a server to the agent's
own settings, on the machine that runs the routine.

## Option A: a Gmail MCP server with your own Google OAuth client

1. In Google Cloud, create a project and enable the Gmail API.
2. Create an OAuth client of the type Desktop app and download its client
   file.
3. Keep the client file on this machine, in a folder only you can read. Do
   not commit it or share it.
4. Install a Gmail MCP server that takes such a client file, and sign in once
   when it asks.

## Option B: an IMAP MCP server with a Google app password

1. Turn on 2-step verification for your Google account.
2. Create an app password for mail in your Google account settings.
3. Install an IMAP MCP server and give it your address and the app password.
   Keep the password out of any file you share.

## Add the server to OpenCode

OpenCode reads `opencode.json`. Its `mcp` section lists the tool servers the
agent can use. Add the Gmail server there on the machine that runs the
routine, next to Maya's own server if you added it (Settings, Sessions, Maya
tools). Each server's README says what its entry needs, so copy that entry
and do not guess it.

Maya's tools let the run add My Work items and ask you questions, so keep
Maya's server in the same section.

## Sample instructions for the routine

> Read the unread mail in my inbox from the last day. Apply one label to each
> message: Receipts, Newsletters or Personal. If a message needs me to do
> something, add a My Work item named after the routine, with the sender and
> the subject. If you cannot tell whether a message matters, use ask_user to
> ask me, with the sender and the subject. Never send, reply to, forward or
> delete mail. When you finish, say how many messages you labelled and how
> many went to My Work.

The last rule matters most. A routine runs without asking permission, so
leave sending out of its instructions, and use a server or a Google account
setting that cannot send if you can.

## Privacy

With a local model, such as one served by Ollama on this machine, the mail
goes from Google to this machine and no further. With a hosted model, the
mail the agent reads goes to that model's provider.

## Check each server's README

Each server has its own settings and limits. Read its README for its exact
entry, its sign-in steps and what it can do, before you rely on it.
