//! Block-device and FAT file layer for the optional `usb-storage` feature.
//!
//! The kernel side is hardware independent and uses no heap. [`BlockDevice`]
//! is the small sector interface implemented by removable-media backends; on
//! QEMU the MPS2 platform implements it over a single fixed semihosting image
//! file, and host tests use an in-memory device. [`Storage`] mounts a FAT
//! filesystem from the `fatfs` crate over that device and exposes bounded
//! list/read/write/copy/remove/mkdir operations.
//!
//! Missing, ejected, full, and damaged media are reported as
//! [`StorageError`] values instead of panicking. The layer has no `unsafe`
//! code and no allocator: all buffers are fixed-size locals or caller-owned
//! buffers.

use core_io::{Error as IoError, ErrorKind, Read, Seek, SeekFrom, Write};
use fatfs::{FileSystem, FsOptions};

/// Size of one block in bytes. FAT volumes use 512-byte sectors at minimum.
pub const BLOCK_SIZE: usize = 512;

/// Error returned by a [`BlockDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    /// The host image or simulated stick is not present.
    NotPresent,
    /// The media was ejected.
    Ejected,
    /// The underlying device reported an I/O failure.
    Io,
    /// The requested block is outside the media capacity.
    OutOfRange,
    /// The device is read-only.
    ReadOnly,
    /// The device does not support the operation.
    Unsupported,
}

/// Fixed-sector block device used by the FAT layer.
///
/// `open`/`close` model inserting and ejecting removable media. A backend that
/// is always present can leave their default implementations in place.
pub trait BlockDevice {
    /// Opens the media for access. Returns [`BlockError::NotPresent`] when the
    /// image or stick is missing.
    fn open(&mut self) -> Result<(), BlockError> {
        Ok(())
    }

    /// Closes the media. Subsequent block access should fail until `open`.
    fn close(&mut self) -> Result<(), BlockError> {
        Ok(())
    }

    /// Returns the number of [`BLOCK_SIZE`] blocks currently available.
    fn block_count(&mut self) -> Result<u32, BlockError>;

    /// Reads one block into `buffer`.
    fn read_block(&mut self, block: u32, buffer: &mut [u8; BLOCK_SIZE]) -> Result<(), BlockError>;

    /// Writes one block from `data`.
    fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), BlockError>;

    /// Flushes any buffered writes.
    fn flush(&mut self) -> Result<(), BlockError> {
        Ok(())
    }
}

/// State of the simulated removable media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaState {
    /// No media is mounted (never inserted, missing, or ejected).
    Ejected,
    /// Media is inserted and a FAT filesystem was mounted successfully.
    Mounted,
}

/// Error returned by the FAT storage layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StorageError {
    /// No image or stick is present.
    NoMedia,
    /// The media was ejected.
    Ejected,
    /// Media is already mounted.
    AlreadyMounted,
    /// Media is not mounted, so it cannot be ejected.
    NotMounted,
    /// The FAT filesystem or media contents are damaged or truncated.
    Damaged,
    /// The volume is full.
    Full,
    /// A path or file was not found.
    NotFound,
    /// An entry already exists.
    AlreadyExists,
    /// A directory is not empty.
    NotEmpty,
    /// The path names a directory where a file was required.
    IsDirectory,
    /// A path component is not a directory.
    NotDirectory,
    /// A file or directory name is not a valid FAT 8.3 short name.
    InvalidName,
    /// An argument (for example a source and destination copy path) is invalid.
    InvalidInput,
    /// The device reported an I/O failure.
    Io,
}

impl StorageError {
    /// Returns a non-zero byte code for compact message passing.
    pub const fn code(self) -> u8 {
        self as u8 + 1
    }

    /// Decodes a code produced by [`Self::code`]. Zero means success.
    pub const fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::NoMedia,
            2 => Self::Ejected,
            3 => Self::AlreadyMounted,
            4 => Self::NotMounted,
            5 => Self::Damaged,
            6 => Self::Full,
            7 => Self::NotFound,
            8 => Self::AlreadyExists,
            9 => Self::NotEmpty,
            10 => Self::IsDirectory,
            11 => Self::NotDirectory,
            12 => Self::InvalidName,
            13 => Self::InvalidInput,
            14 => Self::Io,
            _ => return None,
        })
    }
}

