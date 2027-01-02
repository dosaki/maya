# 0.80.2

## Fixed

- On Windows, Ctrl+C in a Native terminal now copies the text you selected, and Ctrl+V pastes. With nothing selected, Ctrl+C still stops Claude as before. Ctrl+Shift+C and Ctrl+Shift+V still work too.
- When the session in a Native terminal ends, its window now closes by itself, as a terminal tab does when its program ends.
- A formatted reply that fits in the rows Claude printed no longer scrolls. Before, a line with `code` in it came out a little taller than a terminal row, mostly on Windows. A reply only a little too tall now shrinks slightly to fit instead.
- The fade at the bottom of a long formatted reply now goes once you scroll to its end, so its last line is no longer half faded.

# 0.80.1

## Fixed

- On Windows, a new Native session could stay at a blinking cursor and never start, most often the first one after Maya opened or updated. It now always starts.

# 0.80.0

## New

- In a Native Claude Code session's terminal, each reply Claude finishes now shows formatted in place: headings, lists, tables, code with colours, links and pictures, over the plain text Claude printed. This works on this machine, for a session on another Maya, and on the phone.
- To see Claude's own text again, press Cmd+Shift+R on macOS or Ctrl+Shift+R on Windows and Linux. On the phone, tap the new "Raw" key above the keyboard. Press it again to go back to the formatted replies.
- A link in a formatted reply opens in your browser. You can select and copy text from a formatted reply.
- Settings has a new option, "Format Claude's replies in the terminal", on by default. Turn it off to see the terminal as before. The phone has the same option.
- Codex and other agents, and sessions in Terminal, iTerm or another terminal app, look the same as before. A session on a Maya older than 0.80.0 also shows Claude's plain text.

## Fixed

- A picture named in an older reply of a session on another Maya now loads too, not only a picture in the latest replies.

# 0.79.0

## New

- In a session's view, Attach and Stop are now icons (a paperclip and a square) in a column beside the message box, Attach above Stop. Stop keeps its place even when there is nothing to stop, so the box no longer changes width when a turn starts or ends.
- On the phone, Enter in a message box now starts a new line. Tap Send to send, as the hint in the box now says. In a one-line field, such as a folder path, Enter still acts.

# 0.78.1

## Fixed

- When the conversation Maya saved to pick up again no longer exists, she now starts a fresh one at once. Before, she tried the missing conversation again every 30 seconds and never started.

# 0.78.0

## New

- A Native session's terminal look now has a "Latest reply" panel above the live terminal. It shows the session's latest reply as formatted Markdown, with its images. Fold it away when you want more room for the terminal; Maya remembers that you folded it.
- Images that agents and Maya write in their replies (`![chart](path)`) now show in the session viewer (both looks), in Maya's chat and on the phone. PNG, JPEG, GIF and WebP files up to 10 MB work. A picture file on the session's machine shows at once, and the phone or another Maya gets it from the machine that has it. Click an image to open it full size.
- Images from the web show as a "Load image from \<host\>" button, and load only when you click it.
- Your own messages and the release notes do not show images. A Maya that is too old to send images shows the image's name instead.
- For safety, another machine or the phone only gets an image that the session's replies named, and only when the file is a real picture.

# 0.77.0

## New

- Maya knows your routines: ask her to run, pause or resume one, to read its last runs, or to set up a new one on any of your machines ("every weekday at 8, check my Gmail with claude-work").
- What a routine tells Maya, a question it asks you, and a routine that keeps failing now reach her, and she passes them on in her own words. Answer a routine's question by telling her.
- A routine can run as Maya herself: at its time, its instructions go to her, for a morning briefing or a look at the board. Pick "Maya (herself)" as the agent on the main.

# 0.76.0

## New

- The Routines tab lists the routines of every machine in the group, each under its own heading. From any Maya you can run, pause, resume and stop another machine's routines, open their History, and dismiss their questions.
- Answering a routine's question, or reading its run logs, works on the main Maya, on the machine that runs the routine, and on the phone. The other Mayas show the question and say where to answer it.
- The phone has a Routines tab: see every machine's routines and the questions waiting for you, run, pause and stop them, and answer. It cannot create, edit or delete a routine.
- A machine that is away shows its routines greyed out, headed "\<machine\> is away", with its buttons disabled. A Maya that leaves the group stops showing the other machines' routines.
- A routine's banners and questions reach every Maya and the phone. Only the main Maya speaks them; the others show the banner, and the phone posts a notification.
- The routine form says which machine runs the routine. Creating and editing stay on that machine.
- A new page, docs/local-agent-gmail.md, explains how to give a local agent your Gmail.

# 0.75.0

## New

- A new Routines tab, next to My Work, holds jobs you want an agent to do on its own. A routine has a name, instructions (up to 20000 characters), an agent (including your own custom agents), a model, a folder and a schedule. New routine and Edit open the same form, and you can turn a routine on or off. A click beside the form closes it only if you changed nothing.
- A routine works in a folder Maya keeps for it, or in a folder you choose, such as a repository. Type a full path; `~` for your home folder is fine. A folder you chose must be there when the routine runs, or the run fails and says so.
- A routine can run every N minutes or hours (optionally only between two times and on chosen days), at set times on chosen days, once, or only when you ask.
- Each row shows the schedule, the last outcome, the next run and, while it runs, a timer with Stop. Run now, Pause and Edit are there too, and History lists each run with its log. Waiting for you comes first.
- Runs are unattended: the agent runs in its no-prompt mode, so it does not stop to ask permission. Built-in agents get the same PATH as your terminal, also when Maya was opened from the Dock. Each run's output is logged privately. Maya keeps the last 50 runs of each routine, with a summary and, when the agent reports one (Claude Code does), the cost.
- If Maya was not running at the time, a missed routine runs once when she is back, marked late. A scheduled time that comes while a run is going is skipped.
- Stop, and the time limit (30 minutes unless you change it), end everything the run started, on Windows too. Quitting Maya stops a running routine, and its record says it stopped.
- Runs get Maya's tools. They can add My Work items named after the routine, send a notification, tell Maya something (kept on the run's record for now, and an urgent one raises a banner), and ask you a question. A question shows in Waiting for you, and your answer starts a new run. A run can ask up to 5 questions; any more are only noted on its record.
- A routine that fails three times in a row raises one banner.
- Claude Code and Codex runs get Maya's tools passed in, when Maya's tools are installed. Other agents reach them only if you added Maya's tools to their own settings.
- Deleting a routine deletes its history, its logs and the folder Maya kept for it, never a folder you chose.
- Only one Maya on a machine runs its routines. Another Maya started on the same machine shows them, says "Another Maya on this machine runs these routines." and leaves them alone, and takes over when the first one quits.
- Routines run only on this machine for now. Other machines and the phone come next.
- Known limit: if Maya is force-quit or crashes, a running routine keeps going on its own, without its time limit, and its record says it stopped.

# 0.74.0

## New

