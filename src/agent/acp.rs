//! ACP (Agent Client Protocol) client for `goose serve`: JSON-RPC 2.0 over a
//! WebSocket at ws://host:port/acp with the secret in X-Secret-Key. The same
//! protocol as cosmic-applet-ai in felixarvid2/lfs, on a thread of its own
//! that keeps one session open and reconnects when goose restarts.
//!
//!   terminal -> goose  initialize, session/new, session/prompt (requests),
//!                      session/cancel (notification)
//!   goose -> terminal  session/update (notification),
//!                      session/request_permission (request)

use std::{collections::HashMap, time::Duration};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Error as WsError, Message as Ws, client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig},
};

use super::{answer::shown, endpoint};
use crate::words::{fill, tr};

const PROTOCOL_VERSION: u64 = 1;
/// goose's working directory for sessions: the agent's own home.
const AGENT_CWD: &str = "/var/lib/ai";
const MAX_ARGS_SHOWN: usize = 10_000;
/// The longest message that is read at all.
const MAX_MESSAGE: usize = 16 << 20;
/// As much of one answer as the panel takes, in bytes: many times what a model
/// writes. Whatever listens on goose's port could otherwise fill the memory.
const MAX_ANSWER: usize = 400_000;

/// From the connection to the terminal.
#[derive(Debug, Clone)]
pub enum Event {
    /// A new session is open (after connecting, or after Command::NewSession).
    /// `remembers`: it is the one from before the connection was lost.
    SessionStarted { reconnected: bool, remembers: bool },
    Disconnected(String),
    Text(String),
    ToolCall { id: String, title: String },
    ToolFailed { id: String },
    Permission(PermissionRequest),
    /// The answer to a prompt is complete.
    TurnEnded,
    PromptFailed(String),
    /// The rest of the answer is not shown.
    TooLong,
}

#[derive(Debug, Clone)]
pub struct PermissionRequest {
    /// JSON-RPC id of goose's request, echoed in the answer.
    pub request_id: Value,
    pub title: String,
    pub arguments: String,
    pub allow_once: Option<String>,
    pub allow_always: Option<String>,
    pub reject_once: Option<String>,
}

/// From the terminal to the connection.
#[derive(Debug, Clone)]
pub enum Command {
    Prompt(String),
    Cancel,
    /// option_id None cancels the request, which goose treats as a refusal.
    Answer { request_id: Value, option_id: Option<String> },
    NewSession,
}

type Out<'a> = &'a (dyn Fn(Event) + Send + Sync);

/// Start the connection's thread. It ends when the returned sender is dropped.
pub fn start(out: impl Fn(Event) + Send + Sync + 'static) -> mpsc::UnboundedSender<Command> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("agent".into())
        .spawn(move || match runtime() {
            Ok(rt) => rt.block_on(keep_connected(&out, rx)),
            Err(e) => out(Event::Disconnected(e.to_string())),
        })
        .expect("a thread for the agent");
    tx
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()
}

async fn keep_connected(out: Out<'_>, mut rx: mpsc::UnboundedReceiver<Command>) {
    let mut delay = 1u64;
    let mut was_connected = false;
    let mut session = None;
    loop {
        let End { opened, reason } = connection(out, &mut rx, was_connected, &mut session).await;
        was_connected |= opened;
        if opened {
            delay = 1;
        }
        let Some(reason) = reason else { return };
        out(Event::Disconnected(reason));
        // Wait before trying again; questions asked meanwhile try at once.
        let wait = tokio::time::sleep(Duration::from_secs(delay));
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                cmd = rx.recv() => match cmd {
                    None => return,
                    Some(Command::Prompt(_)) => out(Event::PromptFailed(tr("not connected to the agent").into())),
                    Some(Command::NewSession) => session = None,
                    Some(_) => {}
                },
            }
        }
        delay = (delay * 2).min(30);
    }
}