/// Byte capacity and free-space summary for the mounted volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageStats {
    /// FAT cluster size in bytes.
    pub cluster_size: u32,
    /// Total data capacity in bytes.
    pub total_bytes: u64,
    /// Free capacity in bytes.
    pub free_bytes: u64,
}

/// FAT filesystem over a removable [`BlockDevice`].
pub struct Storage<D: BlockDevice> {
    device: D,
    state: MediaState,
}

impl<D: BlockDevice> Storage<D> {
    /// Creates a storage service with no media inserted.
    pub const fn new(device: D) -> Self {
        Self {
            device,
            state: MediaState::Ejected,
        }
    }

    /// Returns whether media is currently mounted.
    pub const fn state(&self) -> MediaState {
        self.state
    }

    /// Returns whether media is currently mounted.
    pub const fn is_mounted(&self) -> bool {
        matches!(self.state, MediaState::Mounted)
    }

    /// Returns a shared reference to the underlying device.
    pub const fn device(&self) -> &D {
        &self.device
    }

    /// Inserts media, opens the backend, and probes the FAT filesystem.
    pub fn insert(&mut self) -> Result<(), StorageError> {
        if self.state == MediaState::Mounted {
            return Err(StorageError::AlreadyMounted);
        }
        if let Err(error) = self.device.open() {
            self.state = MediaState::Ejected;
            return Err(map_block_error(error));
        }
        let result = self.probe_mount();
        if result.is_err() {
            let _ = self.device.close();
            self.state = MediaState::Ejected;
        } else {
            self.state = MediaState::Mounted;
        }
        result
    }

    /// Ejects media and closes the backend.
    pub fn eject(&mut self) -> Result<(), StorageError> {
        if self.state != MediaState::Mounted {
            return Err(StorageError::NotMounted);
        }
        self.state = MediaState::Ejected;
        self.device.close().map_err(map_block_error)
    }

    /// Lists a directory, passing `(name, is_dir, size_bytes)` to `visitor`.
    ///
    /// An empty path or `/` lists the root directory. Returns the number of
    /// entries visited.
    pub fn list<F: FnMut(&str, bool, u64)>(
        &mut self,
        path: &str,
        mut visitor: F,
    ) -> Result<usize, StorageError> {
        let path = clean_dir_path(path)?;
        self.with_fs(|fs| {
            let root = fs.root_dir();
            let dir = if path.is_empty() {
                root
            } else {
                root.open_dir(path).map_err(|e| map_io_error(&e))?
            };
            let mut count = 0usize;
            for entry in dir.iter() {
                let entry = entry.map_err(|e| map_io_error(&e))?;
                let raw_name = entry.short_file_name_as_bytes();
                // Hide the FAT "." and ".." directory links from listings.
                if raw_name == b"." || raw_name == b".." {
                    continue;
                }
                let mut name_buffer = [0u8; 12];
                let name = format_short_name(raw_name, &mut name_buffer);
                visitor(name, entry.is_dir(), entry.len());
                count += 1;
            }
            Ok(count)
        })
    }

    /// Reads a file, passing chunks to `consumer`, and returns bytes read.
    pub fn read<F: FnMut(&[u8])>(
        &mut self,
        path: &str,
        mut consumer: F,
    ) -> Result<u64, StorageError> {
        let path = clean_path(path)?;
        self.with_fs(|fs| {
            let root = fs.root_dir();
            let mut file = root.open_file(path).map_err(|e| map_io_error(&e))?;
            let mut buffer = [0u8; 256];
            let mut total = 0u64;
            loop {
                let count = file.read(&mut buffer).map_err(|e| map_io_error(&e))?;
                if count == 0 {
                    break;
                }
                consumer(&buffer[..count]);
                total += count as u64;
            }
            Ok(total)
        })
    }

    /// Creates or replaces a file with `data` and returns the byte count.
    pub fn write(&mut self, path: &str, data: &[u8]) -> Result<usize, StorageError> {
        let path = clean_path(path)?;
        self.with_fs(|fs| {
            let root = fs.root_dir();
            let mut file = root.create_file(path).map_err(|e| map_io_error(&e))?;
            file.truncate().map_err(|e| map_io_error(&e))?;
            if let Err(error) = file.write_all(data) {
                let mapped = map_io_error(&error);
                drop(file);
                let _ = root.remove(path);
                return Err(mapped);
            }
            file.flush().map_err(|e| map_io_error(&e))?;
            Ok(data.len())
        })
    }

