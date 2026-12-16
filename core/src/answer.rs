use crate::launch::check_choice;
use crate::model::{AwaitKind, Card, Question, State};

/// The slash command that compacts a running session's context.
pub const COMPACT: &str = "/compact";
/// The slash command that ends a Claude Code session.
pub const EXIT: &str = "/exit";

/// Escape, which interrupts the agent in a running session.
pub const ESC: &str = "\x1b";

/// Shift+Tab, which cycles the permission mode in a running session.
pub const SHIFT_TAB: &str = "\x1b[Z";

/// The slash command that changes `setting` to `value` in a running session.
/// Only the model and effort have such a command; the value must be in
/// the agent's own list and plain enough to type.
pub fn slash_command(setting: &str, value: &str, models: &[String], efforts: &[String]) -> Result<String, String> {
    let allowed: Vec<&str> = match setting {
        "model" => models.iter().map(String::as_str).collect(),
        "effort" => efforts.iter().map(String::as_str).collect(),
        _ => return Err(format!("Unknown setting: {setting}")),
    };
    if !crate::launch::plain_model_id(value) {
        return Err(format!("Unknown {setting}: {value}"));
    }
    check_choice(setting, value, &allowed)?;
    Ok(format!("/{setting} {value}"))
}

/// The longest session name the board will type.
pub const MAX_NAME_CHARS: usize = 60;

/// The slash command that renames a running session, after checking the name
/// is one non-blank line of at most `MAX_NAME_CHARS` characters.
pub fn rename_command(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("The name is empty.".into());
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("The name must be one line.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("The name is too long (over {MAX_NAME_CHARS} characters)."));
    }
    Ok(format!("/rename {name}"))
}

/// The longest command line the board will type.
pub const MAX_COMMAND_CHARS: usize = 2000;

/// Checks a command typed in the composer for the terminal: one non-blank
/// line of at most `MAX_COMMAND_CHARS` characters that is a `/command`,
/// with a name right after the slash, or a `!` shell line, with a command
/// somewhere after the bang. It is typed into the terminal as is.
pub fn check_terminal_command(text: &str) -> Result<String, String> {
    let line = text.trim();
    if !line.starts_with(['/', '!']) {
        return Err("A command starts with / or !.".into());
    }
    if line.chars().any(|c| c.is_control()) {
        return Err("A command must be one line.".into());
    }
    if line.starts_with('/') && (line.len() == 1 || line[1..].starts_with(char::is_whitespace)) {
        return Err("The command has no name after the slash.".into());
    }
    if line.starts_with('!') && line[1..].trim().is_empty() {
        return Err("There is no command after the !.".into());
    }
    if line.chars().count() > MAX_COMMAND_CHARS {
        return Err(format!("The command is too long (over {MAX_COMMAND_CHARS} characters)."));
    }
    Ok(line.to_string())
}

/// Typing into a session that is waiting on a prompt would answer it (the
/// Enter after the text lands on the picker), so refuse until it moves on.
pub fn check_free(card: &Card) -> Result<(), String> {
    let prose_ask = card.awaiting.as_ref().map_or(false, |a| a.kind == AwaitKind::Text);
    if card.state == State::Awaiting && !prose_ask {
        return Err("This session is waiting for a decision; answer it first.".into());
    }
    Ok(())
}

/// Most characters a reply typed into a terminal may have; the inbox takes more.
pub const TYPED_MAX_CHARS: usize = 20_000;

/// Most lines a typed reply may have, so typing it ends well inside the
/// time a phone or another Mac waits for the answer.
pub const TYPED_MAX_LINES: usize = 200;

