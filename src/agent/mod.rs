//! The conversation with the system's AI agent.

pub mod acp;
pub mod answer;
pub mod endpoint;
pub mod question;
pub mod redact;

use std::collections::HashMap;

use tokio::sync::mpsc::UnboundedSender;

use crate::words::{sv, tr};
use acp::{Command, Event, PermissionRequest};
use question::Question;

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// The panel has not been opened: nothing is connected.
    Off,
    Connecting,
    Disconnected(String),
    Idle,
    Working,
}

#[derive(Debug, Clone)]
pub enum Entry {
    /// `open`: show what was sent, not only the question.
    You { shown: String, sent: String, open: bool },
    Agent(String),
    Tool { title: String, failed: bool },
    Note(String),
    Problem(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Once,
    Always,
    Deny,
}

pub struct Agent {
    pub status: Status,
    pub entries: Vec<Entry>,
    pub permission: Option<PermissionRequest>,
    /// toolCallId -> its place in `entries`.
    tools: HashMap<String, usize>,
    /// Asked before the session was open.
    waiting: Option<String>,
    commands: Option<UnboundedSender<Command>>,
}

impl Agent {
    pub fn new() -> Self {
        Self {
            status: Status::Off,
            entries: Vec::new(),
            permission: None,
            tools: HashMap::new(),
            waiting: None,
            commands: None,
        }
    }

    /// Connect, the first time the panel is opened.
    pub fn connect(&mut self, start: impl FnOnce() -> UnboundedSender<Command>) {
        if self.commands.is_none() {
            self.commands = Some(start());
            self.status = Status::Connecting;
        }
    }

    fn command(&self, cmd: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(cmd);
        }
    }

    pub fn busy(&self) -> bool {
        self.status == Status::Working || self.waiting.is_some()
    }

    pub fn ask(&mut self, q: Question) {
        self.ask_with(q, endpoint::redactor());
    }

    /// The question as it would be sent, for the user to look at. None: the
    /// rules cannot be read.
    pub fn redacted(&mut self, q: Question) -> Option<Question> {
        self.redacted_with(q, endpoint::redactor())
    }

    fn redacted_with(&mut self, q: Question, redactor: Result<redact::Redactor, String>) -> Option<Question> {
        match redactor {
            Ok(r) => Some(Question { shown: r.redact(&q.shown), sent: r.redact(&q.sent) }),
            Err(e) => {
                self.entries.push(Entry::Problem(format!(
                    "{} {e}",
                    tr("Inget skickades: sekretessreglerna går inte att läsa.",
                       "Nothing was sent: the privacy rules cannot be read.")
                )));
                None
            }
        }
    }

    fn ask_with(&mut self, q: Question, redactor: Result<redact::Redactor, String>) {
        if self.busy() {
            return;
        }
        let Some(Question { shown, sent }) = self.redacted_with(q, redactor) else { return };
        self.entries.push(Entry::You { shown, sent: sent.clone(), open: false });
        match &self.status {
            Status::Idle => {
                self.status = Status::Working;
                self.command(Command::Prompt(sent));
            }
            Status::Disconnected(reason) => self.entries.push(Entry::Problem(reason.clone())),
            _ => self.waiting = Some(sent),
        }
    }

    /// Show or hide what was sent with a question.
    pub fn toggle(&mut self, entry: usize) {
        if let Some(Entry::You { open, .. }) = self.entries.get_mut(entry) {
            *open = !*open;
        }
    }

    pub fn stop(&mut self) {
        if self.waiting.take().is_none() {
            self.command(Command::Cancel);
        }
    }

    pub fn new_conversation(&mut self) {
        self.answer(Choice::Deny);
        self.entries.clear();
        self.tools.clear();
        self.waiting = None;
        if matches!(self.status, Status::Idle | Status::Working) {
            self.status = Status::Connecting;
        }
        // Without a connection too: the old one is not to be opened again.
        self.command(Command::NewSession);
    }

