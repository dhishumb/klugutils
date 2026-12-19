use std::fmt;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// No process with this pid, or it is not visible to this user.
    NoSuchProcess(u32),
    /// `Session::launch` was given an empty command.
    EmptyCommand,
    /// Starting a program failed.
    Spawn {
        program: String,
        source: std::io::Error,
    },
    /// The operating system refused or the platform is unsupported.
    Platform(String),
    Io(std::io::Error),
    /// Not possible for this session now (the process has exited, or the
    /// session was loaded from an export).
    Unavailable(String),
    /// A file is not a valid earwig export (or is from a newer schema).
    Format(String),
    /// The HTTPS proxy could not start (or this build has none).
    Proxy(String),
    /// A shared proxy (`Session::shared_proxy` (feature `proxy`)) already runs:
    /// only one at a time. Its state, when it has written it yet.
    SharedProxyRunning(Option<Box<crate::proxy::shared::SharedProxyState>>),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoSuchProcess(pid) => write!(f, "no process with pid {pid}"),
            Error::EmptyCommand => write!(f, "no command given"),
            Error::Spawn { program, source } => write!(f, "could not start {program}: {source}"),
            Error::Platform(m) => write!(f, "{m}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Unavailable(m) => write!(f, "{m}"),
            Error::Format(m) => write!(f, "{m}"),
            Error::Proxy(m) => write!(f, "HTTPS proxy: {m}"),
            Error::SharedProxyRunning(Some(s)) => write!(
                f,
                "a shared earwig proxy is already running on {} (pid {}{}); only one runs at a time",
                s.address,
                s.pid,
                if s.owner.is_empty() {
                    String::new()
                } else {
                    format!(", {}", s.owner)
                }
            ),
            Error::SharedProxyRunning(None) => write!(
                f,
                "another earwig process is starting the shared proxy; only one runs at a time"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Spawn { source, .. } => Some(source),
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