/// `text` as keys that only ever type text: a tab becomes four spaces, and
/// escape sequences (colour codes, hyperlinks and titles, or Shift+Tab and
/// the arrows a terminal would act on) and the other control characters but
/// newline go.
fn typeable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            // A CSI sequence runs to its final byte, '@' to '~'.
            '\x1b' if chars.peek() == Some(&'[') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            // An OSC sequence (a hyperlink, a window title) runs to BEL or ESC \.
            '\x1b' if chars.peek() == Some(&']') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\x07' || (n == '\x1b' && chars.peek() == Some(&'\\')) {
                        if n == '\x1b' {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Alt+Enter, which adds a line to Claude Code's input.
pub const NEW_LINE: &str = "\x1b\r";

/// Enter in its CSI u form, which sends Claude Code's input.
pub const SEND: &str = "\x1b[13u";

/// The lines of a reply to Claude Code, to type with `NEW_LINE` between
/// them and `SEND` after the last (see `Terminal::type_reply`). Claude Code
/// turns `\` then any Enter into a new line and drops the `\`, so a line
/// that ends in `\` gets a space.
pub fn reply_lines(text: &str) -> Vec<String> {
    let text = typeable(text);
    text.trim_matches('\n').split('\n').map(keep_backslash).collect()
}

/// `line` with a space after a final `\`, which Claude Code would otherwise
/// drop and read, with the Enter after it, as a new line.
fn keep_backslash(line: &str) -> String {
    if line.ends_with('\\') { format!("{line} ") } else { line.to_string() }
}

/// A reply's lines as the keys that type and send it.
pub fn reply_keys(lines: &[String]) -> String {
    lines.join(NEW_LINE) + SEND
}

/// The picker must be on screen before any key is sent; PreToolUse fires just before it renders.
pub const OPEN_DELAY_MS: u64 = 1000;
/// Pause between the last answer and the Enter on the "Submit answers" screen.
pub const SUBMIT_DELAY_MS: u64 = 400;

/// Down-arrow escape sequences that move the picker cursor to `option_index`
/// (0-based). `do script` appends the Enter that selects it.
pub fn keys_for_option(option_index: usize) -> String {
    "\x1b[B".repeat(option_index)
}

/// A multi-question ask ends on a review screen that needs one more Enter.
pub fn needs_submit(question_index: usize, question_count: usize) -> bool {
    question_count > 1 && question_index + 1 == question_count
}

/// How a question is answered from Maya: an option, several options, the
/// user's own words (the "Type something" row) or setting the question aside
/// (the "Chat about this" row).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pick {
    Option { index: usize },
    Options { indexes: Vec<usize> },
    Own { text: String },
    Chat,
}

/// One thing to do in the terminal for a pick.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Type the text, then Enter.
    Line(String),
    /// Type the text, then send it as a reply is sent (`Terminal::type_reply`),
    /// so a long line's Enter is not read as part of the text.
    Reply(String),
    /// Wait this many milliseconds.
    Pause(u64),
}

/// `text` as the one line typed on the "Type something" row: control codes
/// gone, newlines and runs of whitespace one space, no blanks at the ends.
pub fn own_line(text: &str) -> Result<String, String> {
    if text.chars().count() > TYPED_MAX_CHARS {
        return Err(format!("Message is too long to type (over {} characters).", TYPED_MAX_CHARS));
    }
    let line = typeable(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return Err("Type an answer first.".into());
    }
    Ok(line)
}

/// The steps that answer `question` of `count` with `pick`: the arrows to its
/// row (and the text, on the own row), then the Enter that `Line` adds. The
/// last of several questions also confirms the review screen.
pub fn steps_for_pick(q: &Question, question: usize, count: usize, pick: &Pick) -> Vec<Step> {
    let submit = |mut steps: Vec<Step>| {
        if needs_submit(question, count) {
            steps.push(Step::Pause(SUBMIT_DELAY_MS));
            steps.push(Step::Line(String::new()));
        }
        steps
    };
    match pick {
        Pick::Option { index } => submit(vec![Step::Line(keys_for_option(*index))]),
        Pick::Own { text } => {
            let row = q.own.as_ref().map_or(q.options.len(), |o| o.row);
            submit(vec![Step::Reply(keys_for_option(row) + &keep_backslash(&own_line(text).unwrap_or_default()))])
        }
        Pick::Chat => vec![Step::Line(keys_for_option(q.chat_row.unwrap_or(q.options.len() + 1)))],
        Pick::Options { indexes } => steps_for_options(q, question, count, indexes),
    }
}

