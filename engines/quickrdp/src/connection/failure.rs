//! 只在传输边界加类型标记。证书文件、登录管道和解码器也可能报同样的 io::Error。
use std::{fmt, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkFailure {
    Dial,
    Session,
}

impl fmt::Display for NetworkFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RDP 传输中断")
    }
}

impl NetworkFailure {
    fn tag(self, error: anyhow::Error) -> anyhow::Error {
        use io::ErrorKind::*;
        // X.224 协商时底层 TCP 错误由 IronRDP 包装。只检查最内层实际 I/O 错误。
        let Some(io) = error.root_cause().downcast_ref::<io::Error>() else {
            return error;
        };
        // 部分 Windows 断流错误在标准库中没有对应的 ErrorKind。
        #[cfg(windows)]
        {
            use windows::Win32::{
                Foundation::{ERROR_IO_PENDING, ERROR_NETNAME_DELETED, ERROR_OPERATION_ABORTED},
                Networking::WinSock::WSAENETRESET,
            };
            // Rust 可能把 Windows 取消 I/O 映射为 ConnectionAborted。先排除取消和挂起。
            if matches!(io.raw_os_error(), Some(code) if code == ERROR_OPERATION_ABORTED.0 as i32 || code == ERROR_IO_PENDING.0 as i32)
            {
                return error;
            }
            if matches!(io.raw_os_error(), Some(code) if code == ERROR_NETNAME_DELETED.0 as i32 || code == WSAENETRESET.0)
            {
                return error.context(self);
            }
        }
        if matches!(
            io.kind(),
            ConnectionAborted
                | ConnectionRefused
                | ConnectionReset
                | BrokenPipe
                | UnexpectedEof
                | TimedOut
                | NotConnected
                | NetworkDown
                | NetworkUnreachable
                | HostUnreachable
        ) {
            error.context(self)
        } else {
            error
        }
    }

    pub(crate) fn dial(error: impl Into<anyhow::Error>) -> anyhow::Error {
        if crate::sidecar::enabled() {
            Self::Dial.tag(error.into())
        } else {
            error.into()
        }
    }

    pub(crate) fn session(error: io::Error) -> anyhow::Error {
        if crate::sidecar::enabled() {
            Self::Session.tag(error.into())
        } else {
            error.into()
        }
    }

    pub(crate) fn from_error(error: &anyhow::Error) -> Option<Self> {
        error.downcast_ref::<Self>().copied()
    }

    pub(crate) fn report(self, announced: bool, closed: bool) -> bool {
        !closed && (self == Self::Dial || announced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind::*;

    #[test]
    fn session_io_only_after_ready() {
        for kind in [UnexpectedEof, ConnectionReset, BrokenPipe, NetworkDown] {
            let error = NetworkFailure::Session
                .tag(io::Error::from(kind).into())
                .context("读取服务端数据失败");
            let failure = NetworkFailure::from_error(&error).unwrap();
            assert!(failure.report(true, false));
            assert!(!failure.report(false, false));
            assert!(!failure.report(true, true));
        }
    }

    #[test]
    fn dial_failure_can_precede_ready() {
        for kind in [ConnectionRefused, TimedOut, HostUnreachable] {
            let error = NetworkFailure::Dial.tag(io::Error::from(kind).into());
            let failure = NetworkFailure::from_error(&error).unwrap();
            assert!(failure.report(false, false));
            assert!(!failure.report(false, true));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_network_errors_are_distinct_from_cancelled_io() {
        for code in [64, 10052, 10054, 995, 997] {
            let error = NetworkFailure::Session.tag(io::Error::from_raw_os_error(code).into());
            assert_eq!(
                NetworkFailure::from_error(&error).is_some(),
                matches!(code, 64 | 10052 | 10054)
            );
        }
    }

    #[test]
    fn no_retry_for_protocol_or_unmarked_errors() {
        for kind in [WouldBlock, InvalidData, PermissionDenied, Other] {
            let e = NetworkFailure::Session.tag(io::Error::from(kind).into());
            assert_eq!(NetworkFailure::from_error(&e), None);
        }
        for e in [
            anyhow::anyhow!("会话被服务端终止"),
            anyhow::Error::new(io::Error::from(UnexpectedEof)).context("登录失败"),
            anyhow::Error::new(io::Error::from(BrokenPipe)).context("布局管道已关闭"),
        ] {
            assert_eq!(NetworkFailure::from_error(&e), None);
        }
    }
}
