use std::fmt;
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Forbidden,
    NotFound,
    /// The resolver could not answer now.
    TryAgain,
    Refused,
    /// The peer reset or aborted the connection.
    Reset,
    Pipe,
    HostUnreachable,
    NetUnreachable,
    AddrNotAvailable,
    TimedOut,
    Access,
    TooMany,
    Canceled,
    NotSupported,
    /// A host, port or address that cannot be one.
    Invalid,
    /// Any other system error, in [`Error::os`].
    Other,
}

impl Code {
    /// Node's name for it.
    pub fn name(self) -> &'static str {
        match self {
            Code::Forbidden => "EFORBIDDEN",
            Code::NotFound => "ENOTFOUND",
            Code::TryAgain => "EAI_AGAIN",
            Code::Refused => "ECONNREFUSED",
            Code::Reset => "ECONNRESET",
            Code::Pipe => "EPIPE",
            Code::HostUnreachable => "EHOSTUNREACH",
            Code::NetUnreachable => "ENETUNREACH",
            Code::AddrNotAvailable => "EADDRNOTAVAIL",
            Code::TimedOut => "ETIMEDOUT",
            Code::Access => "EACCES",
            Code::TooMany => "EMFILE",
            Code::Canceled => "ECANCELED",
            Code::NotSupported => "ENOTSUP",
            Code::Invalid => "EINVAL",
            Code::Other => "EIO",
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

    pub fn io(e: &io::Error, doing: &str) -> Error {
        let code = e.raw_os_error().map_or_else(|| of_kind(e.kind()), of_os);
        Error {
            code,
            os: e.raw_os_error(),
            detail: format!("{doing}: {e}"),
        }
    }

    pub(crate) fn canceled() -> Error {
        Error::new(Code::Canceled, "the socket was closed")
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.detail, self.code.name())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn of_kind(kind: io::ErrorKind) -> Code {
    use io::ErrorKind as K;
    match kind {
        K::ConnectionRefused => Code::Refused,
        K::ConnectionReset | K::ConnectionAborted | K::UnexpectedEof => Code::Reset,
        K::BrokenPipe | K::NotConnected | K::WriteZero => Code::Pipe,
        K::TimedOut => Code::TimedOut,
        K::AddrNotAvailable => Code::AddrNotAvailable,
        K::PermissionDenied => Code::Access,
        K::HostUnreachable => Code::HostUnreachable,
        K::NetworkUnreachable | K::NetworkDown => Code::NetUnreachable,
        K::Unsupported => Code::NotSupported,
        _ => Code::Other,
    }
}

#[cfg(unix)]
pub(crate) fn of_os(n: i32) -> Code {
    match n {
        libc::ECONNREFUSED => Code::Refused,
        libc::ECONNRESET | libc::ECONNABORTED => Code::Reset,
        libc::EPIPE | libc::ENOTCONN | libc::ESHUTDOWN => Code::Pipe,
        libc::EHOSTUNREACH | libc::EHOSTDOWN => Code::HostUnreachable,
        libc::ENETUNREACH | libc::ENETDOWN | libc::EAFNOSUPPORT => Code::NetUnreachable,
        libc::EADDRNOTAVAIL => Code::AddrNotAvailable,
        libc::ETIMEDOUT => Code::TimedOut,
        libc::EACCES | libc::EPERM => Code::Access,
        libc::EMFILE | libc::ENFILE => Code::TooMany,
        _ => Code::Other,
    }
}

#[cfg(windows)]
pub(crate) fn of_os(n: i32) -> Code {
    match n {
        10061 | 1225 => Code::Refused,
        10054 | 10053 | 1236 => Code::Reset,
        10058 | 10057 => Code::Pipe,
        10065 | 10064 | 1232 => Code::HostUnreachable,
        10051 | 10050 | 10047 | 1231 => Code::NetUnreachable,
        10049 => Code::AddrNotAvailable,
        10060 | 1460 => Code::TimedOut,
        10013 | 5 => Code::Access,
        10024 | 10055 => Code::TooMany,
        11001 | 11003 | 11004 => Code::NotFound,
        11002 => Code::TryAgain,
        _ => Code::Other,
    }
}
