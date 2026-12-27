//! Observe both ends without changing Tokio's buffering or half-close semantics.
use crate::diagnostics::Span;
use std::{
    io,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Counters {
    read: AtomicU64,
    written: AtomicU64,
    last_read: AtomicU64,
    blocked: AtomicU64,
}

struct Transfer<'a> {
    start: Instant,
    span: &'a Span,
    local: Counters,
    peer: Counters,
    end: &'static str,
}

impl Transfer<'_> {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64 + 1
    }

    fn report(&self, event: &'static str) {
        let now = self.now();
        let age = |counter: &AtomicU64| match counter.load(Relaxed) {
            0 => -1,
            t => now.saturating_sub(t) as i64,
        };
        self.span.event(
            event,
            &[
                ("transfer_ms", (now - 1) as i64),
                ("local_read", self.local.read.load(Relaxed) as i64),
                ("peer_read", self.peer.read.load(Relaxed) as i64),
                ("local_written", self.local.written.load(Relaxed) as i64),
                ("peer_written", self.peer.written.load(Relaxed) as i64),
                ("local_idle_ms", age(&self.local.last_read)),
                ("peer_idle_ms", age(&self.peer.last_read)),
                ("local_write_pending_ms", age(&self.local.blocked)),
                ("peer_write_pending_ms", age(&self.peer.blocked)),
            ],
        );
    }
}

impl Drop for Transfer<'_> {
    fn drop(&mut self) {
        self.report(self.end);
    }
}

struct Stream<'a, T> {
    inner: &'a mut T,
    transfer: &'a Transfer<'a>,
    stats: &'a Counters,
    local: bool,
}

impl<T> Stream<'_, T> {
    fn side(&self, local: &'static str, peer: &'static str) -> &'static str {
        if self.local {
            local
        } else {
            peer
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Stream<'_, T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.remaining();
        let result = Pin::new(&mut *self.inner).poll_read(cx, buf);
        match &result {
            Poll::Ready(Ok(())) if before > 0 => {
                let n = (before - buf.remaining()) as u64;
                if n == 0 {
                    self.transfer.report(self.side("local_eof", "peer_eof"));
                } else {
                    self.stats.last_read.store(self.transfer.now(), Relaxed);
                    if self.stats.read.fetch_add(n, Relaxed) == 0 {
                        self.transfer
                            .span
                            .mark(self.side("local_first_byte", "peer_first_byte"));
                    }
                }
            }
            Poll::Ready(Err(e)) => self
                .transfer
                .span
                .io(self.side("local_read_error", "peer_read_error"), e),
            _ => {}
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Stream<'_, T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut *self.inner).poll_write(cx, buf);
        match &result {
            Poll::Ready(Ok(n)) => {
                let since = self.stats.blocked.swap(0, Relaxed);
                if since != 0 {
                    let wait = self.transfer.now() - since;
                    if wait >= 1000 {
                        self.transfer.span.event(
                            self.side("local_write_resumed", "peer_write_resumed"),
                            &[("wait_ms", wait as i64)],
                        );
                    }
                }
                if *n == 0 && !buf.is_empty() {
                    self.transfer
                        .span
                        .mark(self.side("local_write_zero", "peer_write_zero"));
                }
                self.stats.written.fetch_add(*n as u64, Relaxed);
            }
            Poll::Ready(Err(e)) => self
                .transfer
                .span
                .io(self.side("local_write_error", "peer_write_error"), e),
            Poll::Pending if self.stats.blocked.load(Relaxed) == 0 => {
                self.stats.blocked.store(self.transfer.now(), Relaxed)
            }
            Poll::Pending => {}
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut *self.inner).poll_flush(cx);
        if let Poll::Ready(Err(e)) = &result {
            self.transfer
                .span
                .io(self.side("local_flush_error", "peer_flush_error"), e);
        }
        result
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut *self.inner).poll_shutdown(cx);
        if let Poll::Ready(Err(e)) = &result {
            self.transfer
                .span
                .io(self.side("local_shutdown_error", "peer_shutdown_error"), e);
        }
        result
    }
}

pub(super) async fn copy<T: AsyncRead + AsyncWrite + Unpin>(
    local: &mut T,
    peer: &mut T,
    cancel: &CancellationToken,
    span: &Span,
) {
    let mut transfer = Transfer {
        start: Instant::now(),
        span,
        local: Counters::default(),
        peer: Counters::default(),
        end: "task_dropped",
    };
    span.mark("forward_begin");
    transfer.end = {
        let mut a = Stream {
            inner: local,
            transfer: &transfer,
            stats: &transfer.local,
            local: true,
        };
        let mut b = Stream {
            inner: peer,
            transfer: &transfer,
            stats: &transfer.peer,
            local: false,
        };
        // Keep this future across samples. Recreating it would discard buffered bytes.
        let copy = tokio::io::copy_bidirectional_with_sizes(&mut a, &mut b, 64 * 1024, 64 * 1024);
        tokio::pin!(copy);
        let mut ticks = tokio::time::interval(Duration::from_secs(15));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticks.tick().await;
        loop {
            tokio::select! {
                _=cancel.cancelled()=>break "cancelled",
                result=&mut copy=>match result {
                    Ok(_)=>break "forward_complete",
                    Err(e)=>{span.io("copy_error",&e);break "forward_failed";}
                },
                _=ticks.tick()=>transfer.report("traffic"),
            }
        }
    };
}

#[cfg(test)]
mod tests;
