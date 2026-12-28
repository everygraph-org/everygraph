// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Fault injection for tests.
//! Built only with the feature `faults`, which no shipped crate enables.
//!
//! [`Faulty`] wraps any [`ByteSource`] or [`ByteSink`], and [`FaultyWriter`] any
//! [`io::Write`], and makes the `k`-th operation fail: a write or a length change with
//! `ENOSPC` (after writing half of its bytes), a read with `EIO` or as a short read, a
//! sync with `EIO`. Several of them can share one count ([`Faults`]), so that `k` runs
//! over every operation on every file of a job. A test runs the same work once for every
//! `k` below the operation count of a clean run, and checks that each failure comes back
//! as a typed error and leaves the files as they should be.
//!
//! [`Faulty::durable`] is what a crash at that moment would leave. After a failed sync
//! the file holds what [`AfterFailedSync`] says: the new bytes (ext4 and XFS keep them in
//! the page cache) or the bytes of the last successful sync (btrfs reverts to them).
//! Either way the bytes written before the failed sync never become durable, even after
//! a later sync succeeds: Linux marks the failed pages clean and never writes them again
//! (Rebello et al., ATC'20). [`FaultPlan::lost_write`] goes one step further: a device that
//! acknowledges a sync and still loses a write (Zheng et al., FAST'13).

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use everygraph_core::{AccessHint, ByteSink, ByteSource, ReadError, WriteError, index};

/// The kinds of operation counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Op {
    /// [`ByteSource::read_at`].
    Read,
    /// [`ByteSink::write_at`] or [`io::Write::write`].
    Write,
    /// [`ByteSink::set_len`].
    SetLen,
    /// [`ByteSink::sync`].
    Sync,
}

/// What a failed sync leaves in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterFailedSync {
    /// The bytes written since the last sync stay (ext4, XFS).
    KeepNew,
    /// The bytes of the last successful sync come back (btrfs).
    Revert,
}

/// Which operation fails, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultPlan {
    /// The operation that fails, counted from 0 over every operation; `None` for none.
    pub at: Option<u64>,
    /// A failed read is a short read (half the buffer filled, then end of file) rather
    /// than `EIO`.
    pub short_read: bool,
    /// What a failed sync leaves.
    pub after_failed_sync: AfterFailedSync,
    /// The write with this operation number returns, and so does every later sync, but
    /// the write never becomes durable: the device lost it.
    pub lost_write: Option<u64>,
}

impl FaultPlan {
    /// Fails nothing: counts the operations of a clean run.
    pub const NONE: Self = Self {
        at: None,
        short_read: false,
        after_failed_sync: AfterFailedSync::KeepNew,
        lost_write: None,
    };

    /// Fails operation `k`.
    #[must_use]
    pub const fn at(k: u64) -> Self {
        Self {
            at: Some(k),
            ..Self::NONE
        }
    }
}

/// The count of operations and the plan, shared by every source, sink and writer of one
/// run.
#[derive(Debug)]
pub struct Faults {
    plan: FaultPlan,
    ops: AtomicU64,
    failed: Mutex<Option<Op>>,
}

impl Faults {
    /// A new count, at 0.
    #[must_use]
    pub fn new(plan: FaultPlan) -> Arc<Self> {
        Arc::new(Self {
            plan,
            ops: AtomicU64::new(0),
            failed: Mutex::new(None),
        })
    }

    /// Operations so far, the failed one included.
    pub fn ops(&self) -> u64 {
        self.ops.load(Ordering::Relaxed)
    }

    /// The kind of the operation that was made to fail, if it was reached.
    ///
    /// # Panics
    ///
    /// If another thread panicked while it held the record.
    pub fn failed(&self) -> Option<Op> {
        *self.failed.lock().expect("not poisoned")
    }

    /// Counts an operation of kind `op`; returns its number and whether it is the one to
    /// fail.
    fn count(&self, op: Op) -> (u64, bool) {
        let k = self.ops.fetch_add(1, Ordering::Relaxed);
        let fails = self.plan.at == Some(k);
        if fails {
            *self.failed.lock().expect("not poisoned") = Some(op);
        }
        (k, fails)
    }
}

/// A source or sink whose operation [`FaultPlan::at`] fails. Reads never come from
/// [`ByteSource::as_slice`], so that every read is counted.
#[derive(Debug)]
pub struct Faulty<S> {
    inner: S,
    faults: Arc<Faults>,
    durable: Vec<u8>,
    /// Ranges written since the last sync, that the next successful sync makes durable.
    pending: Vec<Range<u64>>,
    /// The shortest length set since the last successful sync.
    cut: Option<u64>,
}

