//! The CLI's `Executor`: runs the main's commands with core's local session
//! actions over the tmux terminal, and describes this machine's board with
//! each card's tmux session name. Used while pairing (where it never runs a
//! command) and while `maya run` keeps a connection to the main open.

use maya_core::actions;
use maya_core::agents::AgentInfo;
use maya_core::launch;
use maya_core::model::Card;
use maya_core::net::client::{self, Executor};
use maya_core::net::protocol::CommandKind;
use maya_core::now_ms;
use maya_core::store::Store;
use maya_core::terminal::Terminal;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct CliExecutor {
    pub store: Arc<Mutex<Store>>,
    pub terminal: Arc<dyn Terminal>,
    /// Set by the watcher when the board may have changed.
    pub board_due: Arc<AtomicBool>,
    /// The tty `ps` reported for each pid the registry gave none for.
    ttys: Mutex<HashMap<i32, String>>,
    /// The agents this machine can start, for the main's New session modal.
    agents: fn() -> Vec<AgentInfo>,
}

impl CliExecutor {
    pub fn new(store: Arc<Mutex<Store>>, terminal: Arc<dyn Terminal>) -> Self {
        Self { store, terminal, board_due: Arc::new(AtomicBool::new(false)), ttys: Mutex::new(HashMap::new()), agents: maya_core::agents::snapshot }
    }

    /// Lists the agents with `agents` instead of asking the installed programs.
    pub fn with_agents(mut self, agents: fn() -> Vec<AgentInfo>) -> Self {
        self.agents = agents;
        self
    }

    /// The session's tty: the registry's, else the one `ps` reports (cached).
    fn tty_of(&self, pid: i32, registry_tty: Option<&str>) -> Option<String> {
        if let Some(t) = registry_tty {
            return Some(t.to_string());
        }
        let mut cache = self.ttys.lock().unwrap();
        if let Some(t) = cache.get(&pid) {
            return Some(t.clone());
        }
        let t = maya_core::tty::tty_for_pid(pid).ok()?;
        cache.insert(pid, t.clone());
        Some(t)
    }
}

fn data<T: serde::Serialize>(v: Result<T, String>) -> Result<Option<Value>, String> {
    v.and_then(|v| serde_json::to_value(v).map(Some).map_err(|e| e.to_string()))
}

impl Executor for CliExecutor {
    fn execute(&self, kind: CommandKind) -> Result<Option<Value>, String> {
        let l = actions::Local { store: &self.store, terminal: &*self.terminal };
        let done = |r: Result<(), String>| r.map(|_| None);
        match kind {
            CommandKind::Reply { session, text, attachments } => {
                let (maya_dir, exists) = {
                    let mut s = self.store.lock().unwrap();
                    (s.claude_dir().join("maya"), s.card_for(&session, now_ms()).is_some())
                };
                client::reply_with_attachments(&maya_dir, exists, &text, attachments, now_ms(), |text| actions::send_reply(&l, &session, &text)).map(|route| Some(route.data()))
            }
            CommandKind::Answer { session, ask_id, question, option } => done(actions::answer_question(&l, &session, ask_id, question, option)),
            CommandKind::Stop { session } => done(actions::stop_session(&l, &session)),
            CommandKind::Pick { session, ask_id, question, pick } => done(actions::answer_pick(&l, &session, ask_id, question, &pick)),
            CommandKind::Compact { session } => done(actions::compact_session(&l, &session)),
            CommandKind::Close { session } => done(actions::close_session(&l, &session)),
            CommandKind::Rename { session, name } => done(actions::rename_session(&l, &session, &name)),
            CommandKind::SetOption { session, setting, value } => done(actions::set_session_option(&l, &session, &setting, &value)),
            CommandKind::CycleMode { session } => done(actions::cycle_session_mode(&l, &session)),
            CommandKind::Slash { session, text } => done(actions::send_slash_command(&l, &session, &text)),
            CommandKind::Start { dir, prompt, options } => data(actions::start_session(&l, dir, prompt, options)),
            CommandKind::Resume { dir, session, agent, custom, .. } => done(actions::resume_relayed(&l, agent, custom.as_deref(), &dir, &session)),
            CommandKind::ListResumable { dir, agent, custom } => data(actions::list_resumable_sessions(&l, agent, custom.as_deref(), &dir)),
            CommandKind::History { session } => data(actions::remote_history(&l, &session)),
            CommandKind::ListCommands { session } => data(actions::session_commands(&l, &session)),
            CommandKind::Forget { sessions } => {
                self.store.lock().unwrap().forget_remembered(&sessions);
                self.board_due.store(true, Ordering::SeqCst);
                Ok(None)
            }
            // The client opens a handover itself (`client::handle`); it never reaches an executor.
            CommandKind::Promote { .. } => Err(maya_core::net::client::CANNOT_LEAD.into()),
            CommandKind::AskBrain { .. } => Err("This Maya has no brain to ask.".into()),
            CommandKind::Routine { .. } => Err("This machine runs no routines.".into()),
            CommandKind::Image { session, path } => data(actions::remote_image(&l, &session, &path)),
            CommandKind::Replies { session, after } => data(actions::session_replies(&l, &session, after.as_deref())),
        }
    }

