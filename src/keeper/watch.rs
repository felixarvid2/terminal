//! Looks after terminals that have no window: reads what the programs write,
//! answers their questions, and lets go when there is a window again.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, mpsc::{Receiver, Sender, channel}},
};

use alacritty_terminal::vte::ansi::Rgb;

use super::{Arrived, Client, Event};
use crate::{
    config::Config,
    session::{Session, SessionEvent},
    theme::Theme,
};

enum What {
    Terminal(u64, SessionEvent),
    Keeper(Event),
}

/// `ai-terminal --watch GROUP`
pub fn run(dir: &Path, group: u64, config: &Config) {
    let Ok(client) = Client::open(dir) else { return };
    client.watch(group);
    // Nothing: there are windows that were quicker.
    let Event::Arrived(arrived) = client.answer() else { return };
    let client = Arc::new(client);
    let (tell, told) = channel();
    let (listener, to) = (client.clone(), tell.clone());
    let listening = std::thread::Builder::new().name("keeper".into()).spawn(move || listener.listen(|e| to.send(What::Keeper(e)).is_ok()));
    if listening.is_ok() {
        watch(dir, &client, arrived, config, &tell, &told);
        client.close();
    }
}

fn watch(dir: &Path, client: &Arc<Client>, arrived: Arrived, config: &Config, tell: &Sender<What>, told: &Receiver<What>) {
    let Arrived { window, terminals } = arrived;
    let theme = Theme::choose(&config.colors, false).0;
    let mut sessions = HashMap::new();
    let mut holds = HashMap::new();
    for (key, (kept, handles)) in terminals {
        // One that does not work is ended.
        let hold = client.hold(key);
        let tell = tell.clone();
        let notify = move |e| drop(tell.send(What::Terminal(key, e)));
        if let Ok((session, _)) = Session::adopt(&config.terminal, kept, handles, None, notify) {
            sessions.insert(key, session);
            holds.insert(key, hold);
        }
    }
    while !sessions.is_empty() {
        match told.recv() {
            Ok(What::Terminal(key, SessionEvent::ColorRequest(n, format))) => {
                if let Some(s) = sessions.get(&key) {
                    let [r, g, b, _] = theme.index(n, s.term.lock().colors()).0;
                    s.write(format(Rgb { r, g, b }).into_bytes());
                }
            }
            Ok(What::Terminal(key, SessionEvent::Exited { .. })) => {
                sessions.remove(&key);
                holds.remove(&key);
            }
            Ok(What::Terminal(..)) => {}
            Ok(What::Keeper(Event::Release)) => {
                holds.into_values().for_each(super::Hold::let_go);
                sessions.into_values().for_each(Session::release);
                return client.released();
            }
            Ok(What::Keeper(Event::Gone)) | Err(_) => {
                holds.into_values().for_each(super::Hold::let_go);
                // Another keeper, which sets somebody else to watch them when
                // this process has ended.
                let Ok(next) = Client::start(dir).map(Arc::new) else { return };
                next.layout(window, String::new());
                let kept: Vec<_> = sessions.iter().filter_map(|(key, s)| next.keep(*key, s).ok()).collect();
                kept.into_iter().for_each(super::Hold::let_go);
                return sessions.into_values().for_each(Session::release);
            }
            Ok(What::Keeper(_)) => {}
        }
    }
}