    /// Copies one file to another path and returns the byte count.
    pub fn copy(&mut self, source: &str, destination: &str) -> Result<u64, StorageError> {
        let source = clean_path(source)?;
        let destination = clean_path(destination)?;
        if source.eq_ignore_ascii_case(destination) {
            return Err(StorageError::InvalidInput);
        }
        self.with_fs(|fs| {
            let root = fs.root_dir();
            let mut input = root.open_file(source).map_err(|e| map_io_error(&e))?;
            let mut output = root
                .create_file(destination)
                .map_err(|e| map_io_error(&e))?;
            output.truncate().map_err(|e| map_io_error(&e))?;
            let mut buffer = [0u8; 256];
            let mut total = 0u64;
            loop {
                let count = match input.read(&mut buffer) {
                    Ok(count) => count,
                    Err(error) => {
                        let mapped = map_io_error(&error);
                        drop(output);
                        let _ = root.remove(destination);
                        return Err(mapped);
                    }
                };
                if count == 0 {
                    break;
                }
                if let Err(error) = output.write_all(&buffer[..count]) {
                    let mapped = map_io_error(&error);
                    drop(output);
                    let _ = root.remove(destination);
                    return Err(mapped);
                }
                total += count as u64;
            }
            if let Err(error) = output.flush() {
                let mapped = map_io_error(&error);
                drop(output);
                let _ = root.remove(destination);
                return Err(mapped);
            }
            Ok(total)
        })
    }

    /// Removes a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result<(), StorageError> {
        let path = clean_path(path)?;
        self.with_fs(|fs| {
            let root = fs.root_dir();
            root.remove(path).map_err(|e| map_io_error(&e))
        })
    }

    /// Creates a directory. Fails with [`StorageError::AlreadyExists`] if the
    /// directory already exists.
    pub fn mkdir(&mut self, path: &str) -> Result<(), StorageError> {
        let path = clean_path(path)?;
        self.with_fs(|fs| {
            let root = fs.root_dir();
            match root.open_dir(path) {
                Ok(_) => return Err(StorageError::AlreadyExists),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    let mapped = map_io_error(&error);
                    if mapped != StorageError::NotFound {
                        return Err(mapped);
                    }
                }
            }
            root.create_dir(path).map_err(|e| map_io_error(&e))?;
            Ok(())
        })
    }

    /// Returns capacity and free-space statistics for the mounted volume.
    pub fn stats(&mut self) -> Result<StorageStats, StorageError> {
        self.with_fs(|fs| {
            let stats = fs.stats().map_err(|e| map_io_error(&e))?;
            let cluster = u64::from(stats.cluster_size());
            Ok(StorageStats {
                cluster_size: stats.cluster_size(),
                total_bytes: cluster.saturating_mul(u64::from(stats.total_clusters())),
                free_bytes: cluster.saturating_mul(u64::from(stats.free_clusters())),
            })
        })
    }

    fn probe_mount(&mut self) -> Result<(), StorageError> {
        validate_media(&mut self.device)?;
        let disk = FatDisk::new(&mut self.device)?;
        let fs = FileSystem::new(disk, FsOptions::new()).map_err(|e| map_io_error(&e))?;
        fs.unmount().map_err(|e| map_io_error(&e))
    }

    fn with_fs<R>(
        &mut self,
        operation: impl FnOnce(&FileSystem<FatDisk<'_, D>>) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        if self.state != MediaState::Mounted {
            return Err(StorageError::Ejected);
        }
        if let Err(error) = validate_media(&mut self.device) {
            if matches!(error, StorageError::NoMedia | StorageError::Ejected) {
                self.state = MediaState::Ejected;
            }
            return Err(error);
        }
        let disk = FatDisk::new(&mut self.device)?;
        let fs = match FileSystem::new(disk, FsOptions::new()) {
            Ok(fs) => fs,
            Err(error) => {
                let mapped = map_io_error(&error);
                if matches!(mapped, StorageError::NoMedia | StorageError::Ejected) {
                    self.state = MediaState::Ejected;
                }
                return Err(mapped);
            }
        };
        let result = operation(&fs);
        let unmount = fs.unmount().map_err(|e| map_io_error(&e));
        match (result, unmount) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
        }
    }
}