- A My Work item can now have a due time. Set or change it in the item's edit form, or ask Maya: "remind me Thursday at 3 to call the bank". She repeats the time back in words, and refuses a time that is past or that she cannot read.
- When an item comes due, every Maya shows a banner and the phone posts a notification, also while it is away from your main Maya (it uses its last list). Only your main Maya, or one that is not joined to others, speaks it, once, and only when speaking notifications is on.
- Reminders fire even when "Notify me when a session awaits a decision" is off. Mute and Focus still apply: no sound when muted, no speech in Focus.
- A reminder does not repeat. Restarting Maya does not fire it again (the phone may post an overdue one once more after its app restarts).
- Items that are due move to the top of My Work, marked due, with Done and Snooze. Snooze offers 15 min, 1 h or tomorrow at 09:00.
- Agents' `add_action_item` and `update_action_item` tools take a due time, and `list_action_items` shows it as local text they can pass back.
- Maya's brain now knows the current local time on every turn, so "in an hour" and "tomorrow" come out right.

# 0.73.0

## New

- Sessions of a custom Claude agent that uses its own config folder (like `claude-max`, an alias that sets `CLAUDE_CONFIG_DIR`) now show on the board like any other session.
- The Resume dialog offers your custom agents after the built-in ones. Pick one and Maya lists its sessions and reopens them with the same command. This works from your phone too, and on another machine, if Maya there is new enough; an older one refuses instead of reopening the wrong account's session.
- Sessions that were running when Maya stopped come back with their own custom agent. If no custom agent uses that folder any more, Maya says so instead of reopening the session under your default account.
- When Maya's brain runs on a custom agent and you ask her to resume a session on this machine, she resumes it with that agent.
- Installing Maya's hooks in Settings also installs them in those agents' config folders. Saving a new such agent adds them there too when your main folder has them; if that fails, Maya tells you. Removing the hook in Settings removes it from those folders too. When Maya starts and your main folder has her hooks, she adds them to any of those folders that lack them, so agents you saved in 0.72.0 get them too.
- Cards of those sessions show no account limits, because Maya's status line reads only your main account.

# 0.72.0

## New

- Wherever you pick an agent (New session, Settings, first run), you can now add your own: type the shell command you use, such as an alias like `claude-max`, and say what kind of agent it is. Maya starts it through your shell, so your aliases work.
- Settings has a Custom agents list, where you can add an agent or delete one.
- Maya's brain can run on one of your own agents too. Her voice-started sessions, reviews and work-item starts follow it, and New session opens on it.
- You can start a custom agent on another machine that lists it. If Maya on that machine is older and does not know custom agents, it refuses instead of starting the wrong agent.
- On Windows, custom agents need Git Bash. On a Mac or Linux they need a shell such as zsh or bash: with fish, Nushell or another shell that is not POSIX, Maya says so instead of saving an agent that cannot start.
- First run offers Custom… even when Maya finds none of the agents it knows by name.
- Sessions started with a Claude agent that uses its own config folder don't show on the board yet; Maya tells you when you pick one.

# 0.71.0

## New

- A button that waits on Maya now shows a spinner while it works, and a second click does nothing until it is done. This covers the buttons on the session cards, in the session window (Send, Apply and the answer menu), on My Work, Pull Requests, Deployments and Work items, in New session, Resume and Settings, and in the update bar.
- Ticking, reopening or deleting an item on My Work, dismissing or undoing a dismissed deployment, and renaming a session now show at once. If Maya cannot do it, the change is put back and Maya says why.

# 0.70.1

## Fixed

- On Windows, New session and Resume no longer fail with "could not open a terminal: The handle is invalid. (os error 6)". It could happen once Maya had reached a session's terminal, for example to type a reply or to bring the terminal forward.
- On Windows, a terminal window no longer appears for a moment now and then while Maya is open. It was Antigravity's updater, which started whenever Maya asked `agy` for its models or its usage. Maya no longer starts it; `agy` still updates itself when you run it in a terminal.
- Maya asks the installed agents for their models far less often. An assistant used to ask every ten minutes all day, for the board it sends its main; now it asks every six hours, and when you open New session or start a session with a list over ten minutes old.

# 0.70.0

## New

- New session can start in any folder, not only one in your projects directory. Choose "Other folder…" at the end of the Directory list and type the folder's full path, for example `~/work/api` or `/srv/app`. On another machine, the path is a folder on that machine. Maya keeps the last path you typed for the next time.

# 0.69.3

## Fixed

- A session started in a Native terminal no longer fails with "command not found: claude" when Maya was opened from the Dock, at login or by a banner. Native terminals now get the same PATH as your own terminal, which includes the folders your `~/.zshrc` adds.

# 0.69.2

## Fixed

- Maya's window no longer stops for a moment when you press Mute, switch a session window between the chat and terminal looks, open New session or Resume, or open Settings while sessions are working.
- The phone's screen no longer stops for a moment while the app reads its settings, the session list or its network status, for example while it saves a setting or reconnects to the main.
- A session window shows tool results while the session works, at most a few seconds late. Before, they could wait until something else on the card changed.
- A session window reads the history again only when the session wrote something new. The phone no longer asks the main for the history on every update, so an open session uses less battery and data.
- A session window with a long history updates with less work: the turns already shown are not prepared again.
- While a session window is open, or Maya's window is hidden, the board and My Work are not redrawn behind it. They catch up at once when you can see them again. The counts on the tabs still follow every change.
- On the phone, only the tab on screen is redrawn when sessions change.

# 0.69.1

## Fixed

- A session window opens with its history at once, and the history keeps up while the session works. Before, it could show "No transcript found." for a second or more while sessions were working.
- Replies, the buttons on a card (Stop, Close, Rename, answers to questions) and bringing a session's terminal forward respond without a pause while sessions are working.
- The phone and your other Mayas get answers from this Mac without that pause too.
- Maya uses much less processor time on the Mac to keep the board up to date.

# 0.69.0

## New

- You can reach your Mayas away from home through a relay that you host yourself. The guide in docs/relay.md sets one up on AWS Lightsail for about $5 a month. The relay cannot read anything that passes through it, and it lets in only your own devices.
- On the main, Settings → Devices has a Relay row. Join with the relay's address, account and password. The row shows whether the main is connected to the relay, and "Stop using the relay" leaves it again. If the relay no longer takes the login, or holds another Maya as the main, the row offers "Join again" with the address and account filled in, so you do not have to stop using the relay first.
- Your phone and your other Mayas learn about the relay by themselves. Away from home they connect through it when the home network does not answer for 3 seconds, or when what answers there cannot prove it is your main, and the link line says "Connected to … via relay". Devices show "Through … when away".
- Make main keeps working while you are away: the old main tells the relay which Maya is the main now, and the new main becomes reachable through it.
- Only the main can add devices on the relay, stay reachable through it, hand the main role on or stop using it. Your other devices can remove devices there, but never the main, so a lost or stolen phone cannot drop your group from the relay.
- New key on a main that uses a relay first tells the relay to drop the group, so the old key no longer gets in. If the relay cannot be told, the key stays as it was. Stop using the relay ends the connections that came through it at once. A relay you stop using, or leave for another, is told to forget your group; if it cannot be reached, Maya asks it again later, and New key waits until it can. New key on a Maya that was the relay's main, then turned Main off or handed the role on, also tells that relay to drop its old key first.
- The relay's install script leaves a Caddyfile it did not write as it is, and prints the site to add to it.
- Pairing a new device still happens at home, on the same network.

# 0.68.0

## New