/// `ai-terminal --check [QUESTION]`: connect and open a session the way the
/// panel does, ask QUESTION if given and print the answer, without a window.
/// Approval questions are refused. Exit status 0 when all went well.
pub fn check(question: Option<String>) -> i32 {
    let question = match question.map(|q| endpoint::redactor().map(|r| r.redact(&q))).transpose() {
        Ok(q) => q,
        Err(e) => {
            eprintln!("ai-terminal: {e}");
            return 1;
        }
    };
    let (events_tx, events) = std::sync::mpsc::channel();
    let tx = start(move |e| {
        let _ = events_tx.send(e);
    });
    for event in events {
        match event {
            Event::SessionStarted { .. } => {
                println!("connected: session open");
                match &question {
                    Some(q) => drop(tx.send(Command::Prompt(q.clone()))),
                    None => return 0,
                }
            }
            Event::Text(t) => print!("{t}"),
            Event::ToolCall { title, .. } => println!("\n  tool: {title}"),
            Event::ToolFailed { id } => println!("\n  tool failed: {id}"),
            Event::TooLong => println!("\n  {}", tr("The rest of the answer is not shown: it is too long.")),
            Event::Permission(p) => {
                println!("\n  approval asked for {} {}: refused (--check never allows)", p.title, p.arguments);
                let _ = tx.send(Command::Answer { request_id: p.request_id, option_id: p.reject_once });
            }
            Event::TurnEnded => {
                println!("\nanswer complete");
                return 0;
            }
            Event::PromptFailed(e) => {
                eprintln!("\nquestion failed: {e}");
                return 1;
            }
            Event::Disconnected(reason) => {
                eprintln!("ai-terminal: {reason}");
                return 1;
            }
        }
    }
    1
}

#[derive(Clone, Copy)]
enum Pending {
    Initialize,
    NewSession,
    LoadSession,
    Prompt,
}

#[derive(Default)]
struct Conn {
    next_id: u64,
    pending: HashMap<u64, Pending>,
    session: Option<String>,
    /// goose can open an old session.
    loads: bool,
    prompting: bool,
    tools: HashMap<String, String>,
    /// How much of the answer has come, and whether that was too much.
    received: usize,
    cut: bool,
}

impl Conn {
    fn request(&mut self, kind: Pending, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.pending.insert(self.next_id, kind);
        json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
    }

    /// An empty mcpServers list keeps the extensions of goose's config.yaml.
    fn new_session(&mut self) -> Value {
        self.request(Pending::NewSession, "session/new", json!({"cwd": AGENT_CWD, "mcpServers": []}))
    }

    /// The one from before, if there is one and goose can.
    fn open_session(&mut self, before: Option<&String>) -> Value {
        match before.filter(|_| self.loads) {
            Some(sid) => self.request(Pending::LoadSession, "session/load", json!({"sessionId": sid, "cwd": AGENT_CWD, "mcpServers": []})),
            None => self.new_session(),
        }
    }

    /// Takes `n` of what one answer may be. The first time there is not enough,
    /// goose is asked to stop and the user is told.
    fn room(&mut self, n: usize, send: &mut Vec<Value>, out: impl Fn(Event)) -> bool {
        self.received = self.received.saturating_add(n);
        if self.received > MAX_ANSWER && !self.cut {
            self.cut = true;
            send.extend(self.cancel());
            out(Event::TooLong);
        }
        !self.cut
    }