/// The steps that tick `indexes` of a multi-select question: one Enter
/// each, from the top down, as Enter leaves the cursor on the row it ticked;
/// then Enter on the Submit row (Next before the last question), the row
/// after the own row. The last question of a multi-select ask, even a
/// single one, ends on the review screen.
fn steps_for_options(q: &Question, question: usize, count: usize, indexes: &[usize]) -> Vec<Step> {
    let mut rows = indexes.to_vec();
    rows.sort_unstable();
    rows.dedup();
    let mut steps = Vec::new();
    let mut at = 0;
    for i in rows {
        steps.push(Step::Line(keys_for_option(i - at)));
        at = i;
    }
    steps.push(Step::Line(keys_for_option(q.options.len() + 1 - at)));
    if question + 1 == count {
        steps.push(Step::Pause(SUBMIT_DELAY_MS));
        steps.push(Step::Line(String::new()));
    }
    steps
}

const PICK_SEVERAL: &str = "Pick one or more options, then send them.";

/// Refuses unless the card is still waiting on the ask the buttons were
/// rendered for (`ask_id` is that ask's awaiting timestamp), the pick fits
/// the question and the picker has had time to appear.
pub fn check_pick(card: &Card, ask_id: u64, question: usize, pick: &Pick, now_ms: u64) -> Result<(), String> {
    let aw = match (&card.state, &card.awaiting) {
        (State::Awaiting, Some(aw)) if aw.kind != AwaitKind::Text && !aw.questions.is_empty() => aw,
        _ => return Err("This session is not waiting for a question.".into()),
    };
    if card.state_since != ask_id {
        return Err("The question has changed; look again.".into());
    }
    let Some(q) = aw.questions.get(question) else {
        return Err("That question has no such option.".into());
    };
    match pick {
        Pick::Option { .. } | Pick::Options { .. } if q.multi_select != matches!(pick, Pick::Options { .. }) => {
            return Err(if q.multi_select { PICK_SEVERAL } else { "That question takes one answer." }.into());
        }
        Pick::Options { indexes } if indexes.is_empty() => return Err(PICK_SEVERAL.into()),
        Pick::Options { indexes } if indexes.iter().any(|i| *i >= q.options.len()) => return Err("That question has no such option.".into()),
        Pick::Option { index } if *index >= q.options.len() => return Err("That question has no such option.".into()),
        Pick::Own { text } => {
            if q.own.is_none() {
                return Err("That question takes no answer of your own.".into());
            }
            own_line(text)?;
        }
        Pick::Chat if q.chat_row.is_none() => return Err("That question cannot be set aside.".into()),
        _ => {}
    }
    if now_ms.saturating_sub(card.state_since) < OPEN_DELAY_MS {
        return Err("Give the terminal a second to show the question.".into());
    }
    Ok(())
}

