//! Counts every byte on the upstream sockets and closes them at the monthly cap.

use std::{
    io,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, ready},
    time::SystemTime,
};

use ekorre_core::{ByteCount, MonthlyUsage, UpstreamFailure, Usage, UsageLedger};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::watch,
};

/// The only byte counter. Clones share one total, over all sources and leases.
#[derive(Clone)]
pub struct Meter(Arc<Shared>);

struct Shared {
    books: Mutex<Books>,
    capped: watch::Sender<bool>,
}

struct Books {
    ledger: UsageLedger,
    cap: Option<u64>,
}

impl Meter {
    pub fn new(ledger: UsageLedger, cap: Option<u64>) -> Self {
        let capped = watch::Sender::new(ledger.usage(cap).cap_reached());
        Self(Arc::new(Shared {
            books: Mutex::new(Books { ledger, cap }),
            capped,
        }))
    }

    pub fn usage(&self) -> Usage {
        let books = self.books();
        books.ledger.usage(books.cap)
    }

    /// What to write to `usage.json`.
    pub fn monthly(&self) -> MonthlyUsage {
        *self.books().ledger.monthly()
    }

    pub fn start_session(&self) {
        self.books().ledger.start_session();
    }

    pub fn set_cap(&self, cap: Option<u64>) {
        self.update(|books| books.cap = cap);
    }

    /// Starts a new month when it is due. Without traffic nothing else would lift the cap.
    pub fn refresh(&self) {
        self.add(ByteCount::default());
    }

    /// True from the moment the cap is reached until a new month or a higher cap.
    pub fn capped(&self) -> watch::Receiver<bool> {
        self.0.capped.subscribe()
    }

    pub(crate) fn is_capped(&self) -> bool {
        *self.0.capped.borrow()
    }

    pub(crate) fn add(&self, bytes: ByteCount) {
        self.update(|books| books.ledger.add(bytes, SystemTime::now().into()));
    }

    fn update(&self, change: impl FnOnce(&mut Books)) {
        let mut books = self.books();
        change(&mut books);
        let reached = books.ledger.usage(books.cap).cap_reached();
        self.0
            .capped
            .send_if_modified(|capped| std::mem::replace(capped, reached) != reached);
    }

    fn books(&self) -> MutexGuard<'_, Books> {
        // Nothing panics while it holds this lock, so a poisoned one still guards sound data.
        self.0.books.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A socket whose traffic the meter counts. At the cap it fails with
/// [`UpstreamFailure::DataCapReached`], also when it is idle. A read or write that is already under
/// way finishes first, so each open connection can pass the cap by at most one buffer.
pub(crate) struct Metered<S> {
    socket: S,
    meter: Meter,
    cap_reached: Option<Pin<Box<dyn Future<Output = ()> + Send + Sync>>>,
}

fn wait_for_cap(meter: &Meter) -> Pin<Box<dyn Future<Output = ()> + Send + Sync>> {
    let mut capped = meter.capped();
    Box::pin(async move {
        // The meter in this struct keeps the sender alive, so this cannot fail.
        let _ = capped.wait_for(|capped| *capped).await;
    })
}

impl<S> Metered<S> {
    pub(crate) fn new(socket: S, meter: Meter) -> Self {
        let cap_reached = Some(wait_for_cap(&meter));
        Self {
            socket,
            meter,
            cap_reached,
        }
    }

    /// Registers the task to be woken at the cap without ever re-polling a completed future.
    fn check_cap(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.meter.is_capped() {
            self.cap_reached = None;
            return Err(io::Error::other(UpstreamFailure::DataCapReached));
        }
        let future = self
            .cap_reached
            .get_or_insert_with(|| wait_for_cap(&self.meter));
        if future.as_mut().poll(cx).is_ready() {
            self.cap_reached = None;
            if self.meter.is_capped() {
                return Err(io::Error::other(UpstreamFailure::DataCapReached));
            }
            // The cap was hit and then lifted before this poll; re-arm for any future cap.
            let rearmed = self.cap_reached.insert(wait_for_cap(&self.meter));
            if rearmed.as_mut().poll(cx).is_ready() {
                self.cap_reached = None;
                return Err(io::Error::other(UpstreamFailure::DataCapReached));
            }
        }
        Ok(())
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Metered<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check_cap(cx)?;
        let before = buffer.filled().len();
        ready!(Pin::new(&mut self.socket).poll_read(cx, buffer))?;
        let down = (buffer.filled().len() - before) as u64;
        self.meter.add(ByteCount { up: 0, down });
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Metered<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check_cap(cx)?;
        let written = ready!(Pin::new(&mut self.socket).poll_write(cx, bytes))?;
        self.meter.add(ByteCount {
            up: written as u64,
            down: 0,
        });
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}