    fn cancel(&self) -> Option<Value> {
        let sid = self.session.as_ref().filter(|_| self.prompting)?;
        Some(json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": sid}}))
    }
}

/// How a connection ended: whether a session was opened, and why. No reason:
/// the terminal is closing.
struct End {
    opened: bool,
    reason: Option<String>,
}

/// `memory`: the session that is, or was, open.
async fn connection(out: Out<'_>, rx: &mut mpsc::UnboundedReceiver<Command>, reconnecting: bool, memory: &mut Option<String>) -> End {
    let mut opened = false;
    let reason = talk(out, rx, reconnecting, &mut opened, memory).await.err();
    End { opened, reason }
}

async fn talk(
    out: Out<'_>,
    rx: &mut mpsc::UnboundedReceiver<Command>,
    reconnecting: bool,
    opened: &mut bool,
    memory: &mut Option<String>,
) -> Result<(), String> {
    let ep = endpoint::endpoint()?;
    let mut req = ep.url.as_str().into_client_request().map_err(|e| format!("{}: {e}", ep.url))?;
    let secret = HeaderValue::from_str(&ep.secret).map_err(|_| "the ACP secret is not a valid header value")?;
    req.headers_mut().insert("X-Secret-Key", secret);
    let limits = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    let ws = match tokio::time::timeout(Duration::from_secs(10), connect_async_with_config(req, Some(limits), false)).await {
        Err(_) => return Err(format!("{} {}", tr("No answer from goose at"), ep.url)),
        Ok(Err(WsError::Http(r))) if r.status().as_u16() == 401 => {
            return Err(tr("goose refused the ACP secret (401). Run system/install-agent.sh again.").into());
        }
        Ok(Err(e)) => {
            return Err(format!("{} {} ({e}). {}", tr("Cannot reach goose at"), ep.url,
                               tr("Is ai-goose.service running?")));
        }
        Ok(Ok((ws, _))) => ws,
    };
    let lost = |e: WsError| format!("{}: {e}", tr("The connection to goose was lost"));
    let (mut sink, mut incoming) = ws.split();
    let mut conn = Conn::default();
    let mut first_session = true;

    let init = conn.request(Pending::Initialize, "initialize", json!({
        "protocolVersion": PROTOCOL_VERSION,
        // No file system or terminal access for the agent through us.
        "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false},
                               "terminal": false},
        "clientInfo": {"name": "ai-terminal", "version": env!("CARGO_PKG_VERSION")},
    }));
    sink.send(text(&init)).await.map_err(lost)?;

