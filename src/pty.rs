//! The terminal's end of a PTY, and the program at the other end. The program
//! may have been started by another process (keeper.rs).

use std::{
    env,
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt, process::CommandExt},
    },
    path::PathBuf,
    process::{Child, Command, ExitStatus},
};

use alacritty_terminal::event::WindowSize;
use rustix::{
    process::{Pid, PidfdFlags, Signal, ioctl_tiocsctty, pidfd_open, pidfd_send_signal, setsid},
    pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
    termios::{InputModes, OptionalActions, Winsize, tcgetattr, tcsetattr, tcsetwinsize},
};

use crate::shell::Launch;

pub struct Pty {
    pub file: File,
    /// The program, as something that can be waited for.
    pub program: OwnedFd,
    pub pid: i32,
    /// None: another process has started it.
    child: Option<Child>,
}

fn winsize(size: WindowSize) -> Winsize {
    Winsize {
        ws_row: size.num_lines,
        ws_col: size.num_cols,
        ws_xpixel: size.num_cols.saturating_mul(size.cell_width),
        ws_ypixel: size.num_lines.saturating_mul(size.cell_height),
    }
}

impl Pty {
    /// Starts the program, with a PTY of its own.
    pub fn start(launch: &Launch, more: &[(&str, &str)], cwd: Option<PathBuf>, size: WindowSize) -> io::Result<Self> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let name = ptsname(&master, Vec::new())?;
        let slave = OpenOptions::new().read(true).write(true).custom_flags(rustix::fs::OFlags::NOCTTY.bits() as i32).open(name.to_str().map_err(io::Error::other)?)?;
        if let Ok(mut modes) = tcgetattr(&slave) {
            // Backspace takes whole characters away.
            modes.input_modes |= InputModes::IUTF8;
            let _ = tcsetattr(&slave, OptionalActions::Now, &modes);
        }
        tcsetwinsize(&slave, winsize(size))?;
        let mut command = Command::new(&launch.program);
        command.args(&launch.args).stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave);
        // Those are about the window that this program was started from.
        for name in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID", "WINDOWID", "ALACRITTY_WINDOW_ID"] {
            command.env_remove(name);
        }
        command.envs(more.iter().copied()).envs(launch.env.iter().map(|(k, v)| (k, v)));
        let cwd = cwd.filter(|d| d.is_dir()).or_else(|| env::var_os("HOME").map(PathBuf::from));
        let cwd = cwd.and_then(|d| CString::new(d.as_os_str().as_bytes()).ok());
        // SAFETY: only system calls, on what has been made ready above.
        unsafe {
            command.pre_exec(move || {
                setsid()?;
                ioctl_tiocsctty(std::io::stdin())?;
                if let Some(d) = &cwd {
                    // It starts all the same, where this program is.
                    let _ = rustix::process::chdir(d);
                }
                // Whoever started this program may not have wanted them.
                for signal in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let child = command.spawn().map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", launch.program)))?;
        let pid = child.id() as i32;
        let program = pidfd_open(Pid::from_child(&child), PidfdFlags::empty())?;
        Self::new(master.into(), program, pid, Some(child))
    }

    /// One that has been started by another process, which has let go of it.
    pub fn adopt(file: File, program: OwnedFd, pid: i32) -> io::Result<Self> {
        Self::new(file, program, pid, None)
    }

    fn new(file: File, program: OwnedFd, pid: i32, child: Option<Child>) -> io::Result<Self> {
        rustix::io::ioctl_fionbio(&file, true)?;
        Ok(Self { file, program, pid, child })
    }

    pub fn resize(&self, size: WindowSize) {
        // The program does without.
        let _ = tcsetwinsize(&self.file, winsize(size));
    }

    /// Whether the program has ended, and how if this process may know.
    pub fn ended(&mut self) -> Option<Option<ExitStatus>> {
        match &mut self.child {
            Some(c) => match c.try_wait() {
                Ok(None) => None,
                Ok(status) => Some(status),
                Err(_) => Some(None),
            },
            None => ended(&self.program).then_some(None),
        }
    }

    pub fn adopted(&self) -> bool {
        self.child.is_none()
    }

    /// The window is gone, for the program too.
    pub fn end(self) {
        let Self { file, program, child, .. } = self;
        let _ = pidfd_send_signal(&program, Signal::HUP);
        drop(file);
        child.into_iter().for_each(|mut c| drop(c.wait()));
    }

    /// Another process goes on with it.
    pub fn release(self) {
        if let Some(mut c) = self.child {
            // Its end is still told to this one.
            let _ = std::thread::Builder::new().name("wait".into()).spawn(move || c.wait());
        }
    }
}

/// Whether the program has ended.
pub fn ended(program: impl AsFd) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(&program, PollFlags::IN)];
    poll(&mut fds, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).is_ok_and(|n| n > 0)
}