    pub fn answer(&mut self, choice: Choice) {
        let Some(p) = self.permission.take() else { return };
        let (option_id, note) = match (choice, &p.allow_always) {
            (Choice::Always, Some(always)) => (Some(always.clone()), if sv() {
                format!("Alltid tillåtet: {} körs nu utan att fråga. Ångra: sudo ai-approvals ask {}", p.title, acp::tool_name(&p.title))
            } else {
                format!("Always allowed: {} now runs without asking. Undo: sudo ai-approvals ask {}", p.title, acp::tool_name(&p.title))
            }),
            (Choice::Once | Choice::Always, _) => {
                (p.allow_once.clone(), format!("{}: {}", tr("Tillåtet en gång", "Allowed once"), p.title))
            }
            (Choice::Deny, _) => (p.reject_once.clone(), format!("{}: {}", tr("Nekat", "Denied"), p.title)),
        };
        self.entries.push(Entry::Note(note));
        self.command(Command::Answer { request_id: p.request_id, option_id });
    }

    pub fn on_event(&mut self, event: Event) {
        match event {
            Event::SessionStarted { reconnected, remembers } => {
                if reconnected && !self.entries.is_empty() {
                    self.entries.push(Entry::Note(if remembers {
                        tr("Ansluten igen. Samtalet fortsätter där det var.", "Connected again. The conversation goes on where it was.")
                    } else {
                        tr("Ansluten igen, i ett nytt samtal: agenten minns inte det som står ovanför.",
                           "Connected again, in a new conversation: the agent does not remember what is above.")
                    }.into()));
                }
                match self.waiting.take() {
                    Some(prompt) => {
                        self.status = Status::Working;
                        self.command(Command::Prompt(prompt));
                    }
                    None => self.status = Status::Idle,
                }
            }
            Event::Disconnected(reason) => {
                let asked = self.busy() || self.waiting.take().is_some() || self.permission.take().is_some();
                self.waiting = None;
                self.permission = None;
                if asked {
                    self.entries.push(Entry::Problem(reason.clone()));
                }
                self.status = Status::Disconnected(reason);
            }
            Event::Text(chunk) => match self.entries.last_mut() {
                Some(Entry::Agent(text)) => text.push_str(&chunk),
                _ => self.entries.push(Entry::Agent(chunk)),
            },
            Event::ToolCall { id, title } => {
                self.tools.insert(id, self.entries.len());
                self.entries.push(Entry::Tool { title, failed: false });
            }
            Event::ToolFailed { id } => {
                if let Some(Entry::Tool { failed, .. }) = self.tools.get(&id).and_then(|&i| self.entries.get_mut(i)) {
                    *failed = true;
                }
            }
            Event::Permission(p) => {
                // Only one question at a time can be seen, so an older one is refused.
                self.answer(Choice::Deny);
                self.permission = Some(p);
            }
            Event::TurnEnded => self.turn_ended(),
            Event::PromptFailed(e) => {
                self.entries.push(Entry::Problem(format!(
                    "{}: {e}. {}",
                    tr("Inget svar", "No answer"),
                    tr("Ligger nätet eller leverantören nere tar den lokala modellen över med: sudo ai-local on",
                       "If the network or the provider is down, the local model takes over with: sudo ai-local on")
                )));
                self.turn_ended();
            }
        }
    }