    loop {
        let mut send: Vec<Value> = Vec::new();
        tokio::select! {
            msg = incoming.next() => {
                let raw = match msg {
                    None | Some(Ok(Ws::Close(_))) => {
                        return Err(tr("goose closed the connection").into());
                    }
                    Some(Err(e)) => return Err(lost(e)),
                    Some(Ok(Ws::Text(t))) => t,
                    Some(Ok(_)) => continue,   // ping/pong are answered by tungstenite
                };
                let Ok(msg) = serde_json::from_str::<Value>(raw.as_str()) else { continue };
                match classify(&msg) {
                    Incoming::Response { id, result } => match (conn.pending.remove(&id), result) {
                        (Some(Pending::Initialize), Ok(result)) => {
                            conn.loads = result.pointer("/agentCapabilities/loadSession") == Some(&Value::Bool(true));
                            send.push(conn.open_session(memory.as_ref()));
                        }
                        (Some(Pending::NewSession), Ok(result)) => {
                            let sid = result.get("sessionId").and_then(Value::as_str)
                                .ok_or("goose sent no session id")?;
                            conn.session = Some(sid.to_string());
                            memory.clone_from(&conn.session);
                            *opened = true;
                            out(Event::SessionStarted { reconnected: reconnecting && first_session, remembers: false });
                            first_session = false;
                        }
                        // All that was said has come again before this, and
                        // been passed over: the panel has it already.
                        (Some(Pending::LoadSession), Ok(_)) => {
                            conn.session.clone_from(memory);
                            *opened = true;
                            out(Event::SessionStarted { reconnected: true, remembers: true });
                            first_session = false;
                        }
                        // It may have been removed.
                        (Some(Pending::LoadSession), Err(_)) => {
                            *memory = None;
                            send.push(conn.new_session());
                        }
                        (Some(Pending::Prompt), result) => {
                            conn.prompting = false;
                            out(match result {
                                Ok(_) => Event::TurnEnded,
                                Err(e) => Event::PromptFailed(e),
                            });
                        }
                        (Some(Pending::Initialize | Pending::NewSession), Err(e)) => {
                            return Err(format!("goose: {e}"));
                        }
                        (None, _) => {}
                    },
                    Incoming::Request { id, method, params } => {
                        if method == "session/request_permission" {
                            let p = permission(id.clone(), &params, &conn.tools);
                            // Its arguments are only there until it is answered.
                            if conn.room(100 + p.title.len(), &mut send, out) {
                                out(Event::Permission(p));
                            } else {
                                send.push(answer(id, None));
                            }
                        } else {
                            // fs/*, terminal/*: we announce no such capabilities.
                            send.push(json!({"jsonrpc": "2.0", "id": id, "error": {
                                "code": -32601, "message": format!("method not supported: {method}")}}));
                        }
                    }
                    // Words of a session that has been closed do not belong in the new one.
                    Incoming::Update { session, update } => {
                        if !conn.cut && (session.is_none() || session == conn.session) {
                            let left = MAX_ANSWER.saturating_sub(conn.received);
                            match update_event(&update, &mut conn.tools) {
                                Some(Event::Text(mut t)) => {
                                    let room = conn.room(t.len() + 8, &mut send, |_| {});
                                    t.truncate(t.floor_char_boundary(left));
                                    out(Event::Text(t));
                                    if !room {
                                        out(Event::TooLong);
                                    }
                                }
                                Some(Event::ToolCall { id, title }) if conn.room(100 + id.len() + title.len(), &mut send, out) => {
                                    out(Event::ToolCall { id, title });
                                }
                                Some(e @ Event::ToolFailed { .. }) if conn.room(100, &mut send, out) => out(e),
                                _ => {}
                            }
                        }
                    }
                    Incoming::Other => {}
                }
            }
            cmd = rx.recv() => match cmd {
                None => return Ok(()),
                Some(Command::Prompt(prompt)) => match (&conn.session, conn.prompting) {
                    (None, _) => out(Event::PromptFailed(
                        tr("the session is not open yet").into())),
                    (Some(_), true) => out(Event::PromptFailed(
                        tr("the agent is still answering").into())),
                    (Some(sid), false) => {
                        let params = json!({"sessionId": sid, "prompt": [{"type": "text", "text": prompt}]});
                        send.push(conn.request(Pending::Prompt, "session/prompt", params));
                        (conn.received, conn.cut) = (0, false);
                        conn.tools.clear();
                        conn.prompting = true;
                    }
                },
                Some(Command::Cancel) => send.extend(conn.cancel()),
                Some(Command::Answer { request_id, option_id }) => send.push(answer(request_id, option_id)),
                Some(Command::NewSession) => {
                    send.extend(conn.cancel());
                    *memory = None;
                    // Nor is the cancelled answer's end, or a session that was
                    // about to open, the new one's business.
                    conn.pending.retain(|_, p| matches!(p, Pending::Initialize));
                    conn.prompting = false;
                    conn.session = None;
                    conn.tools.clear();
                    if conn.pending.is_empty() {
                        send.push(conn.new_session());
                    }
                }
            },
        }
        for msg in send {
            sink.send(text(&msg)).await.map_err(lost)?;
        }
    }
}

fn text(v: &Value) -> Ws {
    Ws::Text(v.to_string().into())
}

#[derive(Debug, PartialEq)]
enum Incoming {
    Response { id: u64, result: Result<Value, String> },
    Request { id: Value, method: String, params: Value },
    Update { session: Option<String>, update: Value },
    Other,
}

fn classify(msg: &Value) -> Incoming {
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
        (None, Some(id)) => {
            let Some(id) = id.as_u64() else { return Incoming::Other };
            let result = match msg.get("error") {
                Some(e) => {
                    let mut text = e.get("message").and_then(Value::as_str).unwrap_or("error").to_string();
                    if let Some(data) = e.get("data").filter(|d| !d.is_null()) {
                        let data = data.as_str().map(str::to_string).unwrap_or_else(|| data.to_string());
                        text = format!("{text}: {data}");
                    }
                    text.truncate(text.floor_char_boundary(2000));
                    Err(text)
                }
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            };
            Incoming::Response { id, result }
        }
        (Some(method), Some(id)) => Incoming::Request { id: id.clone(), method: method.to_string(), params },
        (Some("session/update"), None) => Incoming::Update {
            session: params.get("sessionId").and_then(Value::as_str).map(str::to_string),
            update: params.get("update").cloned().unwrap_or(Value::Null),
        },
        _ => Incoming::Other,
    }
}