- My Work has a search box. It is the same box as on Sessions, and what you type there searches both tabs. On My Work it searches the To do list (titles, who or where an item came from, an item's details and link, and its type) and the session columns. Cmd+F (Ctrl+F) opens it on either tab.
- "Start a session for this" on an action item now gives the agent a prompt that asks it to do the task, check that it works, and tick the item off in My Work when it is done. Before, the prompt was only the item's own text. You can change the prompt in Settings → Sessions → My Work → Start prompt.
- On the phone, My Work takes the place of Sessions once the phone is joined to a main, since My Work already shows every session column. The voice button and the banner for sessions to resume move to My Work. Sessions still shows before the phone joins, and when the main does not share its sessions.

## Fixed

- The phone's My Work columns are in the same order as on the desktop: To do, Idle, Working, Awaiting, Completed.

# 0.67.0

## New

- On a wide window, My Work shows all four session columns next to To do: Idle, Working, Awaiting decision and Completed, in the same order as on Sessions. The two tabs show only when the window is too narrow for all four.

## Fixed

- An action item you add now shows at once, at the top of the To do list. Before, it went to the bottom of the list while your pointer was over it, and moved to the top only after the pointer left.

# 0.66.1

## Fixed

- Maya stays quick with many sessions and to-dos. The window now redraws only the tab you are looking at, and only when something on it changed. Before, every running session's status line made Maya rebuild every tab about once a second.
- Maya's status line no longer leaves a temporary file behind each time Claude Code stops it early. The files it left before are removed when Maya starts.

# 0.66.0

## New

- The buttons on My Work now offer the session that is already on the job. The start button on an action item, Review on a pull request that asks for your review, and a new "Address the review" button on your own pull request with changes requested open the form with a "Send to" choice at the top. It is set to the running session that fits: the one that added the item, the one working on the pull request, or an idle one in the project on the computer where the item was added. When that is not clear, Maya checks which one fits and says "Maya is checking…".
- You still choose before anything is sent. Pick the session and press Send to type the prompt into it, or choose "New session" (or "New review session" for Review) to start a new one as before. A session that waits for a decision is listed but cannot be chosen. On the phone, the start button and Address the review pick by simple rules only, and Review works as it did.
- The To do list holds still while your pointer is over it, and for a second after it leaves. An item you cross off stays where it is, an item that disappears stays greyed in place, and new items go to the bottom. On the phone, the same holds while your finger is on the list.

# 0.65.1

## Fixed

- My Work shows your sessions the way it was meant to: To do on the left, and beside it two tabs. One shows the Working and Awaiting decision columns, the other the Idle and Completed columns, and each tab says how many sessions are behind it. The phone's column strip gains Idle.

# 0.65.0

## New

- My Work now shows the sessions that are working, in their own column between To do and Awaiting decision. On the phone, the column strip has a Working button too.
- The pull request and deployment rows on My Work say who they come from: who opened the pull request you are asked to review, who reviewed your own pull request, and who started the deployment.
- An action item on My Work has a new button to start a session for it. It opens the new-session form with the item already written as the prompt, on the computer and in the project the item came from when Maya knows them. Otherwise you pick the project, or on this computer you can leave it to Maya, who chooses it from the prompt. Nothing starts until you press Start, and your own unsent draft in the + form stays as it was.

# 0.64.0

## New

- A new My Work tab puts what is waiting on you in one list: your to do items (action items), the pull requests that ask for your review, the pull requests you reviewed, and the deployments waiting for your approval. An item you finish stays in the list for a day. Beside it, on the same tab, are the Awaiting and Completed columns: the sessions waiting for you and the ones that finished, with the same cards as the Sessions tab.
- Your action items are the same on all your Macs and on the phone. The Mac that is the main keeps the list; the others show it and change it from where you are. While the main is away, another Mac or the phone shows the last list it got and says so, and a change you make there is saved and shows when the main is back. An item an agent made shows which session it came from, with a button to open that session.
- Your agents can add to your list. Settings → Sessions → Maya tools (MCP) installs Maya's tools for Claude Code and for Codex with one button each, and shows what to paste for the other agents. An agent can add, change, finish, reopen and delete items, and read the list. When an agent adds one, you get a banner, under the same switch as a session that needs you, and it stays quiet when you are in quiet mode or Focus, or have muted Maya. When agents add several at once, you get one banner for all of them.
- Maya adds items and ticks them off when you ask, by voice or in Chat: "Maya, add review the release to my list", "Maya, I finished the release review".
- My Work is on the phone too, in its own tab.
- The phone can approve or reject a deployment once the main allows it: on the main, tick "Sees and controls all sessions" on the phone's row in the Devices list. On another Mac, answer a deployment on the main; the buttons there are off and say so.

# 0.63.0

## New

- A deployment waiting for someone else's approval can leave your Deployments list: click Dismiss on its row. Maya does not approve or reject it, so the person who owns it still decides. It stops counting on the Deployments tab, stays dismissed when Maya restarts, and is forgotten once it no longer waits. "2 dismissed · Show" at the bottom of the list shows the dismissed deployments again, each with Undismiss to put it back.

# 0.62.1

## Fixed

- A session waiting on a question or a permission shows its options again when Claude was running another step beside it, so you can answer in Maya. It showed only "Permission prompt", and you had to answer in the terminal.

# 0.62.0

## New

- Type `/` in a session's message box to see the commands that session has: the agent's own, your skills and commands, your plugins', and the project's, each with what it does. Tab or Enter fills one in; Enter sends a command you have typed in full, a plugin's command by its own short name too. It works for sessions on your other machines, and on the phone, where the agent's own commands show at once.

# 0.61.1

## Fixed

- On the phone, a session fills the screen again when the keyboard goes down. A swipe that started at the edge of the screen could fix a session's height, and every session opened later kept that height, with gaps above and below.

# 0.61.0

## New

- You can hide Maya's picture beside the release notes: turn off Settings → General → Show Maya beside release notes. She goes from Settings → Release Notes and from the What's new window after an update, and the notes take her space.

# 0.60.0

## New

- A row on the Pull Requests page says who the pull request is waiting on. Under the title there is a Reviewers list: everyone asked to review, with their GitHub handle and whether they approved, asked for changes, commented, or have not looked yet, and a count of how many of them approved. A team that was asked shows as one row until one of its members reviews. Every state has its own icon as well as its own colour.
- A row shows what Copilot made of the pull request, on its own line: running while the review it was asked for is outstanding, reviewed when it found nothing, and reviewed with the number of comments when it had something to say. Pull requests Copilot is not on do not show the line.
- A row whose branch has fallen behind says how far, for example "12 behind main", and offers an Update branch button that merges the base branch in, the same as GitHub's own. The button says when it is working, and says in the row itself when the forge refuses, which is usually a merge conflict.
- The rows have more room between their parts, and their buttons are the size every other button in Maya is.

## Fixed

- The Pull Requests page no longer loses what the pointer is on, every ten seconds, when it refreshes the "updated 2h ago" labels.

# 0.59.0

## New

- A multi-select question can be answered on its card. Tick the options you want, then press Send. Before, the card greyed out the options and said to open the session. The card and the session view show the same ticks, so you can start on one and finish on the other.
- A message you were typing in a session's window is kept when you close the window, and is back when you open that session again. It goes once you send it.

## Fixed

- A /command, !shell line or rename of 64 characters or more sent from Maya to a Claude Code session is sent at once. So is one that ends in `\`. Before, both stayed in the session's input with a new line after them.
- Ticking an answer to a multi-select question in the session view shows a ☑ and a gold border on the row. Before, the row did not change, so ticking looked like it did nothing.

# 0.58.0

## New

- Cards are Compact unless you pick another size in Settings → General → Cards. If you were on Spacious in 0.57.0, you move to Compact too, because 0.57.0 saved Spacious even when nobody had picked it. Compact or Roomy picked in 0.57.0 stays.

# 0.57.0

## New

- Session cards are calmer: the context, PR and cost sit in a thin footer beside plain icon buttons, the card shows its branch and model, and answers to a question are numbered rows. Click a card to open its chat; the Reply button is gone.
- Settings → General → Cards picks Compact, Roomy or Spacious cards. Spacious is the default.
- Pull Requests and Deployments show as one column of rows instead of a grid of cards.

# 0.56.0

## New

- A Coral rule can pick the statuses it lists in Settings → Work Items, so items already in review stay out of Work Items. A rule with none picked lists every open status, as before.

## Fixed

- Two quick changes in Settings → Work Items, such as ticking a status twice, no longer undo each other.

# 0.55.0

## New

- The Issues tab is now called Work Items, the same as its settings.
- Coral work items and defects show in Work Items beside your GitHub and GitLab issues. Connect Coral in Settings → Work Items with its address and a personal token. Start assigns the item to you, sets its status and opens a session in the product's repository.

# 0.54.0

## New

- Settings has a new look, on the computer and on the phone. Each screen is centred, with its settings grouped in cards, the help for each setting next to it, a switch for every on and off, and room to breathe.
- In Settings → Work Items, each source (GitHub, GitLab and each custom tool) folds up, and shows whether it is on while folded. Maya remembers which ones you left open.
- Settings → Release Notes shows Maya beside the notes.

## Fixed

- A Work Items rule's Labels and Repositories fields are wide enough to read again.

# 0.53.0

## New

- The Issues tab takes items from any project management tool. In Settings → Work Items, add a custom tool with a name and a command that prints your items as JSON. Its items show on the Issues tab under the tool's name, and you can filter by it. If the command fails, Maya shows its error above the lists, and your other issues still show.
- Start works on a custom tool's items too. A tool can have a second command that Start runs, so Maya can assign or move the item there; it gets the item as JSON on its input. When the item names no repository, Maya suggests one and you confirm it.
- Set "your name there" for a tool, and Start asks before it takes over an item that is assigned to someone else.
- Start no longer reuses a worktree that holds the work of another item. It tells you so instead.

# 0.52.2

## Fixed

- When GitHub's hourly request limit runs out, Maya now says so, with the time it resets ("GitHub's rate limit is used up until 08:58"), instead of saying your token was refused. She waits for the reset instead of asking again, and a pull request's badge stays on its card meanwhile.
- Maya uses far less of GitHub's limit, which your account shares with `gh` and other apps: she asks GitHub only for what changed since she last looked, and those answers do not count against the limit.

# 0.52.1

## Fixed

- The Issues tab no longer shows issues from archived GitHub repositories or GitLab projects, including ones a rule names.

# 0.52.0

## New

- Maya can ask your other machines. When you ask about something she has no record of, or tell her to ("ask the laptop what I noted about the deploy"), she asks the Maya on your other connected computers, and each one answers from its own Chat and notes. She says who she is asking first, and tells you when a machine is offline, cannot be asked (an older Maya, or one with no brain), or does not know. An answer from another machine never makes Maya act by herself: she tells you, and waits until you speak to her again.

# 0.51.0

## New

- An Issues tab lists your GitHub and GitLab issues, with filters by source, repository and status, and a search. Choose what shows in Settings → Work Items: rules by assignee, labels and repositories, and which labels are statuses.
- Start on an issue assigns it to you, sets its status, and starts Maya's agent on it in a fresh worktree of its repository. If someone else has the issue, Maya asks first. If the issue does not say which repository holds the code, Maya picks one and you confirm it. You can change what Start tells the agent in Settings → Work Items.
- Issues being worked on move to their own column, with their session's state and a button to open it.

# 0.50.0

## New

- After Maya updates, the first time it opens it shows what changed since the version you last used, on the computer and on the phone. Close it with Got it; all release notes stay in Settings › Release Notes.

# 0.49.3

## Fixed

- A session started in a Native terminal got no card on the board when Maya had been opened from inside a Claude Code session. When you closed its terminal window, the session seemed to end, but it kept running and you could not open it again. Now it gets its card as usual.

# 0.49.2

## Fixed

- On a Mac, Stop for a session in Terminal brought every Terminal window to the front and often pressed Esc in a different window, so the session did not stop, and another session could stop instead. Now only the session's window comes forward, Esc goes to that window only, and the app you were in comes back to the front. If Maya cannot bring the session's window to the front, she presses nothing and tells you.

# 0.49.1

## Fixed

- On a Mac, a click on one of Maya's notifications opened Script Editor. Now it brings Maya forward and opens the session that the notification is about. Maya now shows notifications under her own name, so macOS asks once whether to allow them. If you do not allow them, Maya shows them the old way.
- On Windows and Linux, a click on a notification also brings Maya forward and opens its session.
- A click on a pull request notification brings Maya forward.

# 0.49.0

## New

- Maya speaks a long reply in short parts, a paragraph or a few short ones at a time, and splits a very long paragraph at the end of a sentence. A local voice server no longer garbles the end of a long reply.
- While one part plays, Maya already makes the next, so the pauses between parts stay short.
- If the voice fails partway through a reply, Maya speaks the rest with the next voice in your list.

# 0.48.0

## New

- Every Maya (the computer, the phone and the `maya` command) now keeps your whole group of trusted devices. Pair a device once with a code. After that it never needs a code again, whichever Maya is the main.
- When you use Make main, every device follows the new main with no code. This includes a device that was off or away at that moment: when it is back it goes to the old main, which points it to the new one. This works only while the old main can still be reached. If it cannot, press Join on that device (no code).
- New Settings › Devices, on the computer and on the phone. It lists your devices, shows which one is the main and when each was last seen.
- Remove, from any Maya, takes a device out of every Maya. The main cannot be removed: make another Maya the main first.
- Join connects a Maya to a main that is already in your group, with no code. It asks for the main's address and port, filled in from the last ones seen.
- On the main, the list of paired devices, Make main and "Sees and controls all sessions" moved from Settings › Network to Settings › Devices.
- Only pairing with a code on the main adds a device. A stolen device that you remove cannot have slipped another device into your group.
- `maya devices` lists the group, and `maya devices join <name or id> <host>[:port]` joins a main in the group with no code; stop `maya run` first, as for `maya pair`. To remove a device, use a computer or the phone.
- New key now also clears the device list, because a new key is a new device.
- Upgrading: an assistant from 0.47 or earlier lists its main straight away after it upgrades. All your Mayas should run this version.

# 0.47.0

## New

- New Session and Resume have a Terminal picker. It starts on the terminal chosen in Settings, and changing it opens only that session somewhere else: Terminal, iTerm2 or Native on a Mac, Windows Terminal or Native on Windows, Terminal (tmux) or Native on Linux.
- On another machine or from the phone, the picker lists that machine's terminals and its own default. An assistant tells the main when its setting changes.

# 0.46.0

## New

- You can now answer a multi-select question from a session's window. Tick one or more options with a click, a number key, or the arrow keys and Enter. Press Send to answer. Chat about this works on these questions too. On the board, a multi-select card tells you to open the session to tick several.

## Fixed

- An answer you type yourself for a question now always goes in as your answer. Before, Maya sometimes typed a long answer into the question as a new line and did not send it.

# 0.45.0

## New

- A Native session's live terminal now opens on the main Maya for an assistant's session, and on the phone for the main's or an assistant's session. You watch it and type into it through the Maya that runs the session.
- The live terminal keeps the size of the Maya that runs it, and never resizes it from afar. The text shrinks to fit the width and height, down to a small limit, then the terminal scrolls and keeps the cursor line in view.
- On the phone, a row of extra keys sits under the live terminal: Esc, Tab, Ctrl+C and the arrow keys.
- After a dropped connection, the live terminal says "Connection lost. Reconnecting…" and tries again by itself every 2 seconds.
- Both Mayas, and the phone, need this version or later. Otherwise the session shows the transcript views, as before.

# 0.44.3

## Fixed

- The board, a session's window and Chat no longer flicker when they update. The card under the pointer keeps its highlight, a code block keeps its Copy button while you hover it, and a text selection or tooltip is no longer lost when a new turn arrives.

# 0.44.2

## Fixed

- Maya's window and the phone app start with less to load: the live terminal's code now loads only when a live terminal opens, so the phone never loads it.
- While a session's window shows its live terminal, Maya no longer reads the session's history again at each board refresh. It reads it again when you switch back to the chat look.
- A live terminal that is open when you change Maya's theme now takes the new theme's colours at once.
- In the light theme, muted text in a live terminal, such as zsh's suggestions, is grey again and not nearly black.
- When a Native session that reviews a pull request ends before it shows on the board, Maya names the pull request's folder, not the clones folder. The question before a quit names it the same way while the review is still starting.
- The question before a quit now shows even when part of Maya's window fails to start, and if "Quit anyway" fails, Maya says why.
- The question before a quit has a title, and Tab and Shift+Tab stay on its two buttons.
- A reply, an answer or a Stop that Maya types into a Native session now goes in after the keys you typed in its live terminal, not between them.
- A program that a Native session's terminal leaves running now ends with that terminal.
- If Maya cannot set up a Native session's terminal, the program it started no longer keeps running, and an error opening the terminal shows at once.
- A Native session that stops reading what is typed into it no longer holds up replies, answers and Stop for your other sessions, or the board. After 5 seconds Maya says that the session isn't reading its input.
- Rare cases where Maya could signal a process that was not hers, leave a live terminal at two sizes, or close without stopping her Native sessions are fixed. Finding which sessions are Native also takes less work at each board refresh.

# 0.44.1

## Fixed

- On the phone, a session opens under the top bar, like Chat, and tapping its reply box brings up the keyboard. The new-session and resume dialogs open the same way, and tapping a tab closes them.

# 0.44.0

## New

- Sessions can now run inside Maya, on macOS, Windows and Linux: choose Native in Settings › Sessions › New sessions open in. A Native session opens no terminal app; the other choices work as before.
- In the terminal look, a Native session's window is its live terminal and takes every key, including arrows, Esc, Tab, Ctrl+C, paste and slash commands such as /config. Copy and paste are Cmd+C and Cmd+V on macOS, and Ctrl+Shift+C and Ctrl+Shift+V on Windows and Linux. In the chat look, the reply box and the answer menu work as before.
- A card's Terminal button opens a Native session's window, in the look you last chose. In the terminal look, that is its live terminal.
- A Native session you start with the + button, resume on its own, or start to review a pull request opens its live terminal at once, before it shows on the board. A question such as whether to trust the folder, a login, or an error shows there.
- If a Native session ends before it shows on the board, Maya says which folder it was in and shows the last lines it printed.
- On Linux, a Native session takes typed keys without tmux.
- Native sessions stop when Maya quits. Quitting Maya, closing its window or restarting to update asks first when a Native session is working, or is still starting and not yet on the board. Logging out or shutting down is never held up.
- Native sessions that were open when Maya quit are offered back the next time it starts, in the Sessions tab or by voice ("Maya, resume my sessions"), and come back as Native.
- For now, another machine's Maya and the phone show a Native session as its chat and transcript, not as its live terminal.

# 0.43.0

## New

- Settings has a Release Notes page, on the desktop and on the phone, listing what each version of Maya brought, newest first.
- The phone's Network tab is now Settings: a list of groups (Network, Notifications, Voice, Session viewer, Release Notes), each opening its own page. Android's Back returns to the list.
- Each release on GitHub now opens with its release notes.

# 0.42.0

## New

- Every code block has a Copy button in its top-right corner, shown when the pointer is over it and always on a touch screen.

## Fixed

- Long lines in a code block wrap, so the block no longer covers the line below it, in the session window and in Chat.

# 0.41.0

## New

- A session's window shows small meters in its header: how full the context is, how much of each usage limit is used and when it resets, and the cost so far.
- The meters shrink with the window, and hovering shows the full numbers, the reset time and the account.
- Settings → Sessions has Install usage status line, which lets Claude Code sessions show their limits and Claude Code's own cost. Your own status line stays as it was.
- The `maya` command installs the usage status line too, with `maya statusline install`.
- Without the usage status line, a Claude Code session's cost is estimated from its tokens and marked "est.".
- Codex, Antigravity, Kiro CLI, Grok Build and OpenCode sessions show the usage and limits each agent shares.
- In the terminal look, the bottom line is the session's own Claude Code status line, in its colours.
- Sessions from paired machines show the same numbers on the main.

# 0.40.2

## Fixed

- On Windows, pairing and connecting to another Maya no longer fail when the other end is slow to answer.

# 0.40.1

## Fixed

- On phones where it still sat under the keyboard, a session card's reply box now stays above it.

# 0.40.0

## New

- New sessions can start in their own git worktree: tick New worktree, and the session gets its own folder on a new branch off the branch your checkout is on.
- While New worktree is ticked, the form warns that a closed worktree session cannot be resumed from the Resume list.
- A problem with the worktree, such as a folder that is not a git repository, shows in the form instead of in a terminal.
- The `maya` command starts a session in a worktree too, and a paired machine makes the worktree in its own folders.
- Pull-request reviews no longer use your own project checkout. Each repository is cloned once, and every review gets its own worktree of that clone.
- Pressing Review on a pull request whose review is still running says so instead of opening another terminal.
- Reviews work with OpenCode powering Maya for repositories that are not checked out under the projects directory.

## Fixed

- In the terminal look, your own messages sit on a lighter row, so they stand out between the agent's turns.

# 0.39.2

## Fixed

- On the phone, a session card's reply box stays above the keyboard.
- On the phone, a password manager's popup no longer sits over the reply box, takes the focus and makes the keyboard flicker.

# 0.39.1

## Fixed

- Fewer status reports are wrongly put in Awaiting Decision: a session counts as asking only when it has stopped because it needs something from you.
- Every finished message is judged again under the new rule.

# 0.39.0

## New

- On the phone, pull a notification down to read the whole question with its choices, or the whole last message of a finished turn.
- A question's first choices are buttons on the notification (up to three), numbered when a choice is too long to fit.
- A finished turn, or a question asked in plain words, takes a reply straight from the notification.
- When an answer from a notification fails, the notification comes back and says why.

# 0.38.1

## New

- A session whose last message asks you something in plain words stays in Awaiting Decision until you reply, instead of moving to Completed.
- Maya asks her own agent whether a finished message asks you something, and remembers the answer for that message.

## Fixed

- A session that stopped before reporting its last turn no longer shows Idle when its final message asks you something.
- On the phone, the box you type in stays above the keyboard, and the new-session form scrolls so its prompt, options and Start stay in reach.
- On the phone, the top bar fits the screen with the Chat tab, so full-screen cards and dialogs are no longer cut off at the right.

# 0.37.0

## New

- Maya's replies in Chat show as formatted text (lists, tables, code), and their links open in your browser.
- Aloud, Maya says her replies as plain words, kept short, and puts details such as paths on screen.

## Fixed

- Chat opens at the latest message.
- A web address in brackets or quotes is said as "a link" instead of letter by letter.
- Maya's announcements keep your own words as you wrote them.

# 0.36.0

## New

- A Deployments tab, next to Pull Requests, lists the GitHub Actions runs that wait for your approval, with Approve and Reject buttons.
- A run held behind another deployment shows under the run it waits on, with a link to that run.
- Maya checks for waiting deployments every two minutes, on the main or a Maya on its own.
- When the GitHub token lacks the permissions the Deployments tab needs, the tab names the permissions to add.

## Fixed

- On Windows, Maya's voice from your own speech server plays instead of failing.

# 0.35.1

## Fixed

- On the phone, a session window's header wraps onto more lines instead of squeezing the name, folder, model and branch over the state badge.
- On the phone, a password manager's autofill popup no longer appears while you type a reply and closes the keyboard.

# 0.35.0

## New

- The phone has a Chat tab: the main computer's Chat, with the same conversation, including the turns that were spoken.
- A message typed in the phone's Chat gets Maya's reply on both screens, and Cancel and Stop work as they do on the computer.
- The Chat tab shows only while the phone is joined to a main that lets it see and control the sessions.
- The phone now only joins a main computer. It can no longer be the main, and the computer no longer offers Make main for a phone.
- A phone that was the main opens with networking off and the Join screen. Choose "Act as main Maya" on one computer, then join the phone to it.
- The phone's first screen is Join, and its Network settings drop the pairing code, the paired machines, the port and Make main.
- The phone's persistent notification names the computer it is joined to ("Joined to desk", "Reconnecting to desk…").

## Fixed

- When a Chat message cannot be sent, Maya says so and puts the text back in the box.
- The phone shows why it could not reconnect to the main at start-up.
- The phone's Chat clears when the main removes the phone, turns its switch off, or cannot chat, so another main's conversation no longer shows.
- Send, Cancel and Stop in the phone's Chat are easier to tap.

# 0.34.1

## Fixed

- Files you paste or drop into a session's reply box now reach the session. Before, Maya showed the file, but the session never received it.

# 0.34.0

## New

- Settings › Keyboard chooses which Enter combinations send a message and which make a new line, with as many as you like for each. The setting applies to the Chat tab, a session's reply box and the new-session prompt.
- By default, Enter sends. Option+Enter and ⌘+Enter make a new line on a Mac, and Alt+Enter and Ctrl+Enter do on Windows and Linux.
- With the defaults, a session's reply box and the new-session prompt now send on Enter, and ⌘+Enter makes a new line.
- After you update, a notice tells you about this change once, with a button that opens Settings › Keyboard.
- The hints by each box show the key that sends in your setup.

# 0.33.0

## New

- Code blocks in the session viewer have colours by language, such as shell, SQL, TypeScript, Python and Rust. A block with no language stays plain.
- Inline code shows in its own colour.
- In the light theme, the viewer's terminal look is light too.

# 0.32.0

## New

- Maya has a light theme. Choose it in Settings › General › Theme. Dark stays the default.
- A light theme you saved shows from the moment Maya opens, with no flash of dark.

# 0.31.1

## Fixed

- On a Mac without iTerm2, replies to sessions in Terminal reach the terminal again. Since 0.30.0 they failed with "Part of the reply was typed into the terminal".

# 0.31.0

## New

- Maya can speak through a voice server that you run yourself, if it works like OpenAI's speech service, for example Chatterbox.
- Maya speaks with the first voice that works, in this order: ElevenLabs, then your voice server, then the built-in voice. A voice that fails is skipped for 5 minutes.
- In Settings, each remote voice has its own switch, in place of the single voice menu. The server's address, voice, model and key are set on each device, and the key is kept in your system's key store.
- "Try the voice" tells you which voices failed and which one spoke.
- Updating does not change the voice you hear.
- The project includes a ready-made Chatterbox server and a guide to running it.

# 0.30.1

## Fixed

- Maya can reach sessions whose terminal runs a shell wrapper, such as Kiro CLI's shell integration. Before, bringing the session forward, replying and Stop failed with "No Terminal tab found". This also applies to a wrapped shell in tmux on Linux.

# 0.30.0

## New

- Maya works with sessions in iTerm2. She can open, type into, bring forward and stop them, in any window, tab or split pane.
- On a Mac, Settings › Sessions › "New sessions open in" chooses Terminal or iTerm2. Terminal stays the default.
- Each new session opens in its own iTerm2 window.
- Stop works for iTerm2 sessions without Accessibility permission.

# 0.29.0

## New

- A Stop button on a working session does what Esc does in its terminal: the agent ends its turn and the session stays open. It works for Claude Code, Codex and OpenCode sessions.
- On a Mac, the first Stop can ask for Accessibility permission.
- When a session asks a question, the reply box becomes a menu like the agent's own. Pick an option, choose "Type something…" to answer in your own words, or choose "Chat about this".
- Stop and the new answers work from the laptop and the phone too.
- By voice, "stop \<session>" stops a session, and a spoken reply to an open question counts as an answer in your own words.
- Permission and plan menus, and questions that take more than one answer, are still answered in the terminal.

# 0.28.0

## New

- Codex, Grok, Kiro, Antigravity and OpenCode can now be Maya's long-running assistant brain too, like Claude Code. She remembers the conversation, does jobs herself and speaks up about her results.
- Maya never approves a permission request for the agent that is her brain.
- Her OpenCode brain session does not show on the board.
- Some limits: with Grok or Antigravity, the background helpers she starts cannot be listed or stopped, and with Codex she has no network access.

# 0.27.0

## New

- Maya's brain is now an assistant that remembers the conversation, between requests and across restarts. This works when Claude Code is her brain.
- She knows which session has just finished or started asking, so you do not always have to name it.
- She can send work to a session, start a new session in a repository or in a scratch folder, or do a small job herself and report back.
- She no longer asks "Yes?". She says what she will do and does it after 5 seconds. Say stop or no, correct her, or press Cancel to stop it, or say "yes" to run it at once.
- "Maya, stop" stops the work she is doing herself.
- She speaks up on her own about her own results and about the things you asked her to watch.
- A new Chat tab lets you type to her as well as talk. It has a status dot, the 5-second countdown with Cancel, and Stop while she works.
- The phone also runs announced actions after 5 seconds. When a request takes a long time, the phone says that the answer will be in Chat.
- On an assistant, Chat is read-only. When you make a different computer the main, it catches up on what happened on the old main.
- Settings → Debug (off by default) shows the Debug tab and her own card.
- When her session is down, and for brains other than Claude Code, she still answers in the quick one-request way she used before.

# 0.26.0

## New

- You can choose the wake word in Settings → Voice → Listening. If you leave it blank, the word is "Maya".
- Only the word she answers to changes. She still calls herself Maya.
- "\<your word>, yes" confirms, the same way "Maya, yes" does.
- The mic button, the voice panel and the listen switch show the word you chose.
- A phone uses its main's wake word, and gets a new word without reconnecting.

# 0.25.1

## Fixed

- A Claude Code session that ends its turn with a question now moves to Awaiting Decision while a background command it started is still running. Before, it stayed in Working until that command ended.

# 0.25.0

## New

- After a restart, the Sessions tab offers back the sessions that were running, with Resume all, Choose… and Dismiss. This works on the desktop and on the phone.
- The offer covers your paired machines too. Each session reopens in its own folder and terminal, on its own machine.
- "Maya, resume my sessions" does the same by voice.
- When a session cannot be resumed, Maya says why, for example that its folder is missing.
- A session you closed from its card is not offered after a restart. An offer you ignore goes away after a day.
- The session viewer shows what the terminal shows: each command's output, edit diffs with line numbers, how long the session has been working, and a status line with its model, folder, branch, pull request and context.
- The viewer has a terminal look that is like the agent's own terminal. Choose it in Settings → Sessions or with the `>_` button in the viewer.

## Fixed

- A session that has read screenshots no longer shows an almost empty history in the viewer.
- The viewer keeps a message that has a pasted image, and the reply before it.

# 0.24.0

## New

- Settings → Git turns GitHub and GitLab on or off, each on its own, so you can use both, either or neither.
- Each one takes a token. You can paste it, and Maya keeps it in your system's key store, or you can give the name of an environment variable that holds it.
- Maya no longer needs the `gh` command-line tool.
- GitLab merge requests show in the Pull requests tab beside GitHub pull requests, each with its site's mark. A session in a GitLab checkout shows "MR !12" on its card.
- A self-hosted GitLab works at its own address.
- A Test button for each provider says "Connected as @you" or tells you what is wrong.
- You can choose SSH (the default) or HTTPS for the clones Maya makes for reviews.
- When one provider fails, the tab keeps its last results and shows an error line for that provider.
- When you update, GitHub stays on. If `gh` is logged in, Maya takes its token, so you have nothing to set up.

# 0.23.0

## New

- The phone can talk to Maya. Tap the mic and speak, and your computer (the main) works out what you mean.
- Before it acts on a spoken request, the phone reads back what it will do and waits for a yes or a no, spoken or with the Yes and No buttons.
- The phone can listen for the wake word "Maya" (experimental). Turn it on in the Voice card on the Network tab.
- While the app is open, the phone says aloud when a session needs a decision or has finished. This happens only when Speak is on and the phone is not on silent, vibrate or Do Not Disturb.
- Spoken alerts come without a notification sound, so nothing plays over the speech.
- A mic bar on the phone's board shows what it heard and what it said. When microphone access is off, the bar has a button that opens the app's settings.
- Voice from the phone never brings a window forward or opens anything on the computer.

# 0.22.1

## Fixed

- Settings no longer leaves large gaps or mixes unrelated settings. It is now a sidebar of six groups (General, Sessions, Pull requests, Notifications, Voice and Network) that shows one group at a time and remembers the last one.
- Voice holds both speaking and listening, and Pull requests holds all the pull request settings.
- On a narrow window, each setting's label sits above its control.

# 0.22.0

## New

- Everything sent between Mayas is now encrypted and authenticated, and pairing uses the code without ever sending it.
- Every Maya has to pair again after this update; earlier pairings stop working. Maya says which ones need it.
- Settings › Network has New key, to give this Maya a new identity, and Forget main. The `maya` command has `pair --new-key`.
- Android release APKs are now signed with one key, so each new one installs over the one before.

## Fixed

- Make main's confirmation tells you to pair an offline assistant with the new main, instead of saying it needs no new pairing.
- On Linux, the `.deb` now installs the key-store tool Maya needs to start its network.

# 0.21.0

## New

- The phone can join a Maya that is already the main, and shows that main's board: every session on every machine.
- From the joined phone you can reply, answer and start sessions on any machine, and get a notification when one needs you.
- On first start, the phone offers Be the main or Join a main. Its Network tab can join a main, and shows which main it is connected to with a Leave button.
- The main has a switch for each phone, "Sees and controls all sessions", to allow or stop it.
- A phone that hands its main role away now keeps showing every session, instead of an empty board.

# 0.20.0

## New

- A search box over the Sessions board narrows the columns as you type, by repository, session name, agent or machine. Cmd+F (Ctrl+F) focuses it and Escape clears it.

# 0.19.1

## Fixed

- Multi-line replies to Claude Code are sent in full, instead of sometimes keeping a stray `\` and not being sent. This happened most on Windows.

# 0.19.0

## New

- The Pull Requests tab splits into Review Requested and Assignee, each with State and Repository filters. Maya remembers the last one you opened.
- Pull requests you have reviewed stay under Review Requested until they close, with a dot for your review: green for approved, blue for commented, red for changes requested.
- Under Assignee, the dot shows what the reviewers decided, with their names.
- Maya tells you when a pull request assigned to you is approved or needs changes, with a notification and, if speech is on, out loud. A setting turns this off.
- The tab's count shows only the pull requests waiting on you, and the spoken summary says which ones you reviewed and who reviewed yours.
- A pull request whose review is requested again counts as one to review.

# 0.18.0

## New

- Maya updates itself. A bar on the board offers each new release, and Settings has Check for updates.
- Where Maya cannot update itself (an `.msi` or `.deb` install, and the phone), the bar offers a Download link instead.

# 0.17.0

## New

- Settings has a Voice volume slider, from 10% to 100%. It applies to everything Maya says and to Try the voice; the notification sound keeps your system's volume.
- Maya's voice is quieter than before: the slider's 100% is softer than the old fixed volume.
- Try the voice now says "Maya here. Is my voice ok?"

# 0.16.0

## New

- The main can hand its role to a connected assistant with Make main in Settings › Network, and the other Mayas follow the new main without pairing again.
- Make main asks you to confirm first, and names any Maya that cannot follow or is offline.
- The phone can hand the main role over too. It then shows "Listening to" the new main with a Stop listening button, and can be made the main again later.
- The `maya` command follows the main when it moves to a new machine.

# 0.15.0

## New

- Replies you send through Maya are typed into the Claude Code session's terminal, so Claude Code takes them as your own words. A reply from the phone or another machine can now approve what the session asks.
- The reply box says "Sent as you", or warns when a reply could only go in as a message from another session, which cannot approve anything. This happens when the session runs in a terminal Maya cannot type into, such as iTerm, VS Code or Ghostty.
- While Claude Code shows a choice, Maya asks you to answer it before sending a reply.
- A session's history shows compactions and interrupts as short notices, shows pasted text without its wrapper, and labels messages from other sessions as such.

# 0.14.2

## Fixed

- The Android app shows Maya's icon instead of the Tauri logo.

# 0.14.1

## Fixed

- The Pull Requests tab works when Maya is opened from the Dock and your GitHub token is set in your shell's startup file, instead of asking you to run `gh auth login`.

# 0.14.0

## New

- Settings is regrouped into a grid of sections: Maya, Sessions, Notifications, Network and Voice assistant. It drops to two columns, then one, on narrower windows.
- Settings shows the version of Maya you are running.
- When this machine is the main, Settings › Network lists its addresses, so you know what host to type on an assistant. The list updates when the network changes.

# 0.13.0

## New

- Maya comes as an Android app. The phone is a main Maya: pair your computers with it and their sessions show on the phone's board.
- Upright, the phone shows one column at a time; swipe or tap the strip at the top to move between them. Sideways, it shows up to four.
- From the phone you can reply, answer a decision, attach a file and start or resume a session on a paired computer.
- The phone posts a notification when a session needs a decision or finishes a turn. Tapping it opens the session's card, even if Android had closed Maya.
- Maya keeps running on the phone with the screen off, behind a persistent notification. Keep Maya awake exempts it from battery optimisation.
- The phone's Network tab shows the pairing code and the phone's Wi‑Fi address, starts and stops the server, and turns the notifications on or off.
- Each release has an APK for the phone to download.

## Fixed

- A file over 20 MB is refused as soon as you pick or paste it, instead of being read first, which could crash the window.

# 0.12.1

## Fixed

- The Pull Requests tab and the cards' pull request buttons work when Maya is opened from the Dock or Finder.

# 0.12.0

## New

- OpenCode sessions show on the board, and OpenCode can power Maya.
- You can start, name, resume, reply to and close OpenCode sessions from Maya.
- OpenCode permission prompts and questions can be answered from the card.

# 0.11.0

## New

- Kiro CLI sessions show on the board, and Kiro CLI can power Maya.
- You can start, name, resume and reply to Kiro CLI sessions from Maya.
- Close works for every agent, not only Claude Code.

## Fixed

- The session window shows the model and effort pickers for Codex, Antigravity and Grok Build sessions.
- A main no longer freezes an assistant's cards when the assistant has a session from an agent the main does not know; that card shows as "Unknown agent".

# 0.10.0

## New

- You choose which agent powers Maya: Claude Code, Codex, Antigravity or Grok Build. Maya asks on first start, and Settings can change it.
- Maya's agent is the default for new sessions, resumes and reviews.
- You can resume past sessions of every agent, not only Claude Code.
- Compact, model, effort and mode controls work for the other agents where the agent supports them.
- Reviews run with the agent you choose, on a review prompt you can edit in Settings.

# 0.9.0

## New

- A line that starts with `!` runs as a shell command in a Claude Code session.

## Fixed

- The card's chat shows only your messages and the agent's answers, without subagent reports, notifications, command echoes or progress notes.

# 0.8.0

## New

- New sessions can start with Codex, Antigravity or Grok Build as well as Claude Code.
- New sessions can be given a name, which the card shows at once.
- The model, effort and mode choices follow the agent you pick.
- A main can start any agent installed on an assistant.

## Fixed

- You can rename a session of any agent from the session window, not only Claude Code.
- A Codex, Antigravity or Grok Build card shows the new name after a rename in the agent, without restarting Maya.

# 0.7.0

## New

- Idle and Completed Claude Code cards have a Close button that exits the session and closes its terminal.

# 0.6.0

## New

- A mute button in the top bar stops Maya speaking; banners still show, without a sound.
- When Maya cannot see your Focus mode on macOS, Settings says so and opens Full Disk Access for you.

## Fixed

- With Full Disk Access granted, Maya stays quiet under Do Not Disturb; before, she could keep speaking.

# 0.5.1

## New

- A message that starts with `/` runs as a slash command in the session instead of going to the model as text.
- The app icon shows how many sessions wait for a decision, across every machine on the board.
- A new decision makes the app icon ask for attention once.
- The session window takes most of the screen and resizes from any edge or corner, and remembers its size.

# 0.4.0

## New

- Maya runs on Linux (Ubuntu with GNOME, on Wayland or X11), voice included, as a `.deb` or an AppImage.
- On Linux, sessions Maya starts run in tmux, in a terminal window.

## Fixed

- Removing the Codex hook works when Codex's hooks file is empty.

# 0.3.0

## New

- Maya runs on Windows 10 and 11, voice included.
- On Windows, sessions open in Windows Terminal running Git Bash.
- Settings can install a Codex hook, and each hook button names its agent.
- Your own replies show as "You" in the conversation.

## Fixed

- Sessions in project folders whose names contain `.` or `_` show on the board on macOS.

# 0.2.0

## New

- Several Macs on one board: a main Maya shows the sessions of every assistant Maya paired with it.
- An assistant pairs with a main once, with a six-digit code that the main shows.
- From the main you can reply to, answer, start and resume sessions on an assistant.
- Notifications and voice commands on the main name the machine a session runs on.
- Settings › Network sets a Maya as a main or an assistant.
- A headless `maya` command runs an assistant on a machine with no desktop, such as a Linux box or a Mac over SSH.
- Sessions the main starts on a headless machine run in tmux, and the main shows how to attach to them.

# 0.1.0

## New

- Maya shows your Claude Code sessions on one board, in Idle, Working, Awaiting Decision and Completed columns.
- Codex, Antigravity and Grok Build sessions show on the board too, each with its agent's icon.
- Each column's count shows on the Sessions tab.
- A session that ends its turn with a question shows as Awaiting Decision.
- Settings installs the Claude hook, which makes Awaiting Decision and Completed exact.
- Clicking a card brings its Terminal window forward.
- You can reply to a session from its card, and read its conversation, with formatting, in the session window.
- Replies can carry files and images: drop them in or paste them.
- You can answer a session's question by picking one of its options on the card.
- The "+" starts a new session in a project folder, with the model, effort and mode you choose.
- You can change a running session's model and effort, and cycle its mode, from the session window.
- You can rename a session from the session window's title.
- You can resume a past session from the board.
- Each card shows how full the session's context is, with a Compact button from 75 percent.
- Cards show a button for the session's pull request when it has one.
- The Pull Requests tab lists the pull requests that ask for your review or are assigned to you, and reviews one in one click.
- A pull request card links to the session working on it.
- A notification tells you when a session needs a decision.
- Maya can speak instead of playing a sound: she says when a session needs a decision or is finished.
- An ElevenLabs voice is optional.
- Maya stays silent while a Focus mode is on.
- Voice commands: say "Maya, what's waiting on me?" or "Maya, tell \<session> to go ahead", and she answers aloud and acts on the board.
- Actions you give by voice are read back and wait for your "yes".
- Speech recognition uses Apple's recogniser, or a built-in Whisper model for Macs where Dictation is turned off.
- Maya installs on macOS with one command.
