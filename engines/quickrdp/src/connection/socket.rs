//! Windows 会话只在 TCP 需要新数据时等待，已缓存的 TLS 明文和 RDP 帧直接消费。
//! SO_RCVTIMEO 用于超时即放弃连接的登录阶段。不能把超时后的阻塞 recv 当成轮询。

use std::cell::Cell;
use std::io::{self, IoSlice, Read, Write};
use std::net::TcpStream;
use std::os::windows::io::AsRawSocket;
use std::time::Duration;
use windows::Win32::Networking::WinSock::{
    POLLRDNORM, SOCKET, WSAGetLastError, WSAPOLLFD, WSAPoll,
};

pub struct SessionSocket {
    tcp: TcpStream,
    wait_ms: Cell<Option<i32>>,
}

impl From<TcpStream> for SessionSocket {
    fn from(tcp: TcpStream) -> Self {
        Self {
            tcp,
            wait_ms: Cell::new(None),
        }
    }
}

impl SessionSocket {
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout == Some(Duration::ZERO) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // 切换到会话阶段时清除握手的 15 秒接收超时。截图模式会反复更新等待时间。
        if self.wait_ms.get().is_none() {
            self.tcp.set_read_timeout(None)?;
        }
        self.wait_ms
            .set(timeout.map(|d| d.as_millis().clamp(1, i32::MAX as u128) as i32));
        Ok(())
    }

    fn wait_for_read(&self, ms: i32) -> io::Result<()> {
        let mut fd = WSAPOLLFD {
            fd: SOCKET(self.tcp.as_raw_socket() as usize),
            events: POLLRDNORM,
            ..Default::default()
        };
        // SAFETY: fd 在同步调用中有效，TcpStream 由本对象持有，只有会话线程读取它。
        match unsafe { WSAPoll(&mut fd, 1, ms) } {
            0 => Err(io::ErrorKind::WouldBlock.into()),
            // SAFETY: 同一线程立即读取刚失败的 Winsock 调用的错误码。
            -1 => Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }.0)),
            // 断开和错误也会唤醒 WSAPoll。由 recv 返回残留数据、EOF 或真实错误。
            _ => Ok(()),
        }
    }
}

impl Read for SessionSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(ms) = self.wait_ms.get() {
            self.wait_for_read(ms)?;
        }
        self.tcp.read(buf)
    }
}

impl Write for SessionSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.write(buf)
    }

    fn write_vectored(&mut self, bufs: &[IoSlice<'_>]) -> io::Result<usize> {
        self.tcp.write_vectored(bufs)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

#[cfg(test)]
mod tests;