fn update_event(update: &Value, tools: &mut HashMap<String, String>) -> Option<Event> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    match update.get("sessionUpdate").and_then(Value::as_str)? {
        "agent_message_chunk" => {
            let content = update.get("content")?;
            (s(content, "type")? == "text").then(|| Event::Text(s(content, "text").unwrap_or_default()))
        }
        "tool_call" => {
            let id = s(update, "toolCallId").unwrap_or_default();
            let title = s(update, "title").unwrap_or_else(|| "tool".into());
            tools.insert(id.clone(), title.clone());
            Some(Event::ToolCall { id, title: shown(&title) })
        }
        "tool_call_update" if s(update, "status").as_deref() == Some("failed") => {
            Some(Event::ToolFailed { id: s(update, "toolCallId").unwrap_or_default() })
        }
        _ => None,
    }
}

fn permission(request_id: Value, params: &Value, tools: &HashMap<String, String>) -> PermissionRequest {
    let call = params.get("toolCall").cloned().unwrap_or(Value::Null);
    let title = call
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| call.get("toolCallId").and_then(Value::as_str).and_then(|id| tools.get(id).cloned()))
        .unwrap_or_else(|| "tool".into());
    let arguments = match call.get("rawInput") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(m)) if m.is_empty() => String::new(),
        Some(Value::String(s)) => short(s),
        Some(v) => short(&v.to_string()),
    };
    let options = params.get("options").and_then(Value::as_array).cloned().unwrap_or_default();
    let option = |kind: &str| {
        options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
            .and_then(|o| o.get("optionId").and_then(Value::as_str))
            .map(str::to_string)
    };
    PermissionRequest {
        request_id,
        title: shown(&title),
        arguments,
        allow_once: option("allow_once"),
        allow_always: option("allow_always"),
        reject_once: option("reject_once"),
    }
}

/// What the user says yes or no to: its beginning and its end, and how much
/// there is between them that is not shown.
fn short(text: &str) -> String {
    let text = shown(text);
    let n = text.chars().count();
    if n <= MAX_ARGS_SHOWN {
        return text;
    }
    let at = |i: usize| text.char_indices().nth(i).map_or(text.len(), |(i, _)| i);
    let left_out = fill("[… {n} characters are not shown …]", &[("n", &(n - MAX_ARGS_SHOWN))]);
    format!("{}\n\n{left_out}\n\n{}", &text[..at(MAX_ARGS_SHOWN / 2)], &text[at(n - MAX_ARGS_SHOWN / 2)..])
}

fn answer(request_id: Value, option_id: Option<String>) -> Value {
    let outcome = match option_id {
        Some(id) => json!({"outcome": "selected", "optionId": id}),
        None => json!({"outcome": "cancelled"}),
    };
    json!({"jsonrpc": "2.0", "id": request_id, "result": {"outcome": outcome}})
}

