//! Simulated USB stick backed by one fixed semihosting image file.
//!
//! QEMU's MPS2 AN386 machine has no USB controller. To exercise the storage
//! layer without real USB hardware, this backend exposes a single hard-coded
//! host file, [`IMAGE_FILE_NAME`], through ARM semihosting file calls. No API
//! accepts a host path: the only way to change the backing file is to change
//! this constant and rebuild. Real USB hardware is not implemented.
//!
//! The image is opened read/write in binary mode, so inserting a missing file
//! fails instead of creating an empty file, and ejected media cannot be read
//! or written until it is opened again. The platform crate is compiled only
//! for bare-metal ARM targets; host tests exercise the kernel storage layer
//! with an in-memory block device.

use kernel::storage::{BlockDevice, BlockError, BLOCK_SIZE};

use crate::semihosting;

/// Fixed host image filename used for the simulated USB stick.
///
/// The NUL terminator is stored separately in [`IMAGE_NAME`]. This is the
/// only host filename the firmware can access for storage.
pub const IMAGE_FILE_NAME: &str = "nano-rx-usb.img";

/// Length of [`IMAGE_FILE_NAME`] in bytes, excluding the NUL terminator.
const IMAGE_NAME_LEN: u32 = 15;

/// NUL-terminated copy of [`IMAGE_FILE_NAME`] for semihosting `SYS_OPEN`.
static IMAGE_NAME: [u8; 16] = *b"nano-rx-usb.img\0";

const SYS_OPEN: u32 = 0x01;
const SYS_CLOSE: u32 = 0x02;
const SYS_WRITE: u32 = 0x05;
const SYS_READ: u32 = 0x06;
const SYS_SEEK: u32 = 0x0A;
const SYS_FLEN: u32 = 0x0C;

/// Semihosting open mode 3 is `"r+b"`: read/write, binary, file must exist.
const OPEN_MODE_READ_WRITE: u32 = 3;

/// Semihosting-backed removable block device using the fixed image file.
pub struct SemihostingDisk {
    handle: Option<u32>,
    blocks: u32,
}

impl SemihostingDisk {
    /// Creates a closed (ejected) simulated stick.
    pub const fn new() -> Self {
        Self {
            handle: None,
            blocks: 0,
        }
    }

    /// Returns whether the fixed image is currently open.
    pub const fn is_inserted(&self) -> bool {
        self.handle.is_some()
    }

    /// Returns the open handle or an ejection error.
    fn handle(&self) -> Result<u32, BlockError> {
        self.handle.ok_or(BlockError::Ejected)
    }

    /// Opens the fixed image and records its sector count.
    fn open_image(&mut self) -> Result<(), BlockError> {
        if self.handle.is_some() {
            return Ok(());
        }
        let open_block = [
            IMAGE_NAME.as_ptr() as u32,
            OPEN_MODE_READ_WRITE,
            IMAGE_NAME_LEN,
        ];
        // SAFETY: `open_block` is a live three-word parameter block and
        // `IMAGE_NAME` is a static NUL-terminated string. `SYS_OPEN` only
        // reads that memory and returns a handle or a negative error value.
        let result = semihosting::call(SYS_OPEN, open_block.as_ptr() as u32);
        if (result as i32) < 0 {
            return Err(BlockError::NotPresent);
        }
        let handle = result;
        // ARM semihosting `SYS_FLEN` takes a one-word parameter block holding
        // the open file handle, not the handle by value.
        let flen_block = [handle];
        // SAFETY: `flen_block` is a live one-word parameter block and `handle`
        // is a valid open file handle returned by SYS_OPEN. SYS_FLEN reads only
        // that word and returns the file length or a negative error value.
        let length = semihosting::call(SYS_FLEN, flen_block.as_ptr() as u32);
        if (length as i32) < 0 {
            let _ = close_handle(handle);
            return Err(BlockError::Io);
        }
        let blocks = length / BLOCK_SIZE as u32;
        if blocks == 0 {
            let _ = close_handle(handle);
            return Err(BlockError::OutOfRange);
        }
        self.handle = Some(handle);
        self.blocks = blocks;
        Ok(())
    }