/// Validates the FAT boot sector and checks that the volume fits the media.
///
/// `fatfs` validates the BPB fields but does not compare the declared volume
/// size with the underlying device, so a truncated image would otherwise mount
/// and fail later. Checking here reports such media as [`StorageError::Damaged`]
/// before any filesystem operation can run.
fn validate_media<D: BlockDevice>(device: &mut D) -> Result<(), StorageError> {
    let blocks = device.block_count().map_err(map_block_error)?;
    if blocks == 0 {
        return Err(StorageError::Damaged);
    }
    let mut boot = [0u8; BLOCK_SIZE];
    device.read_block(0, &mut boot).map_err(map_block_error)?;
    if boot[510] != 0x55 || boot[511] != 0xAA {
        return Err(StorageError::Damaged);
    }
    let bytes_per_sector = u64::from(u16::from_le_bytes([boot[11], boot[12]]));
    if !(512..=4096).contains(&bytes_per_sector) || !bytes_per_sector.is_power_of_two() {
        return Err(StorageError::Damaged);
    }
    let total_16 = u64::from(u16::from_le_bytes([boot[19], boot[20]]));
    let total_32 = u64::from(u32::from_le_bytes([boot[32], boot[33], boot[34], boot[35]]));
    let total_sectors = if total_16 != 0 { total_16 } else { total_32 };
    if total_sectors == 0 {
        return Err(StorageError::Damaged);
    }
    let volume_bytes = total_sectors
        .checked_mul(bytes_per_sector)
        .ok_or(StorageError::Damaged)?;
    let capacity = u64::from(blocks)
        .checked_mul(BLOCK_SIZE as u64)
        .ok_or(StorageError::Damaged)?;
    if volume_bytes > capacity {
        return Err(StorageError::Damaged);
    }
    Ok(())
}

/// Byte-addressed `core_io` adapter over a [`BlockDevice`].
struct FatDisk<'a, D: BlockDevice> {
    device: &'a mut D,
    position: u64,
    length: u64,
}

impl<'a, D: BlockDevice> FatDisk<'a, D> {
    fn new(device: &'a mut D) -> Result<Self, StorageError> {
        let blocks = device.block_count().map_err(map_block_error)?;
        Ok(Self {
            device,
            position: 0,
            length: u64::from(blocks) * BLOCK_SIZE as u64,
        })
    }
}

impl<D: BlockDevice> Read for FatDisk<'_, D> {
    fn read(&mut self, buffer: &mut [u8]) -> core_io::Result<usize> {
        if buffer.is_empty() || self.position >= self.length {
            return Ok(0);
        }
        let mut total = 0usize;
        while total < buffer.len() && self.position < self.length {
            let block = (self.position / BLOCK_SIZE as u64) as u32;
            let offset = (self.position % BLOCK_SIZE as u64) as usize;
            let count = core::cmp::min(buffer.len() - total, BLOCK_SIZE - offset);
            let mut sector = [0u8; BLOCK_SIZE];
            self.device
                .read_block(block, &mut sector)
                .map_err(block_error_to_io)?;
            buffer[total..total + count].copy_from_slice(&sector[offset..offset + count]);
            self.position += count as u64;
            total += count;
        }
        Ok(total)
    }
}

impl<D: BlockDevice> Write for FatDisk<'_, D> {
    fn write(&mut self, buffer: &[u8]) -> core_io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut total = 0usize;
        while total < buffer.len() {
            if self.position >= self.length {
                return Err(block_error_to_io(BlockError::OutOfRange));
            }
            let block = (self.position / BLOCK_SIZE as u64) as u32;
            let offset = (self.position % BLOCK_SIZE as u64) as usize;
            let count = core::cmp::min(buffer.len() - total, BLOCK_SIZE - offset);
            let mut sector = [0u8; BLOCK_SIZE];
            if offset != 0 || count != BLOCK_SIZE {
                self.device
                    .read_block(block, &mut sector)
                    .map_err(block_error_to_io)?;
            }
            sector[offset..offset + count].copy_from_slice(&buffer[total..total + count]);
            self.device
                .write_block(block, &sector)
                .map_err(block_error_to_io)?;
            self.position += count as u64;
            total += count;
        }
        Ok(total)
    }

    fn flush(&mut self) -> core_io::Result<()> {
        self.device.flush().map_err(block_error_to_io)
    }
}

impl<D: BlockDevice> Seek for FatDisk<'_, D> {
    fn seek(&mut self, position: SeekFrom) -> core_io::Result<u64> {
        let next = match position {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(offset) => i128::from(self.position) + i128::from(offset),
            SeekFrom::End(offset) => i128::from(self.length) + i128::from(offset),
        };
        if next < 0 || next > i128::from(u64::MAX) {
            return Err(IoError::new(
                ErrorKind::InvalidInput,
                "Seek to a negative offset",
            ));
        }
        self.position = next as u64;
        Ok(self.position)
    }
}