impl<S: ByteSource> Faulty<S> {
    /// Wraps `inner`, whose bytes now are taken as durable, with a count of its own.
    ///
    /// # Panics
    ///
    /// If `inner` cannot be read (test sources are small).
    pub fn new(inner: S, plan: FaultPlan) -> Self {
        Self::sharing(inner, Faults::new(plan))
    }

    /// Wraps `inner`, whose bytes now are taken as durable, counting in `faults`.
    ///
    /// # Panics
    ///
    /// If `inner` cannot be read (test sources are small).
    pub fn sharing(inner: S, faults: Arc<Faults>) -> Self {
        let durable = read_all(&inner);
        Self {
            inner,
            faults,
            durable,
            pending: Vec::new(),
            cut: None,
        }
    }

    /// Operations so far on every file of the count, the failed one included.
    pub fn ops(&self) -> u64 {
        self.faults.ops()
    }

    /// The kind of the operation that was made to fail, if it was reached.
    pub fn failed(&self) -> Option<Op> {
        self.faults.failed()
    }

    /// The bytes a crash now would leave.
    pub fn durable(&self) -> &[u8] {
        &self.durable
    }

    /// The wrapped source or sink, as the process sees it.
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    /// The wrapped source or sink.
    pub fn into_inner(self) -> S {
        self.inner
    }
}

fn read_all<S: ByteSource>(source: &S) -> Vec<u8> {
    let len = index(source.len());
    let mut bytes = vec![0; len];
    source
        .read_at(0, &mut bytes)
        .expect("a test source can be read");
    bytes
}

fn no_space() -> io::Error {
    io::Error::new(io::ErrorKind::StorageFull, "injected ENOSPC")
}

fn eio() -> io::Error {
    io::Error::other("injected EIO")
}

impl<S: ByteSource> ByteSource for Faulty<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        if !self.faults.count(Op::Read).1 {
            return self.inner.read_at(offset, buf);
        }
        if self.faults.plan.short_read {
            let half = buf.len() / 2;
            self.inner.read_at(offset, &mut buf[..half])?;
            return Err(ReadError::Backend(Box::new(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "injected short read",
            ))));
        }
        Err(ReadError::Backend(Box::new(eio())))
    }

    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        self.inner.advise(range, hint);
    }
}

impl<S: ByteSink> ByteSink for Faulty<S> {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        let (k, fails) = self.faults.count(Op::Write);
        let data = if fails { &data[..data.len() / 2] } else { data };
        self.inner.write_at(offset, data)?;
        if self.faults.plan.lost_write != Some(k) {
            self.pending.push(offset..offset + data.len() as u64);
        }
        if fails {
            return Err(WriteError::Backend(Box::new(no_space())));
        }
        Ok(())
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        if self.faults.count(Op::SetLen).1 {
            return Err(WriteError::Backend(Box::new(no_space())));
        }
        self.inner.set_len(len)?;
        self.cut = Some(self.cut.map_or(len, |cut| cut.min(len)));
        Ok(())
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        if !self.faults.count(Op::Sync).1 {
            self.inner.sync()?;
            if let Some(cut) = self.cut.take() {
                self.durable.truncate(index(cut));
            }
            let len = self.inner.len();
            self.durable.resize(index(len), 0);
            for range in self.pending.drain(..) {
                let range = range.start.min(len)..range.end.min(len);
                let at = index(range.start);
                let end = index(range.end);
                self.inner
                    .read_at(range.start, &mut self.durable[at..end])
                    .expect("a test sink can be read");
            }
            return Ok(());
        }
        // The pages of the pending writes are clean now: no later sync writes them.
        self.pending.clear();
        if self.faults.plan.after_failed_sync == AfterFailedSync::Revert {
            self.cut = None;
            self.inner.set_len(self.durable.len() as u64)?;
            self.inner.write_at(0, &self.durable)?;
        }
        Err(WriteError::Backend(Box::new(eio())))
    }
}

/// An [`io::Write`] whose write [`FaultPlan::at`] fails with `ENOSPC`, after writing half of
/// its bytes. It never shortens a write on its own, so a failure is the planned one.
#[derive(Debug)]
pub struct FaultyWriter<W> {
    inner: W,
    faults: Arc<Faults>,
}

impl<W: io::Write> FaultyWriter<W> {
    /// Wraps `inner`, counting in `faults`.
    pub const fn sharing(inner: W, faults: Arc<Faults>) -> Self {
        Self { inner, faults }
    }

    /// The wrapped writer.
    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: io::Write> io::Write for FaultyWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.faults.count(Op::Write).1 {
            self.inner.write_all(&buf[..buf.len() / 2])?;
            return Err(no_space());
        }
        self.inner.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
