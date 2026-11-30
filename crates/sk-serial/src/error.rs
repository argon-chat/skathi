use std::fmt;
use std::io;

use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// No rule allows the port, it is not a serial port, or what opened is not what was checked.
    Forbidden,
    NotFound,
    /// This app or another process holds the port.
    Busy,
    /// A setting no port has.
    Invalid,
    /// A setting or call the driver or the platform refuses.
    NotSupported,
    /// The device was unplugged.
    Gone,
    /// A write did not finish in time.
    TimedOut,
    /// A call on a port that was closed.
    Closed,
    /// A write ended by [`crate::Port::abort_write`].
    Aborted,
    /// The system's own error, in [`Error::os`].
    System,
    /// A line the port's mode drives, as RTS under RS-485.
    Locked,
}

impl Code {
    /// Node's name for it; [`Code::System`] is named by the caller from [`Error::os`].
    pub fn name(self) -> &'static str {
        match self {
            Code::Forbidden => "EFORBIDDEN",
            Code::NotFound => "ENOENT",
            Code::Busy => "EBUSY",
            Code::Invalid => "EINVAL",
            Code::NotSupported => "ENOTSUP",
            Code::Gone => "ENODEV",
            Code::TimedOut => "ETIMEDOUT",
            Code::Aborted => "ECANCELED",
            Code::Locked => "ELOCKED",
            Code::Closed | Code::System => "EIO",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: Code,
    pub os: Option<i32>,
    pub detail: String,
    /// A failed `configure`: the settings the port has after it, when they could be read.
    pub settings: Option<Settings>,
}

impl Error {
    pub fn new(code: Code, detail: impl Into<String>) -> Error {
        Error {
            code,
            os: None,
            detail: detail.into(),
            settings: None,
        }
    }

    pub fn system(e: &io::Error, doing: &str) -> Error {
        Error {
            code: Code::System,
            os: e.raw_os_error(),
            detail: format!("{doing}: {e}"),
            settings: None,
        }
    }

    pub(crate) fn with_settings(mut self, settings: Option<Settings>) -> Error {
        self.settings = settings;
        self
    }

    pub fn with_os(mut self, e: &io::Error) -> Error {
        self.os = e.raw_os_error();
        self
    }

    pub(crate) fn gone() -> Error {
        Error::new(
            Code::Gone,
            "the device was disconnected; open the port again once it is back",
        )
    }

    pub(crate) fn closed() -> Error {
        Error::new(Code::Closed, "the port is closed; open it again")
    }

    pub(crate) fn aborted() -> Error {
        Error::new(
            Code::Aborted,
            "the write was aborted; what was not sent is discarded",
        )
    }

    pub(crate) fn failed() -> Error {
        Error::new(
            Code::System,
            "the port's thread failed and the port is closed; open it again",
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.detail, self.code.name())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
