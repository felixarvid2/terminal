//! What the processes say to each other, over a socket that only the user can
//! reach. One packet is one message, as JSON, with open files along with it.
//!
//! The process at the other end may be of another version: new fields need a
//! default, and messages that nobody knows are left out.

use std::{
    fs::{self, DirBuilder},
    io::{self, IoSlice, IoSliceMut},
    mem::MaybeUninit,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketAddrUnix,
    SocketFlags, SocketType, connect, recvmsg, sendmsg, socket_with,
    sockopt::{Timeout, set_socket_send_buffer_size, set_socket_timeout, socket_peercred},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::saved::Window;

/// The largest message.
const MOST: usize = 256 << 10;
/// A terminal's open files: the PTY, the program and the log's two.
pub const FILES: usize = 4;
/// Whoever does not listen for so long has got stuck.
const PATIENCE: Duration = Duration::from_secs(2);

/// A terminal that the keeper knows of.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    pub key: u64,
    pub pid: i32,
    /// How it was started: a `Launch`. The keeper does not look at it.
    pub launch: serde_json::Value,
    /// What is in the log has made a process fall over: leave it.
    #[serde(default)]
    pub fresh: bool,
}

/// From a window, or another process that wants something.
#[derive(Debug, Serialize, Deserialize)]
pub enum Ask {
    /// This process looks after the terminals that have been left there.
    Watch(u64),
    /// Hold on to this terminal, too. With its files.
    Keep(Kept),
    /// Where the terminals are in the window, and what it is called.
    Layout(Window, String),
    /// They have been closed.
    End(Vec<u64>),
    /// Others may have these, in a window like this one. The answer: Given.
    Give(Vec<u64>, Window, String),
    /// All that is left, or only some. None: what was left last. The answer:
    /// a Session for each of them, and Taken. Or Nothing.
    Take(Option<u64>),
    /// Another window takes them.
    Pass { left: u64, to: u64 },
    /// The answer: Groups.
    List,
    /// Ends the programs in what is left there. The answer: Stopped, or Nothing.
    Stop(u64),
    /// From the one that watches: it has let go of them.
    Released,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Tell {
    /// With its files.
    Session(Kept),
    /// Those were all of them.
    Taken(Window),
    Nothing,
    Stopped,
    Given(u64),
    Groups { left: Vec<Left>, windows: Vec<(u64, String)> },
    /// Somebody else wants them.
    Release,
}

/// Terminals that go on without a window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Left {
    pub id: u64,
    pub title: String,
    /// Since when, in seconds since 1970.
    pub since: u64,
    pub terminals: usize,
    /// What is running in them, besides shells that wait.
    pub programs: Vec<String>,
}

/// A connection.
pub struct Wire(OwnedFd);

impl AsFd for Wire {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Wire {
    pub fn new(socket: OwnedFd) -> io::Result<Self> {
        set_socket_timeout(&socket, Timeout::Send, Some(PATIENCE))?;
        // What the system allows is enough for most.
        let _ = set_socket_send_buffer_size(&socket, 2 * MOST);
        // Nobody else gets as far as the socket, but this is worth to know.
        if socket_peercred(&socket)?.uid != rustix::process::geteuid() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self(socket))
    }

    pub fn connect(dir: &Path) -> io::Result<Self> {
        let socket = socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None)?;
        connect(&socket, &SocketAddrUnix::new(dir.join(SOCKET))?)?;
        Self::new(socket)
    }

    /// None: for ever.
    pub fn wait_for(&self, timeout: Option<Duration>) {
        // Then it waits for longer.
        let _ = set_socket_timeout(&self.0, Timeout::Recv, timeout);
    }

    pub fn pid(&self) -> Option<rustix::process::Pid> {
        socket_peercred(&self.0).ok().map(|c| c.pid)
    }

    pub fn send(&self, message: &impl Serialize, files: &[BorrowedFd]) -> io::Result<()> {
        let bytes = serde_json::to_vec(message)?;
        if bytes.len() > MOST {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(FILES))];
        let mut along = SendAncillaryBuffer::new(&mut space);
        if !files.is_empty() && !along.push(SendAncillaryMessage::ScmRights(files)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        rustix::io::retry_on_intr(|| sendmsg(&self.0, &[IoSlice::new(&bytes)], &mut along, SendFlags::NOSIGNAL))?;
        Ok(())
    }

    /// Err: nobody is there any more, or it takes too long. None: a message
    /// that makes no sense here.
    pub fn receive<T: DeserializeOwned>(&self) -> io::Result<Option<(T, Vec<OwnedFd>)>> {
        let mut bytes = vec![0; MOST];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(FILES))];
        let mut along = RecvAncillaryBuffer::new(&mut space);
        let n = rustix::io::retry_on_intr(|| recvmsg(&self.0, &mut [IoSliceMut::new(&mut bytes)], &mut along, RecvFlags::CMSG_CLOEXEC))?.bytes;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let files = along.drain().filter_map(|m| if let RecvAncillaryMessage::ScmRights(f) = m { Some(f) } else { None }).flatten().collect();
        Ok(serde_json::from_slice(&bytes[..n]).ok().map(|m| (m, files)))
    }
}

pub const SOCKET: &str = "keeper";

/// The socket's directory, which goes away when the user logs out. None:
/// there is no such place that only the user can get to.
pub fn dir() -> Option<PathBuf> {
    let uid = rustix::process::geteuid().as_raw();
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute());
    let dir = run.unwrap_or_else(|| format!("/run/user/{uid}").into()).join("ai-terminal");
    let _ = DirBuilder::new().mode(0o700).create(&dir);
    let is = fs::symlink_metadata(&dir).ok()?;
    (is.is_dir() && is.uid() == uid && is.mode() & 0o077 == 0).then_some(dir)
}