    /// Closes the open image, if any.
    fn close_image(&mut self) -> Result<(), BlockError> {
        let Some(handle) = self.handle.take() else {
            return Err(BlockError::Ejected);
        };
        self.blocks = 0;
        close_handle(handle)
    }

    /// Seeks the open image to an absolute byte offset.
    fn seek_to(&mut self, offset: u64) -> Result<(), BlockError> {
        let handle = self.handle()?;
        if offset > u64::from(u32::MAX) {
            return Err(BlockError::OutOfRange);
        }
        // ARM semihosting `SYS_SEEK` takes a two-word parameter block:
        // `[handle, byte_offset]` on 32-bit targets.
        let seek_block = [handle, offset as u32];
        // SAFETY: `seek_block` is a live two-word parameter block; SYS_SEEK
        // reads only that block and the handle refers to the open fixed image.
        let result = semihosting::call(SYS_SEEK, seek_block.as_ptr() as u32);
        if (result as i32) < 0 {
            Err(BlockError::Io)
        } else {
            Ok(())
        }
    }
}

impl Default for SemihostingDisk {
    fn default() -> Self {
        Self::new()
    }
}

fn close_handle(handle: u32) -> Result<(), BlockError> {
    // ARM semihosting `SYS_CLOSE` takes a one-word parameter block holding the
    // open file handle, not the handle by value.
    let close_block = [handle];
    // SAFETY: `close_block` is a live one-word parameter block and `handle` is
    // an open semihosting file handle. SYS_CLOSE reads only that word.
    let result = semihosting::call(SYS_CLOSE, close_block.as_ptr() as u32);
    if (result as i32) < 0 {
        Err(BlockError::Io)
    } else {
        Ok(())
    }
}

impl BlockDevice for SemihostingDisk {
    fn open(&mut self) -> Result<(), BlockError> {
        self.open_image()
    }

    fn close(&mut self) -> Result<(), BlockError> {
        self.close_image()
    }

    fn block_count(&mut self) -> Result<u32, BlockError> {
        if self.handle.is_some() {
            Ok(self.blocks)
        } else {
            Err(BlockError::Ejected)
        }
    }

    fn read_block(&mut self, block: u32, buffer: &mut [u8; BLOCK_SIZE]) -> Result<(), BlockError> {
        let handle = self.handle()?;
        if block >= self.blocks {
            return Err(BlockError::OutOfRange);
        }
        self.seek_to(u64::from(block) * BLOCK_SIZE as u64)?;
        let read_block = [handle, buffer.as_mut_ptr() as u32, BLOCK_SIZE as u32];
        // SAFETY: `read_block` is a live parameter block pointing at `buffer`,
        // which is a valid writable 512-byte slice for the duration of the
        // call. SYS_READ writes at most that many bytes into it.
        let result = semihosting::call(SYS_READ, read_block.as_ptr() as u32);
        if (result as i32) < 0 || result != 0 {
            Err(BlockError::Io)
        } else {
            Ok(())
        }
    }

    fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), BlockError> {
        let handle = self.handle()?;
        if block >= self.blocks {
            return Err(BlockError::OutOfRange);
        }
        self.seek_to(u64::from(block) * BLOCK_SIZE as u64)?;
        let write_block = [handle, data.as_ptr() as u32, BLOCK_SIZE as u32];
        // SAFETY: `write_block` is a live parameter block pointing at `data`,
        // which is a valid readable 512-byte slice for the duration of the
        // call. SYS_WRITE reads at most that many bytes from it.
        let result = semihosting::call(SYS_WRITE, write_block.as_ptr() as u32);
        if (result as i32) < 0 || result != 0 {
            Err(BlockError::Io)
        } else {
            Ok(())
        }
    }

    fn flush(&mut self) -> Result<(), BlockError> {
        if self.handle.is_some() {
            Ok(())
        } else {
            Err(BlockError::Ejected)
        }
    }
}
