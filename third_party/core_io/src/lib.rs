//! Minimal `no_std`, no-heap I/O traits compatible with `fatfs 0.3`.
//!
//! `fatfs 0.3.6` supports `no_std` builds by routing all disk access through
//! the `core_io` crate. The published `core_io` release only builds with
//! 2018-era nightly compilers, so this workspace patches it with the small
//! stable-Rust subset of `core_io::io` that `fatfs` uses: [`Read`], [`Write`],
//! [`Seek`], [`Error`], [`ErrorKind`], and [`SeekFrom`]. It has no heap or
//! allocation and is compiled for both the Cortex-M target and host tests.

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

/// Result type returned by all I/O operations.
pub type Result<T> = core::result::Result<T, Error>;

/// Category of an I/O error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The requested item was not found.
    NotFound,
    /// The item already exists.
    AlreadyExists,
    /// The caller supplied an invalid value.
    InvalidInput,
    /// The stream ended before the requested bytes were read.
    UnexpectedEof,
    /// Any other I/O or media error.
    Other,
}

/// Minimal I/O error carrying an [`ErrorKind`] and a static message.
///
/// The message is a `&'static str` rather than an owned string so errors stay
/// fixed-size and allocation-free. `fatfs` uses distinct static messages for
/// conditions such as a full volume, a non-empty directory, and damaged media,
/// which lets callers classify failures without a heap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    message: &'static str,
}

impl Error {
    /// Creates an error with the given kind and static message.
    pub const fn new(kind: ErrorKind, message: &'static str) -> Self {
        Self { kind, message }
    }

    /// Returns the error category.
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the static diagnostic message.
    pub const fn message(&self) -> &'static str {
        self.message
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Error")
            .field("kind", &self.kind)
            .field("message", &self.message)
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message)
    }
}

/// Position to seek to in a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekFrom {
    /// Absolute byte offset from the start of the stream.
    Start(u64),
    /// Relative byte offset from the current position.
    Current(i64),
    /// Relative byte offset from the end of the stream.
    End(i64),
}

/// Byte-oriented read trait used by `fatfs`.
pub trait Read {
    /// Reads up to `buf.len()` bytes and returns the number read.
    ///
    /// Returns `Ok(0)` at end of stream.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize>;

    /// Reads exactly `buf.len()` bytes or returns [`ErrorKind::UnexpectedEof`].
    fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.read(buf) {
                Ok(0) => {
                    return Err(Error::new(
                        ErrorKind::UnexpectedEof,
                        "failed to fill whole buffer",
                    ))
                }
                Ok(count) => {
                    let (_, rest) = buf.split_at_mut(count);
                    buf = rest;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// Byte-oriented write trait used by `fatfs`.
pub trait Write {
    /// Writes up to `buf.len()` bytes and returns the number written.
    fn write(&mut self, buf: &[u8]) -> Result<usize>;

    /// Flushes buffered data to the underlying device.
    fn flush(&mut self) -> Result<()>;

    /// Writes every byte in `buf` or returns an error.
    fn write_all(&mut self, mut buf: &[u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.write(buf) {
                Ok(0) => return Err(Error::new(ErrorKind::Other, "failed to write whole buffer")),
                Ok(count) => {
                    let (_, rest) = buf.split_at(count);
                    buf = rest;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// Stream positioning trait used by `fatfs`.
pub trait Seek {
    /// Moves the stream position and returns the new absolute byte offset.
    fn seek(&mut self, pos: SeekFrom) -> Result<u64>;
}

impl<R: Read + ?Sized> Read for &mut R {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        (**self).read(buf)
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<()> {
        (**self).read_exact(buf)
    }
}

impl<W: Write + ?Sized> Write for &mut W {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        (**self).write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        (**self).flush()
    }

    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        (**self).write_all(buf)
    }
}

impl<S: Seek + ?Sized> Seek for &mut S {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        (**self).seek(pos)
    }
}

/// In-memory byte cursor over a borrowed byte slice.
pub struct Cursor<T> {
    inner: T,
    position: u64,
}

impl<T: AsRef<[u8]>> Cursor<T> {
    /// Wraps `inner` with the cursor at offset zero.
    pub const fn new(inner: T) -> Self {
        Self {
            inner,
            position: 0,
        }
    }

    /// Returns the current byte offset.
    pub const fn position(&self) -> u64 {
        self.position
    }
}

impl<T: AsRef<[u8]>> Read for Cursor<T> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let data = self.inner.as_ref();
        let start = core::cmp::min(self.position, data.len() as u64) as usize;
        let available = &data[start..];
        let count = core::cmp::min(buf.len(), available.len());
        buf[..count].copy_from_slice(&available[..count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl<T: AsRef<[u8]>> Seek for Cursor<T> {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        let end = self.inner.as_ref().len() as u64;
        let next = match pos {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(offset) => self.position as i128 + i128::from(offset),
            SeekFrom::End(offset) => end as i128 + i128::from(offset),
        };
        if next < 0 {
            return Err(Error::new(ErrorKind::InvalidInput, "negative seek"));
        }
        self.position = core::cmp::min(next as u64, end);
        Ok(self.position)
    }
}

/// Common trait imports used by `fatfs` internals.
pub mod prelude {
    pub use super::{Read, Seek, Write};
}