/// Formats an 11-byte FAT short name as `NAME.EXT` in a fixed stack buffer.
///
/// The no-alloc `fatfs` build exposes only the raw short name, so this keeps
/// listing allocation-free. Non-printable or non-ASCII OEM bytes are shown as
/// `?`; long file names are not stored in the no-alloc configuration.
fn format_short_name<'a>(raw: &[u8], buffer: &'a mut [u8; 12]) -> &'a str {
    let len = core::cmp::min(raw.len(), buffer.len());
    for (index, &byte) in raw[..len].iter().enumerate() {
        buffer[index] = if (0x20..0x7F).contains(&byte) {
            byte
        } else {
            b'?'
        };
    }
    // Every byte written above is printable ASCII.
    core::str::from_utf8(&buffer[..len]).unwrap_or("?")
}

fn clean_path(path: &str) -> Result<&str, StorageError> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() || trimmed.len() > 255 {
        return Err(StorageError::InvalidName);
    }
    for component in trimmed.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || !is_short_name(component)
        {
            return Err(StorageError::InvalidName);
        }
    }
    Ok(trimmed)
}

/// Returns whether `name` is a FAT 8.3 name. Long names are not stored in the
/// no-alloc configuration, so they are rejected instead of being shortened.
fn is_short_name(name: &str) -> bool {
    let (base, extension) = match name.split_once('.') {
        Some((base, extension)) if !extension.is_empty() => (base, extension),
        Some(_) => return false,
        None => (name, ""),
    };
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || b"!#$%&'()-@^_`{}~".contains(&byte);
    (1..=8).contains(&base.len())
        && extension.len() <= 3
        && base.bytes().all(valid)
        && extension.bytes().all(valid)
}

fn clean_dir_path(path: &str) -> Result<&str, StorageError> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        Ok("")
    } else {
        clean_path(trimmed)
    }
}

fn block_error_to_io(error: BlockError) -> IoError {
    let message = match error {
        BlockError::NotPresent => "media not present",
        BlockError::Ejected => "media ejected",
        BlockError::Io => "media I/O error",
        BlockError::OutOfRange => "block out of range",
        BlockError::ReadOnly => "media is read-only",
        BlockError::Unsupported => "unsupported media operation",
    };
    IoError::new(ErrorKind::Other, message)
}

fn map_block_error(error: BlockError) -> StorageError {
    match error {
        BlockError::NotPresent => StorageError::NoMedia,
        BlockError::Ejected => StorageError::Ejected,
        BlockError::OutOfRange => StorageError::Damaged,
        BlockError::Io | BlockError::ReadOnly | BlockError::Unsupported => StorageError::Io,
    }
}

fn map_io_error(error: &IoError) -> StorageError {
    match error.kind() {
        ErrorKind::NotFound => StorageError::NotFound,
        ErrorKind::AlreadyExists => StorageError::AlreadyExists,
        ErrorKind::InvalidInput => StorageError::InvalidInput,
        ErrorKind::UnexpectedEof => StorageError::Damaged,
        ErrorKind::Other => map_io_message(error.message()),
    }
}