    fn board(&self) -> (Vec<Card>, Vec<String>) {
        // The processes are listed without the store's lock, held only to merge.
        let gatherer = self.store.lock().unwrap().gatherer();
        let now = now_ms();
        let outside = gatherer.gather(now);
        let (mut cards, root, ttys) = {
            let mut s = self.store.lock().unwrap();
            let cards = s.refresh_with(now, outside);
            let ttys: Vec<Option<String>> = cards.iter().map(|c| s.session(&c.session_id).and_then(|r| r.tty).or_else(|| s.foreign(&c.session_id).and_then(|f| f.tty))).collect();
            (cards, s.config.projects_dir_path(), ttys)
        };
        // A pid that is gone may come back as another process: forget its tty.
        self.ttys.lock().unwrap().retain(|pid, _| cards.iter().any(|c| c.pid == *pid));
        // One lookup for the whole board: tmux lists its panes once, not once per card.
        let ttys: Vec<Option<String>> = cards.iter().zip(ttys).map(|(c, tty)| self.tty_of(c.pid, tty.as_deref())).collect();
        let wanted: Vec<String> = ttys.iter().flatten().cloned().collect();
        let names = self.terminal.names_for_ttys(&wanted);
        for (c, tty) in cards.iter_mut().zip(ttys) {
            c.terminal = tty.and_then(|t| names.get(&t).cloned());
        }
        let dirs = root.filter(|r| r.is_dir()).map(|r| launch::list_project_dirs(&r)).unwrap_or_default();
        (cards, dirs)
    }

    fn board_requested(&self) -> bool {
        self.board_due.swap(false, Ordering::SeqCst)
    }

    fn agents(&self) -> Option<Vec<AgentInfo>> {
        Some((self.agents)())
    }

    fn commands(&self) -> Option<Vec<maya_core::commands::AgentCommands>> {
        Some(maya_core::commands::shared())
    }

    fn remembered(&self) -> Option<Vec<maya_core::remembered::Remembered>> {
        Some(self.store.lock().unwrap().was_running())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maya_core::terminal::{Call, FakeTerminal};

    #[test]
    fn the_board_names_each_cards_tmux_session_by_its_tty() {
        let (dir, store) = maya_core::actions::test_support::store_with_session("s1", 4242);
        let fake = FakeTerminal::default();
        fake.names.lock().unwrap().insert("/dev/pts/3".into(), "maya-1a2b3c4d".into());
        let ex = CliExecutor::new(Arc::new(store), Arc::new(fake));
        let (cards, _) = ex.board();
        assert_eq!(cards[0].terminal.as_deref(), Some("maya-1a2b3c4d"));
        drop(dir);
    }

    /// Answers names only in bulk, and counts how often it is asked.
    #[derive(Default)]
    struct BulkOnly {
        bulk_calls: std::sync::atomic::AtomicUsize,
    }

    impl Terminal for BulkOnly {
        fn open(&self, _: &str, _: &std::path::Path, _: &str) -> Result<Option<String>, String> {
            unreachable!()
        }
        fn type_line(&self, _: &str, _: &str) -> Result<(), String> {
            unreachable!()
        }
        fn press_keys(&self, _: &str, _: &str) -> Result<(), String> {
            unreachable!()
        }
        fn type_reply(&self, _: &str, _: &[String]) -> Result<(), (usize, String)> {
            unreachable!()
        }
        fn focus(&self, _: &str) -> Result<(), String> {
            unreachable!()
        }
        fn name_for_tty(&self, _: &str) -> Option<String> {
            panic!("the board asks for every name at once")
        }
        fn names_for_ttys(&self, ttys: &[String]) -> HashMap<String, String> {
            self.bulk_calls.fetch_add(1, Ordering::SeqCst);
            ttys.iter().map(|t| (t.clone(), "maya-bulk".to_string())).collect()
        }
    }

    #[test]
    fn the_board_asks_the_terminal_for_every_name_in_one_call() {
        let (dir, store) = maya_core::actions::test_support::store_with_session("s1", 4242);
        let t = Arc::new(BulkOnly::default());
        let ex = CliExecutor::new(Arc::new(store), t.clone());
        let (cards, _) = ex.board();
        assert_eq!(cards[0].terminal.as_deref(), Some("maya-bulk"));
        assert_eq!(t.bulk_calls.load(Ordering::SeqCst), 1);
        drop(dir);
    }

    #[test]
    fn a_compact_command_is_typed_through_the_terminal() {
        let (dir, store) = maya_core::actions::test_support::store_with_session("s1", 4242);
        let fake = Arc::new(FakeTerminal::default());
        let ex = CliExecutor::new(Arc::new(store), fake.clone());
        assert_eq!(ex.execute(CommandKind::Compact { session: "s1".into() }), Ok(None));
        assert!(matches!(&fake.calls.lock().unwrap()[0], Call::Type { text, .. } if text == "/compact"));
        drop(dir);
    }

    #[test]
    fn the_main_is_told_what_was_running_here_when_maya_run_last_stopped() {
        let (dir, store) = maya_core::actions::test_support::store_with_session("s1", 4242);
        let claude = store.lock().unwrap().claude_dir().to_path_buf();
        let path = maya_core::remembered::path_in(&claude);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"heartbeatMs":1000,"sessions":[{"agent":"claude-code","sessionId":"was","dir":"/Users/x/dev/eye","name":"eye-9","firstSeenMs":1,"lastSeenMs":900}]}"#).unwrap();
        store.lock().unwrap().start_remembering(2_000);
        let ex = CliExecutor::new(Arc::new(store), Arc::new(FakeTerminal::default()));
        let offered = ex.remembered().expect("a CLI assistant reports what it remembers");
        assert_eq!(offered.iter().map(|e| e.session_id.as_str()).collect::<Vec<_>>(), ["was"]);
        drop(dir);
    }
}
