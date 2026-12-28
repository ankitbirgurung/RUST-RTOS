//! Creates a blank FAT image for the NANO-RX simulated USB stick.
//!
//! QEMU has no USB controller, so the `usb-storage` firmware exposes one fixed
//! host file, `nano-rx-usb.img`, through semihosting. This tool creates that
//! image on the host with the same no-heap `fatfs` crate the firmware uses.

use std::fs::{File, OpenOptions};
use std::io::{Read as StdRead, Seek as StdSeek, Write as StdWrite};
use std::path::Path;

use core_io::{Error as IoError, ErrorKind, Read, Seek, SeekFrom, Write};

/// Default image size in KiB.
pub const DEFAULT_SIZE_KIB: u64 = 1024;
/// Smallest accepted image size in KiB.
pub const MIN_SIZE_KIB: u64 = 64;
/// Largest accepted image size in KiB.
pub const MAX_SIZE_KIB: u64 = 1024 * 1024;

/// Minimal host-file adapter implementing the no_std `core_io` traits.
struct HostDisk {
    file: File,
}

impl HostDisk {
    fn open(path: &Path, size_bytes: u64) -> Result<Self, String> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        file.set_len(size_bytes)
            .map_err(|error| format!("cannot size {}: {error}", path.display()))?;
        Ok(Self { file })
    }

    fn sync(&mut self) -> Result<(), String> {
        self.file
            .sync_all()
            .map_err(|error| format!("cannot sync image: {error}"))
    }
}

fn map_error(error: std::io::Error) -> IoError {
    let kind = match error.kind() {
        std::io::ErrorKind::NotFound => ErrorKind::NotFound,
        std::io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
        std::io::ErrorKind::InvalidInput => ErrorKind::InvalidInput,
        std::io::ErrorKind::UnexpectedEof => ErrorKind::UnexpectedEof,
        _ => ErrorKind::Other,
    };
    IoError::new(kind, "host image I/O error")
}

impl Read for HostDisk {
    fn read(&mut self, buffer: &mut [u8]) -> core_io::Result<usize> {
        StdRead::read(&mut self.file, buffer).map_err(map_error)
    }
}

impl Write for HostDisk {
    fn write(&mut self, buffer: &[u8]) -> core_io::Result<usize> {
        StdWrite::write(&mut self.file, buffer).map_err(map_error)
    }

    fn flush(&mut self) -> core_io::Result<()> {
        StdWrite::flush(&mut self.file).map_err(map_error)
    }
}

impl Seek for HostDisk {
    fn seek(&mut self, position: SeekFrom) -> core_io::Result<u64> {
        let position = match position {
            SeekFrom::Start(offset) => std::io::SeekFrom::Start(offset),
            SeekFrom::Current(offset) => std::io::SeekFrom::Current(offset),
            SeekFrom::End(offset) => std::io::SeekFrom::End(offset),
        };
        StdSeek::seek(&mut self.file, position).map_err(map_error)
    }
}

/// Parses a size argument in KiB and enforces the supported range.
pub fn parse_size_kib(value: &str) -> Result<u64, String> {
    let size = value
        .parse::<u64>()
        .map_err(|_| format!("invalid size in KiB: '{value}'"))?;
    if !(MIN_SIZE_KIB..=MAX_SIZE_KIB).contains(&size) {
        return Err(format!(
            "size must be between {MIN_SIZE_KIB} and {MAX_SIZE_KIB} KiB"
        ));
    }
    Ok(size)
}

/// Creates (or replaces) a blank FAT image at `path` and returns its size in
/// bytes. The image uses 512-byte clusters and the FAT type chosen by `fatfs`
/// for the requested capacity.
pub fn create_image(path: &Path, size_kib: u64) -> Result<u64, String> {
    if !(MIN_SIZE_KIB..=MAX_SIZE_KIB).contains(&size_kib) {
        return Err(format!(
            "size must be between {MIN_SIZE_KIB} and {MAX_SIZE_KIB} KiB"
        ));
    }
    let size_bytes = size_kib
        .checked_mul(1024)
        .ok_or_else(|| "image size overflow".to_string())?;
    let mut disk = HostDisk::open(path, size_bytes)?;
    let options = fatfs::FormatVolumeOptions::new().bytes_per_cluster(512);
    fatfs::format_volume(&mut disk, options).map_err(|error| {
        format!(
            "cannot format {} ({}): {error}",
            path.display(),
            error.kind() as u8
        )
    })?;
    disk.sync()?;
    Ok(size_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_image_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "nano-rx-usb-image-{}-{name}.img",
            std::process::id()
        ))
    }

    #[test]
    fn parses_size_limits() {
        assert_eq!(parse_size_kib("64"), Ok(64));
        assert_eq!(parse_size_kib("1024"), Ok(1024));
        assert!(parse_size_kib("63").is_err());
        assert!(parse_size_kib("0").is_err());
        assert!(parse_size_kib("nope").is_err());
    }

    #[test]
    fn creates_a_mountable_fat_image() {
        let path = temp_image_path("create");
        let _ = std::fs::remove_file(&path);
        let size = create_image(&path, 128).expect("create image");
        assert_eq!(size, 128 * 1024);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), size);

        // Mount with the same no_std FAT crate used by the firmware.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut disk = HostDisk { file };
        let fs = fatfs::FileSystem::new(&mut disk, fatfs::FsOptions::new()).expect("mount image");
        let root = fs.root_dir();
        assert_eq!(root.iter().count(), 0);
        drop(root);
        fs.unmount().expect("unmount");
        drop(disk);
        let _ = std::fs::remove_file(&path);
    }
}