fn map_io_message(message: &str) -> StorageError {
    match message {
        "media not present" => StorageError::NoMedia,
        "media ejected" => StorageError::Ejected,
        "No space left on device" => StorageError::Full,
        "Directory not empty" => StorageError::NotEmpty,
        "Is a directory" => StorageError::IsDirectory,
        "Not a directory" => StorageError::NotDirectory,
        "File name contains unsupported characters"
        | "File name is empty"
        | "File name too long" => StorageError::InvalidName,
        "Seek to a negative offset" => StorageError::InvalidInput,
        "block out of range" => StorageError::Damaged,
        _ if message.starts_with("Invalid")
            || message.starts_with("invalid")
            || message.contains("BPB")
            || message.contains("FAT type")
            || message.contains("boot sector")
            || message.contains("root directory region") =>
        {
            StorageError::Damaged
        }
        _ => StorageError::Io,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const TEST_BLOCKS: usize = 128; // 64 KiB FAT12 volume.

    struct MemoryDisk {
        data: Vec<u8>,
        present: bool,
        open: bool,
        fail_after: Option<usize>,
        reads: usize,
        writes: usize,
    }

    impl MemoryDisk {
        fn new() -> Self {
            Self {
                data: std::vec![0u8; TEST_BLOCKS * BLOCK_SIZE],
                present: true,
                open: false,
                fail_after: None,
                reads: 0,
                writes: 0,
            }
        }

        fn failing_read(&mut self) -> bool {
            if let Some(limit) = self.fail_after {
                if self.reads >= limit {
                    return true;
                }
            }
            self.reads += 1;
            false
        }
    }

    impl BlockDevice for MemoryDisk {
        fn open(&mut self) -> Result<(), BlockError> {
            if !self.present {
                return Err(BlockError::NotPresent);
            }
            self.open = true;
            Ok(())
        }

        fn close(&mut self) -> Result<(), BlockError> {
            self.open = false;
            Ok(())
        }

        fn block_count(&mut self) -> Result<u32, BlockError> {
            if !self.open {
                return Err(BlockError::Ejected);
            }
            Ok((self.data.len() / BLOCK_SIZE) as u32)
        }

        fn read_block(
            &mut self,
            block: u32,
            buffer: &mut [u8; BLOCK_SIZE],
        ) -> Result<(), BlockError> {
            if !self.open {
                return Err(BlockError::Ejected);
            }
            if self.failing_read() {
                return Err(BlockError::Io);
            }
            let start = block as usize * BLOCK_SIZE;
            let Some(end) = start.checked_add(BLOCK_SIZE) else {
                return Err(BlockError::OutOfRange);
            };
            if end > self.data.len() {
                return Err(BlockError::OutOfRange);
            }
            buffer.copy_from_slice(&self.data[start..end]);
            Ok(())
        }

        fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), BlockError> {
            if !self.open {
                return Err(BlockError::Ejected);
            }
            let start = block as usize * BLOCK_SIZE;
            let Some(end) = start.checked_add(BLOCK_SIZE) else {
                return Err(BlockError::OutOfRange);
            };
            if end > self.data.len() {
                return Err(BlockError::OutOfRange);
            }
            self.data[start..end].copy_from_slice(data);
            self.writes += 1;
            Ok(())
        }
    }

    // `fatfs`'s no_std build uses `core_io` traits. The host test disk above
    // wraps a `std::io::Cursor` for formatting only, so provide the small
    // `core_io` adapter needed by `format_volume`.
    struct CoreCursor<'a> {
        cursor: std::io::Cursor<&'a mut [u8]>,
    }

    impl<'a> CoreCursor<'a> {
        fn new(data: &'a mut [u8]) -> Self {
            Self {
                cursor: std::io::Cursor::new(data),
            }
        }
    }

    impl core_io::Read for CoreCursor<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> core_io::Result<usize> {
            std::io::Read::read(&mut self.cursor, buffer).map_err(map_std_error)
        }
    }

    impl core_io::Write for CoreCursor<'_> {
        fn write(&mut self, buffer: &[u8]) -> core_io::Result<usize> {
            std::io::Write::write(&mut self.cursor, buffer).map_err(map_std_error)
        }

        fn flush(&mut self) -> core_io::Result<()> {
            Ok(())
        }
    }

    impl core_io::Seek for CoreCursor<'_> {
        fn seek(&mut self, position: SeekFrom) -> core_io::Result<u64> {
            let position = match position {
                SeekFrom::Start(offset) => std::io::SeekFrom::Start(offset),
                SeekFrom::Current(offset) => std::io::SeekFrom::Current(offset),
                SeekFrom::End(offset) => std::io::SeekFrom::End(offset),
            };
            std::io::Seek::seek(&mut self.cursor, position).map_err(map_std_error)
        }
    }

    fn map_std_error(error: std::io::Error) -> IoError {
        let kind = match error.kind() {
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            std::io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
            std::io::ErrorKind::InvalidInput => ErrorKind::InvalidInput,
            std::io::ErrorKind::UnexpectedEof => ErrorKind::UnexpectedEof,
            _ => ErrorKind::Other,
        };
        IoError::new(kind, "host test I/O error")
    }

    fn formatted_disk() -> MemoryDisk {
        let mut disk = MemoryDisk::new();
        let mut cursor = CoreCursor::new(&mut disk.data);
        fatfs::format_volume(
            &mut cursor,
            fatfs::FormatVolumeOptions::new()
                .bytes_per_cluster(512)
                .fat_type(fatfs::FatType::Fat12),
        )
        .expect("format test volume");
        disk
    }

    fn mounted() -> Storage<MemoryDisk> {
        let mut storage = Storage::new(formatted_disk());
        storage.insert().expect("insert formatted image");
        storage
    }

    #[test]
    fn missing_media_reports_no_media_without_panicking() {
        let mut disk = formatted_disk();
        disk.present = false;
        let mut storage = Storage::new(disk);
        assert_eq!(storage.insert(), Err(StorageError::NoMedia));
        assert_eq!(storage.state(), MediaState::Ejected);
        assert_eq!(storage.list("", |_, _, _| {}), Err(StorageError::Ejected));
        assert_eq!(storage.write("a.txt", b"x"), Err(StorageError::Ejected));
    }

    #[test]
    fn ejected_media_rejects_operations_until_inserted_again() {
        let mut storage = mounted();
        storage.write("hello.txt", b"hello").expect("write");
        storage.eject().expect("eject");
        assert_eq!(storage.state(), MediaState::Ejected);
        assert_eq!(storage.eject(), Err(StorageError::NotMounted));
        assert_eq!(storage.list("", |_, _, _| {}), Err(StorageError::Ejected));
        assert_eq!(
            storage.read("hello.txt", |_| {}),
            Err(StorageError::Ejected)
        );
        assert_eq!(storage.remove("hello.txt"), Err(StorageError::Ejected));
        assert_eq!(storage.mkdir("dir"), Err(StorageError::Ejected));
        storage.insert().expect("reinsert");
        assert_eq!(storage.list("", |_, _, _| {}), Ok(1));
    }

    #[test]
    fn damaged_media_is_rejected_on_insert_and_operations() {
        let mut corrupt = MemoryDisk::new();
        corrupt.data.fill(0xA5);
        let mut storage = Storage::new(corrupt);
        assert_eq!(storage.insert(), Err(StorageError::Damaged));
        assert_eq!(storage.state(), MediaState::Ejected);

        let mut tiny = MemoryDisk::new();
        tiny.data.truncate(BLOCK_SIZE / 2);
        let mut storage = Storage::new(tiny);
        assert_eq!(storage.insert(), Err(StorageError::Damaged));

        let mut truncated = formatted_disk();
        truncated.data.truncate(BLOCK_SIZE);
        let mut storage = Storage::new(truncated);
        assert_eq!(storage.insert(), Err(StorageError::Damaged));
    }

    #[test]
    fn damaged_directory_entries_do_not_panic() {
        let mut storage = Storage::new(formatted_disk());
        storage.insert().expect("insert");
        storage.write("ok.txt", b"data").expect("write");
        let mut disk = storage.device;

        // Corrupt the root directory area after the FAT and boot sector.
        // Locate the first root-directory block by scanning for the short
        // name entry of ok.txt and overwriting its first bytes and size.
        let mut offset = None;
        let (chunks, _) = disk.data.as_chunks::<BLOCK_SIZE>();
        for (index, chunk) in chunks.iter().enumerate() {
            if chunk.windows(11).any(|w| w == b"OK      TXT") {
                offset = Some(index * BLOCK_SIZE);
                break;
            }
        }
        let offset = offset.expect("root directory entry");
        disk.data[offset..offset + 32].fill(0xFF);
        disk.data[offset + 32..offset + 64].fill(0xFF);

        let mut storage = Storage::new(disk);
        // The boot sector is still intact, so mounting succeeds; listing or
        // accessing damaged entries must return an error rather than panic.
        let inserted = storage.insert();
        if inserted.is_ok() {
            let result = storage.list("", |_, _, _| {});
            assert!(result.is_err() || result == Ok(0));
        }
    }

    #[test]
    fn list_read_write_copy_remove_and_mkdir_round_trip() {
        let mut storage = mounted();
        assert_eq!(storage.list("", |_, _, _| {}), Ok(0));

        storage.mkdir("docs").expect("mkdir");
        assert_eq!(storage.mkdir("docs"), Err(StorageError::AlreadyExists));
        assert_eq!(storage.write("docs/a.txt", b"hello world"), Ok(11));

        let mut listed = Vec::new();
        storage
            .list("", |name, is_dir, len| {
                listed.push((name.to_string(), is_dir, len))
            })
            .expect("list root");
        assert_eq!(listed, std::vec![("DOCS".to_string(), true, 0)]);

        let mut contents = Vec::new();
        assert_eq!(
            storage.read("docs/a.txt", |chunk| contents.extend_from_slice(chunk)),
            Ok(11)
        );
        assert_eq!(contents, b"hello world");

        assert_eq!(storage.copy("docs/a.txt", "docs/b.txt"), Ok(11));
        let mut copied = Vec::new();
        storage
            .read("docs/b.txt", |chunk| copied.extend_from_slice(chunk))
            .expect("read copy");
        assert_eq!(copied, b"hello world");

        assert_eq!(storage.write("docs/a.txt", b"replaced"), Ok(8));
        let mut replaced = Vec::new();
        storage
            .read("docs/a.txt", |chunk| replaced.extend_from_slice(chunk))
            .expect("read replaced");
        assert_eq!(replaced, b"replaced");

        assert_eq!(storage.remove("docs"), Err(StorageError::NotEmpty));
        storage.remove("docs/a.txt").expect("remove a");
        storage.remove("docs/b.txt").expect("remove b");
        storage.remove("docs").expect("remove empty dir");
        assert_eq!(storage.list("", |_, _, _| {}), Ok(0));
    }

    #[test]
    fn invalid_paths_and_missing_entries_are_errors() {
        let mut storage = mounted();
        assert_eq!(
            storage.list("nope", |_, _, _| {}),
            Err(StorageError::NotFound)
        );
        assert_eq!(
            storage.read("nope.txt", |_| {}),
            Err(StorageError::NotFound)
        );
        assert_eq!(storage.remove("nope.txt"), Err(StorageError::NotFound));
        assert_eq!(
            storage.write("../bad", b"x"),
            Err(StorageError::InvalidName)
        );
        assert_eq!(storage.write("a//b", b"x"), Err(StorageError::InvalidName));
        assert_eq!(storage.write("", b"x"), Err(StorageError::InvalidName));
        assert_eq!(storage.copy("a", "a"), Err(StorageError::InvalidInput));
    }

    #[test]
    fn names_outside_8_3_are_rejected() {
        let mut storage = mounted();
        for name in [
            "averylongname.txt",
            "a.text",
            "two.dots.txt",
            "has space",
            "dot.",
            ".hidden",
        ] {
            assert_eq!(
                storage.write(name, b"x"),
                Err(StorageError::InvalidName),
                "{name}"
            );
        }
        assert_eq!(storage.write("ABCDEFGH.TXT", b"x"), Ok(1));
        assert_eq!(storage.list("", |_, _, _| {}), Ok(1));
    }

    #[test]
    fn full_media_reports_full_without_panicking() {
        let mut storage = mounted();
        let payload = std::vec![0x5Au8; 70 * 1024];
        assert_eq!(storage.write("big.bin", &payload), Err(StorageError::Full));
        // The failed write must not leave a broken entry behind.
        assert_eq!(storage.list("", |_, _, _| {}), Ok(0));
        // The filesystem remains usable after a full-volume failure.
        assert_eq!(storage.write("small.txt", b"ok"), Ok(2));
        let mut data = Vec::new();
        storage
            .read("small.txt", |chunk| data.extend_from_slice(chunk))
            .expect("read small");
        assert_eq!(data, b"ok");
    }

    #[test]
    fn device_io_failure_is_reported() {
        let mut storage = mounted();
        storage.write("keep.txt", b"data").expect("write");
        storage.eject().expect("eject");
        storage.insert().expect("reinsert");

        // Fail reads after the mount probe has already consumed some reads.
        if let Some(device) = storage_device_mut(&mut storage) {
            device.fail_after = Some(device.reads + 1);
        }
        let result = storage.read("keep.txt", |_| {});
        assert_eq!(result, Err(StorageError::Io));
    }

    fn storage_device_mut(storage: &mut Storage<MemoryDisk>) -> Option<&mut MemoryDisk> {
        // Test helper: the device is private to the storage module, so tests
        // in this module can access it directly.
        Some(&mut storage.device)
    }

    #[test]
    fn stats_report_capacity_and_free_space() {
        let mut storage = mounted();
        let before = storage.stats().expect("stats");
        assert_eq!(before.cluster_size, 512);
        assert!(before.total_bytes > 0);
        assert!(before.free_bytes <= before.total_bytes);
        storage.write("data.bin", &[0u8; 2048]).expect("write");
        let after = storage.stats().expect("stats after write");
        assert!(after.free_bytes < before.free_bytes);
    }
}