/// goose's tool name from the title it shows ("actions: restart service" ->
/// "actions__restart_service"), as `ai-approvals` takes it.
pub fn tool_name(title: &str) -> String {
    // goose may add the main argument after " · ", which is not part of the name.
    let title = title.split(" · ").next().unwrap_or(title);
    match title.split_once(": ") {
        Some((ext, rest)) => format!("{ext}__{}", rest.replace(' ', "_")),
        None => title.replace(' ', "_"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_messages() {
        assert_eq!(
            classify(&json!({"jsonrpc": "2.0", "id": 3, "result": {"sessionId": "s"}})),
            Incoming::Response { id: 3, result: Ok(json!({"sessionId": "s"})) }
        );
        assert_eq!(
            classify(&json!({"id": 4, "error": {"code": -32603, "message": "Internal error", "data": "no cwd"}})),
            Incoming::Response { id: 4, result: Err("Internal error: no cwd".into()) }
        );
        assert_eq!(
            classify(&json!({"id": "x", "method": "fs/read_text_file", "params": {}})),
            Incoming::Request { id: json!("x"), method: "fs/read_text_file".into(), params: json!({}) }
        );
        assert_eq!(
            classify(&json!({"method": "session/update", "params": {"sessionId": "s", "update": {"a": 1}}})),
            Incoming::Update { session: Some("s".into()), update: json!({"a": 1}) }
        );
    }

    #[test]
    fn updates_become_events() {
        let mut tools = HashMap::new();
        let chunk = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hej"}});
        assert!(matches!(update_event(&chunk, &mut tools), Some(Event::Text(t)) if t == "Hej"));
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "systemd: unit status"});
        assert!(matches!(update_event(&call, &mut tools), Some(Event::ToolCall { id, .. }) if id == "t1"));
        assert_eq!(tools["t1"], "systemd: unit status");
        let failed = json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed"});
        assert!(matches!(update_event(&failed, &mut tools), Some(Event::ToolFailed { id }) if id == "t1"));
        let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"});
        assert!(update_event(&done, &mut tools).is_none());
    }

    #[test]
    fn an_answer_without_an_end_is_cut() {
        let mut c = Conn { session: Some("s".into()), prompting: true, ..Default::default() };
        let (told, mut send) = (std::cell::Cell::new(0), Vec::new());
        let out = |e| if matches!(e, Event::TooLong) { told.set(told.get() + 1) };
        assert!(c.room(MAX_ANSWER, &mut send, out));
        assert!(send.is_empty());
        for _ in 0..3 {
            assert!(!c.room(1, &mut send, out));
        }
        // Said once, and goose is asked to stop.
        assert_eq!((told.get(), send.len()), (1, 1));
        assert_eq!(send[0]["method"], "session/cancel");
    }

    #[test]
    fn permission_request() {
        let tools = HashMap::from([("t9".to_string(), "actions: restart service".to_string())]);
        let params = json!({
            "sessionId": "s",
            "toolCall": {"toolCallId": "t9", "rawInput": {"unit": "cups.service", "reason": "stuck"}},
            "options": [
                {"optionId": "a1", "kind": "allow_once", "name": "Allow"},
                {"optionId": "a2", "kind": "allow_always", "name": "Always"},
                {"optionId": "r1", "kind": "reject_once", "name": "Deny"},
            ]
        });
        let p = permission(json!(7), &params, &tools);
        assert_eq!(p.title, "actions: restart service");
        assert!(p.arguments.contains("cups.service"));
        assert_eq!(
            (p.allow_once.as_deref(), p.allow_always.as_deref(), p.reject_once.as_deref()),
            (Some("a1"), Some("a2"), Some("r1"))
        );
        assert_eq!(
            answer(json!(7), Some("a2".to_string())),
            json!({"jsonrpc": "2.0", "id": 7, "result": {"outcome": {"outcome": "selected", "optionId": "a2"}}})
        );
        assert_eq!(answer(json!(7), None)["result"]["outcome"], json!({"outcome": "cancelled"}));
    }

    #[test]
    fn long_arguments_are_cut() {
        let long = format!("ls {}; rm -rf ~", "å".repeat(MAX_ARGS_SHOWN));
        let cut = short(&long);
        assert!(cut.starts_with("ls å") && cut.contains("å; rm -rf ~") && cut.contains(" 13 "), "{}", &cut[cut.len() - 40..]);
        assert_eq!(short("a\tb\nc"), "a\tb\nc");
    }

    #[test]
    fn nothing_hides_in_what_is_asked() {
        assert_eq!(short("ls \u{202e}txt.exe\u{200b}\x1b[8m"), "ls <U+202E>txt.exe<U+200B><U+001B>[8m");
        let p = permission(json!(1), &json!({"toolCall": {"title": "read\u{202e}daer"}}), &HashMap::new());
        assert_eq!(p.title, "read<U+202E>daer");
    }

    #[test]
    fn tool_names() {
        assert_eq!(tool_name("actions: restart service"), "actions__restart_service");
        assert_eq!(tool_name("shell"), "shell");
        assert_eq!(tool_name("changes: edit config · /etc/locale.conf"), "changes__edit_config");
    }
}
