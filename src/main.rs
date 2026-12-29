//! ai-terminal: a terminal drawn by the GPU, where the system's AI agent
//! explains errors and suggests commands. README.md tells the rest.

mod access;
mod agent;
mod app;
#[cfg(test)]
mod bench;
mod blocks;
#[cfg(test)]
mod chance;
mod clipboard;
mod commands;
mod config;
mod copy_mode;
mod crash;
mod custom_glyphs;
mod desktop;
mod drops;
mod field;
mod fonts;
mod frame;
mod gfx;
mod hints;
mod hint;
mod icons;
mod input;
mod keeper;
mod keys;
mod layout;
mod left;
mod log;
mod marks;
mod pack;
mod palette;
mod panel;
mod pastes;
mod pictures;
mod pty;
mod reach;
mod saved;
mod search;
mod session;
mod sets;
mod settings;
mod shell;
mod ssh;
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
use words::tr;

const HELP: &str = "ai-terminal [--working-directory DIR | --set NAME | --resume NUMBER] [-e COMMAND [ARGUMENTS...]]

  -e, --                   run a command instead of the shell; the rest is its own
  --working-directory DIR  start there
  --set NAME               open the tabs that have been saved under this name
  --list                   what goes on in the background, without a window
  --resume NUMBER          show it in a window again
  --end NUMBER             end the programs in it
  --check [QUESTION]       try the connection to the AI agent, and ask it something
  --keys                   every command and its keys, for [keys] in the settings
  --version
  --help

Settings: ~/.config/ai-terminal/config.toml";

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
            "--set" => match args.next() {
                Some(name) => out.set = Some(name),
                None => wrong(&arg),
            },
            "--resume" => match args.next().map(|n| n.parse()) {
                Some(Ok(n)) => out.resume = Some(n),
                _ => wrong(&arg),
            },
            "--list" => exit(keeper::list()),
            "--end" => match args.next().map(|n| n.parse()) {
                Some(Ok(n)) => exit(keeper::end(n)),
                _ => wrong(&arg),
            },
            // The processes in the background: see keeper.rs.
            "--keeper" => {
                crash::install();
                exit(keeper::run().is_err().into());
            }
            "--watch" => {
                crash::install();
                if let (Some(dir), Some(Ok(group))) = (keeper::dir(), args.next().map(|n| n.parse())) {
                    keeper::watch::run(&dir, group, &config::load().0);
                }
                exit(0);
            }
            // For the shells' own `ssh`: see ssh.rs.
            "--ssh" => ssh::run(&args.collect::<Vec<_>>()),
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
                println!("{}", tr(HELP));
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
    eprintln!("ai-terminal: {arg}?\n\n{}", tr(HELP));
    exit(2);
}

fn main() {
    let options = options();
    crash::install();
    // Large buffers go back to the system as soon as they are not used. Without
    // this the limit rises with what has been used once.
    // SAFETY: there is only one thread yet, and nothing special is asked for.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 << 10);
    }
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