/// Refuses unless `option_index` of the question can be picked: `check_pick`
/// with a `Pick::Option`.
pub fn check(card: &Card, ask_id: u64, question_index: usize, option_index: usize, now_ms: u64) -> Result<(), String> {
    check_pick(card, ask_id, question_index, &Pick::Option { index: option_index }, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AwaitKind, Awaiting, Card, Choice, Question, State};

    fn q(n: usize, multi: bool) -> Question {
        Question {
            question: "Q?".into(),
            header: "H".into(),
            multi_select: multi,
            own: None,
            chat_row: None,
            options: (0..n).map(|i| Choice { label: format!("o{i}"), description: "".into() }).collect(),
        }
    }
    fn card(questions: Vec<Question>, since: u64) -> Card {
        Card {
            session_id: "s".into(),
            pid: 1,
            name: "n".into(),
            cwd: "/x".into(),
            state: State::Awaiting,
            state_since: since,
            snippet: "".into(),
            awaiting: Some(Awaiting { kind: AwaitKind::Question, detail: "Q?".into(), questions }),
            has_inbox: true,
            harness: crate::model::Harness::ClaudeCode,
            pr: None,
            context: None,
            machine: None,
            machine_address: None, machine_platform: None,
            terminal: None,
            stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None
        }
    }

    #[test]
    fn slash_commands_only_for_listed_values() {
        let models = vec!["opus".to_string(), "grok-4.7".to_string()];
        let efforts = vec!["xhigh".to_string()];
        assert_eq!(slash_command("model", "opus", &models, &efforts), Ok("/model opus".to_string()));
        assert_eq!(slash_command("model", "grok-4.7", &models, &efforts), Ok("/model grok-4.7".to_string()));
        assert_eq!(slash_command("effort", "xhigh", &models, &efforts), Ok("/effort xhigh".to_string()));
        assert!(slash_command("model", "gpt", &models, &efforts).unwrap_err().contains("model"));
        assert!(slash_command("effort", "turbo", &models, &efforts).unwrap_err().contains("effort"));
        assert!(slash_command("model", "opus; rm -rf", &models, &efforts).unwrap_err().contains("model"));
        assert!(slash_command("mode", "plan", &models, &efforts).unwrap_err().contains("setting"));
    }

    #[test]
    fn rename_command_takes_a_single_clean_line() {
        assert_eq!(rename_command("  maya board  "), Ok("/rename maya board".to_string()));
        assert!(rename_command("   ").unwrap_err().contains("empty"));
        assert!(rename_command("a\nb").unwrap_err().contains("one line"));
        assert!(rename_command("tab\there").unwrap_err().contains("one line"));
        assert!(rename_command(&"x".repeat(61)).unwrap_err().contains("60"));
        assert!(rename_command(&"x".repeat(60)).is_ok());
    }

    #[test]
    fn slash_commands_from_the_composer_are_one_named_line() {
        assert_eq!(check_terminal_command("  /compact  "), Ok("/compact".to_string()));
        assert_eq!(check_terminal_command("/review  the diff"), Ok("/review  the diff".to_string()));
        assert!(check_terminal_command("hello").unwrap_err().contains("/ or !"));
        assert!(check_terminal_command("/").unwrap_err().contains("no name"));
        assert!(check_terminal_command("/ compact").unwrap_err().contains("no name"));
        assert!(check_terminal_command("/compact\nmore").unwrap_err().contains("one line"));
        assert!(check_terminal_command("/x\x1b[B").unwrap_err().contains("one line"));
        let long = format!("/{}", "a".repeat(MAX_COMMAND_CHARS));
        assert!(check_terminal_command(&long).unwrap_err().contains("too long"));
    }

    #[test]
    fn shell_lines_from_the_composer_need_a_command_after_the_bang() {
        assert_eq!(check_terminal_command("!ls -la"), Ok("!ls -la".to_string()));
        assert_eq!(check_terminal_command("  ! git status  "), Ok("! git status".to_string()));
        assert!(check_terminal_command("!").unwrap_err().contains("no command"));
        assert!(check_terminal_command("!   ").unwrap_err().contains("no command"));
        assert!(check_terminal_command("!ls\npwd").unwrap_err().contains("one line"));
        let long = format!("!{}", "a".repeat(MAX_COMMAND_CHARS));
        assert!(check_terminal_command(&long).unwrap_err().contains("too long"));
    }

    #[test]
    fn compact_is_the_compact_slash_command() {
        assert_eq!(COMPACT, "/compact");
    }

    #[test]
    fn shift_tab_is_the_reverse_tab_sequence() {
        assert_eq!(SHIFT_TAB, "\x1b[Z");
    }

    #[test]
    fn typing_is_refused_while_the_session_awaits_a_decision() {
        let mut c = card(vec![q(2, false)], 1000);
        assert!(check_free(&c).unwrap_err().contains("waiting"));
        c.state = State::Working;
        c.awaiting = None;
        assert_eq!(check_free(&c), Ok(()));
        c.state = State::Idle;
        assert_eq!(check_free(&c), Ok(()));
        // A question asked in prose leaves the terminal at its prompt: typing is safe.
        c.state = State::Awaiting;
        c.awaiting = Some(Awaiting { kind: AwaitKind::Text, detail: "Go ahead?".into(), questions: vec![] });
        assert_eq!(check_free(&c), Ok(()));
    }

    #[test]
    fn keys_are_down_arrows_only() {
        assert_eq!(keys_for_option(0), "");
        assert_eq!(keys_for_option(2), "\x1b[B\x1b[B");
    }

    #[test]
    fn submit_only_after_last_of_several() {
        assert!(!needs_submit(0, 1));
        assert!(!needs_submit(0, 2));
        assert!(needs_submit(1, 2));
    }

    #[test]
    fn check_accepts_an_open_question_after_one_second() {
        assert_eq!(check(&card(vec![q(3, false)], 1000), 1000, 0, 2, 2000), Ok(()));
    }

    #[test]
    fn check_refuses_every_bad_case() {
        let c = card(vec![q(3, false), q(2, true)], 1000);
        assert!(check(&c, 1000, 0, 1, 1500).unwrap_err().contains("second"));
        assert!(check(&c, 1000, 0, 3, 2000).unwrap_err().contains("no such option"));
        assert!(check(&c, 1000, 2, 0, 2000).unwrap_err().contains("no such option"));
        assert_eq!(check(&c, 1000, 1, 0, 2000).unwrap_err(), PICK_SEVERAL);
        // The board rendered an earlier ask; the session has since moved to a new one.
        assert!(check(&c, 900, 0, 0, 2000).unwrap_err().contains("changed"));
        let mut working = c.clone();
        working.state = State::Working;
        working.awaiting = None;
        assert!(check(&working, 1000, 0, 0, 2000).unwrap_err().contains("not waiting"));
        let mut perm = c.clone();
        perm.awaiting = Some(Awaiting { kind: AwaitKind::Permission, detail: "Bash".into(), questions: vec![] });
        assert!(check(&perm, 1000, 0, 0, 2000).unwrap_err().contains("not waiting"));
    }

    #[test]
    fn reply_lines_split_on_newlines() {
        assert_eq!(reply_lines("go on"), vec!["go on"]);
        assert_eq!(reply_lines("a\nb\nc"), vec!["a", "b", "c"]);
    }

    #[test]
    fn reply_lines_keep_blank_lines_and_drop_carriage_returns_and_outer_newlines() {
        assert_eq!(reply_lines("a\n\nb"), vec!["a", "", "b"]);
        assert_eq!(reply_lines("a\r\nb\r\n"), vec!["a", "b"]);
        assert_eq!(reply_lines("\n\nhi\n"), vec!["hi"]);
    }

    #[test]
    fn reply_lines_keep_a_backslash_at_the_end_of_any_line() {
        assert_eq!(reply_lines("see C:\\"), vec!["see C:\\ "]);
        assert_eq!(reply_lines("a\\\nb"), vec!["a\\ ", "b"]);
    }

    #[test]
    fn reply_keys_put_alt_enter_between_lines_and_send_with_a_csi_u_enter() {
        let keys = reply_keys(&reply_lines("a\n\nb"));
        assert_eq!(keys, "a\x1b\r\x1b\rb\x1b[13u");
        // Every Enter follows an escape, so none is a bare carriage return
        // that Claude Code could read as text inside a long line.
        assert!(!keys.replace(NEW_LINE, "").contains('\r'));
        assert_eq!(reply_keys(&reply_lines("go on")), "go on\x1b[13u");
    }

    #[test]
    fn reply_lines_type_tabs_as_spaces_and_drop_control_keys() {
        assert_eq!(reply_lines("fn a() {\n\treturn 1;\n}"), vec!["fn a() {", "    return 1;", "}"]);
        // Coloured output pasted from a terminal: the colour codes go, the text stays.
        assert_eq!(reply_lines("\x1b[31merror\x1b[0m: boom"), vec!["error: boom"]);
        // Shift+Tab and Down as escape sequences, a bare Esc, a bell and DEL.
        assert_eq!(reply_lines("a\x1b[Zb\x1b[Bc\x1bd\x07e\x7f"), vec!["abcde"]);
    }

    #[test]
    fn reply_lines_drop_osc_sequences_with_their_payload() {
        // A terminal hyperlink, ended by ESC \, and a window title, ended by BEL.
        assert_eq!(reply_lines("see \x1b]8;;https://x.dev\x1b\\docs\x1b]8;;\x1b\\ now"), vec!["see docs now"]);
        assert_eq!(reply_lines("\x1b]0;my title\x07hello"), vec!["hello"]);
    }

    fn q_own(n: usize) -> Question {
        Question { own: Some(crate::model::OwnRow { label: "Type something".into(), row: n }), chat_row: Some(n + 1), ..q(n, false) }
    }

    #[test]
    fn option_steps_are_unchanged() {
        assert_eq!(steps_for_pick(&q(3, false), 0, 1, &Pick::Option { index: 2 }), vec![Step::Line("\x1b[B\x1b[B".into())]);
    }

    #[test]
    fn own_words_go_on_the_own_row_and_are_sent_as_a_reply() {
        assert_eq!(steps_for_pick(&q_own(2), 0, 1, &Pick::Own { text: "use redis".into() }), vec![Step::Reply("\x1b[B\x1b[Buse redis".into())]);
        // Claude Code turns `\` then Enter into a new line, as in a reply.
        assert_eq!(steps_for_pick(&q_own(2), 0, 1, &Pick::Own { text: "a\\".into() }), vec![Step::Reply("\x1b[B\x1b[Ba\\ ".into())]);
    }

    #[test]
    fn own_words_on_the_last_of_several_questions_still_submit() {
        let steps = steps_for_pick(&q_own(2), 1, 2, &Pick::Own { text: "x".into() });
        assert_eq!(steps, vec![Step::Reply("\x1b[B\x1b[Bx".into()), Step::Pause(SUBMIT_DELAY_MS), Step::Line("".into())]);
    }

    fn q_multi(n: usize) -> Question {
        let mut q = q(n, true);
        crate::claude_menus::ask_rows(&mut q);
        q
    }

    #[test]
    fn options_tick_each_row_then_submit_and_confirm() {
        // Enter ticks a row and leaves the cursor on it; Submit is past the own row.
        let steps = steps_for_pick(&q_multi(3), 0, 1, &Pick::Options { indexes: vec![2, 0, 2] });
        assert_eq!(
            steps,
            vec![
                Step::Line("".into()),
                Step::Line("\x1b[B\x1b[B".into()),
                Step::Line("\x1b[B\x1b[B".into()),
                Step::Pause(SUBMIT_DELAY_MS),
                Step::Line("".into()),
            ]
        );
    }

    #[test]
    fn options_before_the_last_question_go_on_to_the_next() {
        let steps = steps_for_pick(&q_multi(2), 0, 2, &Pick::Options { indexes: vec![1] });
        assert_eq!(steps, vec![Step::Line("\x1b[B".into()), Step::Line("\x1b[B\x1b[B".into())]);
    }

    #[test]
    fn chat_on_a_multi_select_question_is_past_the_submit_row() {
        assert_eq!(steps_for_pick(&q_multi(2), 0, 1, &Pick::Chat), vec![Step::Line("\x1b[B\x1b[B\x1b[B\x1b[B".into())]);
    }

    #[test]
    fn chat_goes_to_the_chat_row() {
        assert_eq!(steps_for_pick(&q_own(2), 0, 1, &Pick::Chat), vec![Step::Line("\x1b[B\x1b[B\x1b[B".into())]);
    }

    #[test]
    fn the_last_of_several_questions_still_submits() {
        let steps = steps_for_pick(&q_own(2), 1, 2, &Pick::Option { index: 0 });
        assert_eq!(steps, vec![Step::Line("".into()), Step::Pause(SUBMIT_DELAY_MS), Step::Line("".into())]);
        assert_eq!(steps_for_pick(&q_own(2), 0, 2, &Pick::Option { index: 0 }), vec![Step::Line("".into())]);
    }

    #[test]
    fn own_line_cleans_text() {
        assert_eq!(own_line("a\nb\tc\x1b[31m"), Ok("a b c".to_string()));
        assert_eq!(own_line("\x1b\x07"), Err("Type an answer first.".to_string()));
        assert!(own_line(&"x".repeat(TYPED_MAX_CHARS + 1)).unwrap_err().contains("too long"));
    }

    fn picks() -> Vec<Pick> {
        vec![Pick::Option { index: 0 }, Pick::Options { indexes: vec![0] }, Pick::Own { text: "hi".into() }, Pick::Chat]
    }

    #[test]
    fn check_pick_refuses_a_changed_ask_for_every_kind() {
        let c = card(vec![q_own(2)], 1000);
        for p in picks() {
            assert_eq!(check_pick(&c, 900, 0, &p, 2000).unwrap_err(), "The question has changed; look again.", "{p:?}");
        }
    }

    #[test]
    fn check_pick_respects_the_open_delay() {
        let c = card(vec![q_own(2)], 1000);
        for p in [Pick::Option { index: 0 }, Pick::Own { text: "hi".into() }, Pick::Chat] {
            assert!(check_pick(&c, 1000, 0, &p, 1500).unwrap_err().contains("second"), "{p:?}");
            assert_eq!(check_pick(&c, 1000, 0, &p, 2000), Ok(()), "{p:?}");
        }
    }

    #[test]
    fn check_pick_refuses_picks_the_question_does_not_take() {
        let c = card(vec![q(2, false), q_multi(2)], 1000);
        assert_eq!(check_pick(&c, 1000, 0, &Pick::Own { text: "x".into() }, 2000).unwrap_err(), "That question takes no answer of your own.");
        assert_eq!(check_pick(&c, 1000, 0, &Pick::Chat, 2000).unwrap_err(), "That question cannot be set aside.");
        assert_eq!(check_pick(&c, 1000, 0, &Pick::Options { indexes: vec![0] }, 2000).unwrap_err(), "That question takes one answer.");
        assert_eq!(check_pick(&c, 1000, 1, &Pick::Option { index: 0 }, 2000).unwrap_err(), "Pick one or more options, then send them.");
        assert_eq!(check_pick(&c, 1000, 1, &Pick::Own { text: "x".into() }, 2000).unwrap_err(), "That question takes no answer of your own.");
        assert_eq!(check_pick(&c, 1000, 1, &Pick::Options { indexes: vec![] }, 2000).unwrap_err(), "Pick one or more options, then send them.");
        assert!(check_pick(&c, 1000, 1, &Pick::Options { indexes: vec![0, 2] }, 2000).unwrap_err().contains("no such option"));
        assert_eq!(check_pick(&c, 1000, 1, &Pick::Options { indexes: vec![1, 0] }, 2000), Ok(()));
        assert_eq!(check_pick(&c, 1000, 1, &Pick::Chat, 2000), Ok(()));
        assert!(check_pick(&c, 1000, 0, &Pick::Option { index: 2 }, 2000).unwrap_err().contains("no such option"));
        assert!(check_pick(&c, 1000, 5, &Pick::Chat, 2000).unwrap_err().contains("no such option"));
        let c = card(vec![q_own(2)], 1000);
        assert_eq!(check_pick(&c, 1000, 0, &Pick::Own { text: "\x07".into() }, 2000).unwrap_err(), "Type an answer first.");
    }

    #[test]
    fn check_pick_takes_any_awaiting_kind_with_questions_but_text() {
        let mut c = card(vec![q_own(2)], 1000);
        c.awaiting.as_mut().unwrap().kind = AwaitKind::Permission;
        assert_eq!(check_pick(&c, 1000, 0, &Pick::Chat, 2000), Ok(()));
        c.awaiting.as_mut().unwrap().kind = AwaitKind::Text;
        assert!(check_pick(&c, 1000, 0, &Pick::Chat, 2000).unwrap_err().contains("not waiting"));
    }
}
