//! ai-terminal: a terminal drawn by the GPU, where the system's AI agent
//! explains errors and suggests commands. README.md tells the rest.

mod agent;
mod app;
#[cfg(test)]
mod bench;
mod blocks;
mod clipboard;
mod commands;
mod config;
mod copy_mode;
mod crash;
mod custom_glyphs;
mod desktop;
mod field;
mod frame;
mod gfx;
mod hints;
mod icons;
mod input;
mod keys;
mod layout;
mod marks;
mod palette;
mod panel;
mod pictures;
mod saved;
mod search;
mod session;
mod shell;
mod stream;
mod tabs;
mod text;
mod theme;
mod ui;
mod view;
mod words;

use std::{path::PathBuf, process::exit};

use winit::event_loop::EventLoop;

use app::{App, Options, UserEvent};
use words::sv;

const HELP: &str = "ai-terminal [--working-directory DIR] [-e COMMAND [ARGUMENTS...]]

  -e, --                   run a command instead of the shell; the rest is its own
  --working-directory DIR  start there
  --check [QUESTION]       try the connection to the AI agent, and ask it something
  --keys                   every command and its keys, for [keys] in the settings
  --version
  --help

Settings: ~/.config/ai-terminal/config.toml";

const HELP_SV: &str = "ai-terminal [--working-directory KATALOG] [-e KOMMANDO [ARGUMENT...]]

  -e, --                       kör ett kommando i stället för skalet; resten är dess eget
  --working-directory KATALOG  börja där
  --check [FRÅGA]              prova förbindelsen med AI-agenten, och fråga den något
  --keys                       alla kommandon och deras tangenter, för [keys] i inställningarna
  --version
  --help

Inställningar: ~/.config/ai-terminal/config.toml";

fn options() -> Options {
    let mut out = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-e" | "--" => {
                out.command = args.collect();
                if out.command.is_empty() {
                    wrong(&arg);
                }
                return out;
            }
            "--working-directory" => match args.next() {
                Some(d) => out.cwd = Some(PathBuf::from(d)),
                None => wrong(&arg),
            },
            "--check" => exit(agent::acp::check(args.next())),
            "--keys" => {
                let (config, problem) = config::load();
                problem.iter().for_each(|p| eprintln!("ai-terminal: {p}"));
                print!("{}", keys::Keys::new(&config.keys).unwrap_or_else(|_| keys::Keys::usual()).list());
                exit(0);
            }
            "--version" | "-V" => {
                println!("ai-terminal {}", env!("CARGO_PKG_VERSION"));
                exit(0);
            }
            "--help" | "-h" => {
                println!("{}", if sv() { HELP_SV } else { HELP });
                exit(0);
            }
            other => match other.strip_prefix("--working-directory=") {
                Some(d) => out.cwd = Some(PathBuf::from(d)),
                None => wrong(other),
            },
        }
    }
    out
}

fn wrong(arg: &str) -> ! {
    eprintln!("ai-terminal: {arg}?\n\n{}", if sv() { HELP_SV } else { HELP });
    exit(2);
}

fn main() {
    let options = options();
    crash::install();
    let early = app::Early::new();
    let result = EventLoop::<UserEvent>::with_user_event().build().map_err(|e| e.to_string()).and_then(|events| {
        let mut app = App::new(events.create_proxy(), options, early);
        events.run_app(&mut app).map_err(|e| e.to_string())?;
        app.error().map_or(Ok(()), |e| {
            // From the desktop nobody sees what is printed.
            crash::report(e);
            Err(e.to_string())
        })
    });
    if let Err(e) = result {
        eprintln!("ai-terminal: {e}");
        exit(1);
    }
}
