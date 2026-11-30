use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// No rule allows it, the module never opens it, or what opened is not what was checked.
    Forbidden,
    NotFound,
    /// This app or the system's driver holds it already.
    Busy,
    /// The system does not let this user open the device.
    Denied,
    Invalid,
    NotSupported,
    /// The device was unplugged or reset.
    Gone,
    TimedOut,
    /// The call's signal aborted it.
    Cancelled,
    /// The endpoint stalled: clear it with `clear_halt`.
    Stalled,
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
            Code::Cancelled => "ECANCELED",
            Code::Stalled => "EPIPE",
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

    pub(crate) fn usb(e: &nusb::Error, doing: &str) -> Error {
        let code = match e.kind() {
            nusb::ErrorKind::Disconnected => Code::Gone,
            nusb::ErrorKind::Busy => Code::Busy,
            nusb::ErrorKind::PermissionDenied => Code::Denied,
            nusb::ErrorKind::NotFound => Code::NotFound,
            nusb::ErrorKind::Unsupported => Code::NotSupported,
            _ => Code::System,
        };
        Error {
            code,
            os: e.os_error().and_then(|n| i32::try_from(n).ok()),
            detail: format!("{doing}: {e}"),
        }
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

    pub(crate) fn timed_out(out: bool) -> Error {
        Error::new(
            Code::TimedOut,
            if out {
                "the device did not take the data in time; some of it may have gone"
            } else {
                "no data came in time"
            },
        )
    }

    pub(crate) fn cancelled() -> Error {
        Error::new(Code::Cancelled, "the signal aborted the transfer")
    }

    pub(crate) fn stalled() -> Error {
        Error::new(
            Code::Stalled,
            "the device stalled the endpoint; clear it with clearHalt() before the next transfer",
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