    fn turn_ended(&mut self) {
        self.permission = None;
        if self.status == Status::Working {
            self.status = Status::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    fn agent() -> (Agent, UnboundedReceiver<Command>) {
        let (tx, rx) = unbounded_channel();
        let mut a = Agent::new();
        a.connect(|| tx);
        (a, rx)
    }

    fn ask(a: &mut Agent, text: &str) {
        a.ask_with(Question { shown: text.into(), sent: text.into() }, redact::Redactor::new(&[], &[]));
    }

    fn permission(id: u64) -> Event {
        Event::Permission(PermissionRequest {
            request_id: id.into(),
            title: "actions: restart service".into(),
            arguments: String::new(),
            allow_once: Some("y".into()),
            allow_always: None,
            reject_once: Some("n".into()),
        })
    }

    #[test]
    fn a_question_waits_for_the_session_and_is_redacted() {
        let (mut a, mut rx) = agent();
        ask(&mut a, "varför? password=hunter2");
        assert!(rx.try_recv().is_err());
        a.on_event(Event::SessionStarted { reconnected: false, remembers: false });
        assert!(matches!(rx.try_recv(), Ok(Command::Prompt(p)) if p == "varför? password=[REDACTED]"));
        assert!(matches!(&a.entries[0], Entry::You { shown, .. } if !shown.contains("hunter2")));
        // One question at a time.
        ask(&mut a, "en till");
        assert!(rx.try_recv().is_err());
        a.on_event(Event::Text("Därf".into()));
        a.on_event(Event::Text("ör".into()));
        a.on_event(Event::TurnEnded);
        assert!(matches!(&a.entries[1], Entry::Agent(t) if t == "Därför"));
        assert_eq!(a.status, Status::Idle);
    }

    #[test]
    fn nothing_is_sent_when_the_rules_cannot_be_read() {
        let (mut a, mut rx) = agent();
        a.on_event(Event::SessionStarted { reconnected: false, remembers: false });
        a.ask_with(Question { shown: "x".into(), sent: "x".into() }, Err("trasig".into()));
        assert!(rx.try_recv().is_err());
        assert!(matches!(&a.entries[..], [Entry::Problem(p)] if p.contains("trasig")));
    }

    #[test]
    fn an_unanswered_approval_is_refused() {
        let (mut a, mut rx) = agent();
        a.on_event(permission(1));
        a.on_event(permission(2));
        assert!(matches!(rx.try_recv(), Ok(Command::Answer { request_id, option_id }) if request_id == 1 && option_id.as_deref() == Some("n")));
        // "Always" without such an option allows once.
        a.answer(Choice::Always);
        assert!(matches!(rx.try_recv(), Ok(Command::Answer { request_id, option_id }) if request_id == 2 && option_id.as_deref() == Some("y")));
        a.on_event(permission(3));
        a.new_conversation();
        assert!(matches!(rx.try_recv(), Ok(Command::Answer { option_id, .. }) if option_id.as_deref() == Some("n")));
        assert!(a.entries.is_empty() && a.permission.is_none());
    }

    #[test]
    fn a_lost_connection_does_not_send_old_questions_later() {
        let (mut a, mut rx) = agent();
        ask(&mut a, "hej");
        a.on_event(Event::Disconnected("nere".into()));
        a.on_event(Event::SessionStarted { reconnected: false, remembers: false });
        assert!(rx.try_recv().is_err());
        assert!(matches!(&a.entries[1], Entry::Problem(p) if p == "nere"));
        assert_eq!(a.status, Status::Idle);
    }

    #[test]
    fn the_conversation_goes_on_after_a_break() {
        let (mut a, mut rx) = agent();
        a.on_event(Event::SessionStarted { reconnected: false, remembers: false });
        ask(&mut a, "hej");
        a.on_event(Event::Text("Hej!".into()));
        a.on_event(Event::TurnEnded);
        a.on_event(Event::Disconnected("nere".into()));
        a.on_event(Event::SessionStarted { reconnected: true, remembers: true });
        assert!(matches!(&a.entries[..], [Entry::You { .. }, Entry::Agent(_), Entry::Note(n)] if !n.contains("minns inte") && !n.contains("not remember")));
        // A new conversation while there is no connection: the old one is
        // not to come back.
        a.on_event(Event::Disconnected("nere".into()));
        while rx.try_recv().is_ok() {}
        a.new_conversation();
        assert!(matches!(rx.try_recv(), Ok(Command::NewSession)));
        assert!(matches!(a.status, Status::Disconnected(_)));
    }

    #[test]
    fn failed_tools_are_marked() {
        let (mut a, _rx) = agent();
        a.on_event(Event::ToolCall { id: "t".into(), title: "systemd: unit status".into() });
        a.on_event(Event::ToolFailed { id: "t".into() });
        assert!(matches!(&a.entries[0], Entry::Tool { failed: true, .. }));
    }
}
