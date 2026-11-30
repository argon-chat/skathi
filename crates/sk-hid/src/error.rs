use std::fmt;
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// No rule allows the device or the report, the collection is one the module never opens, or
    /// what opened is not what was checked.
    Forbidden,
    NotFound,
    /// This app holds the device already.
    Busy,
    /// The system does not let this user open the device.
    Denied,
    /// A report the device does not have, or data longer than the report.
    Invalid,
    NotSupported,
    /// The device was unplugged.
    Gone,
    TimedOut,
    /// A call on a device that was closed.
    Closed,
    /// The system's own error, in [`Error::os`].
    System,
}

impl Code {
    /// Node's name for it; [`Code::System`] is named by the caller from [`Error::os`].
    pub fn name(self) -> &'static str {
        match self {
            Code::Forbidden => "EFORBIDDEN",
            Code::NotFound => "ENOENT",
            Code::Busy => "EBUSY",
            Code::Denied => "EACCES",
            Code::Invalid => "EINVAL",
            Code::NotSupported => "ENOTSUP",
            Code::Gone => "ENODEV",
            Code::TimedOut => "ETIMEDOUT",
            Code::Closed | Code::System => "EIO",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: Code,
    pub os: Option<i32>,
    pub detail: String,
}

impl Error {
    pub fn new(code: Code, detail: impl Into<String>) -> Error {
        Error {
            code,
            os: None,
            detail: detail.into(),
        }
    }

    pub fn system(e: &io::Error, doing: &str) -> Error {
        Error {
            code: Code::System,
            os: e.raw_os_error(),
            detail: format!("{doing}: {e}"),
        }
    }

    pub fn with_os(mut self, e: &io::Error) -> Error {
        self.os = e.raw_os_error();
        self
    }

    pub(crate) fn gone() -> Error {
        Error::new(
            Code::Gone,
            "the device was disconnected; open it again once it is back",
        )
    }

    pub(crate) fn closed() -> Error {
        Error::new(Code::Closed, "the device is closed; open it again")
    }

    pub(crate) fn failed() -> Error {
        Error::new(
            Code::System,
            "the device's thread failed and the device is closed; open it again",
        )
    }

    pub(crate) fn timed_out() -> Error {
        Error::new(
            Code::TimedOut,
            "the device did not answer in time; the report may or may not have gone",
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
