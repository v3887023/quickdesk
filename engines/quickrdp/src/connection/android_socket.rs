//! Android 会话 socket：通过 `poll` 同时监听 TCP 可读与 `eventfd` 唤醒信号，
//! 输入或调整分辨率请求到达时可毫秒级打断等待并立即发出，无需等满读超时。

use std::cell::Cell;
use std::ffi::{c_int, c_short, c_ulong, c_void};
use std::io::{self, IoSlice, Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const POLLIN: c_short = 0x0001;
const EFD_NONBLOCK: c_int = 0o4000;
const EFD_CLOEXEC: c_int = 0o2000000;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

unsafe extern "C" {
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    fn eventfd(initval: u32, flags: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
}

/// 跨线程唤醒会话循环的 `eventfd` RAII 封装。
pub struct WakeFd(c_int);

impl WakeFd {
    pub fn new() -> io::Result<Self> {
        // SAFETY: eventfd 返回新文件描述符或 -1 并设置 errno。
        let fd = unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(fd))
        }
    }

    pub fn raw(&self) -> c_int {
        self.0
    }

    pub fn signal(&self) {
        let val: u64 = 1;
        // SAFETY: val 为有效 8 字节缓冲；EFD_NONBLOCK 下 EAGAIN 表示已有待消费信号，可安全忽略。
        unsafe {
            let _ = write(self.0, (&raw const val).cast(), std::mem::size_of::<u64>());
        }
    }

    pub fn drain(&self) {
        let mut val: u64 = 0;
        // SAFETY: 循环读取直到 EAGAIN 清空计数器。
        unsafe {
            while read(self.0, (&raw mut val).cast(), std::mem::size_of::<u64>()) > 0 {}
        }
    }
}

impl Drop for WakeFd {
    fn drop(&mut self) {
        // SAFETY: self.0 由本对象独占。
        unsafe {
            let _ = close(self.0);
        }
    }
}

pub struct SessionSocket {
    tcp: TcpStream,
    wait_ms: Cell<Option<i32>>,
    wake_fd: Cell<i32>,
    nonblocking: Cell<bool>,
    rx_bytes: AtomicU64,
    tx_bytes: AtomicU64,
}

impl From<TcpStream> for SessionSocket {
    fn from(tcp: TcpStream) -> Self {
        Self {
            tcp,
            wait_ms: Cell::new(None),
            wake_fd: Cell::new(-1),
            nonblocking: Cell::new(false),
            rx_bytes: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
        }
    }
}

impl SessionSocket {
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout == Some(Duration::ZERO) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.wait_ms.get().is_none() {
            self.tcp.set_read_timeout(None)?;
        }
        self.wait_ms
            .set(timeout.map(|d| d.as_millis().clamp(1, i32::MAX as u128) as i32));
        Ok(())
    }

    pub fn set_wake_fd(&self, fd: i32) {
        self.wake_fd.set(fd);
    }

    pub fn set_nonblocking_poll(&self, nonblocking: bool) {
        self.nonblocking.set(nonblocking);
    }

    fn wait_for_read(&self, ms: i32) -> io::Result<()> {
        let wake = self.wake_fd.get();
        let mut fds = [
            PollFd {
                fd: self.tcp.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: wake,
                events: POLLIN,
                revents: 0,
            },
        ];
        let nfds: c_ulong = if wake >= 0 { 2 } else { 1 };
        // SAFETY: fds 在本同步调用期间有效。
        let rc = unsafe { poll(fds.as_mut_ptr(), nfds, ms) };
        if rc == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            return Err(err);
        }
        if wake >= 0 && (fds[1].revents & POLLIN) != 0 {
            let mut val: u64 = 0;
            // SAFETY: 清空 wake_fd 中的待处理计数。
            unsafe {
                while read(wake, (&raw mut val).cast(), std::mem::size_of::<u64>()) > 0 {}
            }
            if fds[0].revents == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        Ok(())
    }

    /// 返回本次底层 TCP 连接累计接收与发送字节数。
    pub fn traffic_bytes(&self) -> (u64, u64) {
        (
            self.rx_bytes.load(Ordering::Relaxed),
            self.tx_bytes.load(Ordering::Relaxed),
        )
    }
}

impl Read for SessionSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.nonblocking.get() {
            self.wait_for_read(0)?;
        } else if let Some(ms) = self.wait_ms.get() {
            self.wait_for_read(ms)?;
        }
        let res = self.tcp.read(buf);
        if let Ok(n) = &res {
            self.rx_bytes.fetch_add(*n as u64, Ordering::Relaxed);
        }
        res
    }
}

impl Write for SessionSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let res = self.tcp.write(buf);
        if let Ok(n) = &res {
            self.tx_bytes.fetch_add(*n as u64, Ordering::Relaxed);
        }
        res
    }

    fn write_vectored(&mut self, bufs: &[IoSlice<'_>]) -> io::Result<usize> {
        let res = self.tcp.write_vectored(bufs);
        if let Ok(n) = &res {
            self.tx_bytes.fetch_add(*n as u64, Ordering::Relaxed);
        }
        res
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}
