//! End-to-end file tests for the `usb-storage` layer.
//!
//! Each test creates a real FAT image with the host `usb-image` tool, loads
//! it into an in-memory block device, and exercises the kernel [`Storage`]
//! API. The same code paths are used by the QEMU semihosting backend, which
//! cannot be executed in this environment.

use std::sync::atomic::{AtomicU64, Ordering};

use kernel::storage::{BlockDevice, BlockError, MediaState, Storage, StorageError, BLOCK_SIZE};
use usb_image::create_image;

static NEXT_IMAGE: AtomicU64 = AtomicU64::new(0);

struct ImageDisk {
    data: Vec<u8>,
    present: bool,
    open: bool,
    read_only: bool,
    writes: usize,
}

impl ImageDisk {
    fn new(size_kib: u64) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nano-rx-storage-test-{}-{}-{size_kib}.img",
            std::process::id(),
            NEXT_IMAGE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        create_image(&path, size_kib).expect("create FAT image");
        let data = std::fs::read(&path).expect("read FAT image");
        let _ = std::fs::remove_file(&path);
        Self {
            data,
            present: true,
            open: false,
            read_only: false,
            writes: 0,
        }
    }
}

impl BlockDevice for ImageDisk {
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

    fn read_block(&mut self, block: u32, buffer: &mut [u8; BLOCK_SIZE]) -> Result<(), BlockError> {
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
        buffer.copy_from_slice(&self.data[start..end]);
        Ok(())
    }

    fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), BlockError> {
        if !self.open {
            return Err(BlockError::Ejected);
        }
        if self.read_only {
            return Err(BlockError::ReadOnly);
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

fn mounted(size_kib: u64) -> Storage<ImageDisk> {
    let mut storage = Storage::new(ImageDisk::new(size_kib));
    assert_eq!(storage.state(), MediaState::Ejected);
    storage.insert().expect("insert image");
    assert_eq!(storage.state(), MediaState::Mounted);
    storage
}

fn read_all(storage: &mut Storage<ImageDisk>, path: &str) -> Result<Vec<u8>, StorageError> {
    let mut contents = Vec::new();
    storage.read(path, |chunk| contents.extend_from_slice(chunk))?;
    Ok(contents)
}

#[test]
fn files_round_trip_through_a_created_image() {
    let mut storage = mounted(256);
    assert_eq!(storage.list("", |_, _, _| {}), Ok(0));

    storage.mkdir("docs").expect("mkdir");
    assert_eq!(storage.mkdir("docs"), Err(StorageError::AlreadyExists));
    assert_eq!(storage.write("docs/hello.txt", b"hello world"), Ok(11));

    let mut listed = Vec::new();
    storage
        .list("docs", |name, is_dir, size| {
            listed.push((name.to_string(), is_dir, size));
        })
        .expect("list docs");
    assert_eq!(listed, vec![("HELLO.TXT".to_string(), false, 11)]);

    assert_eq!(
        read_all(&mut storage, "docs/hello.txt").unwrap(),
        b"hello world"
    );

    // Larger than one 256-byte streaming chunk to exercise chunked reads.
    let payload: Vec<u8> = (0..700u32).map(|value| (value % 251) as u8).collect();
    assert_eq!(storage.write("docs/data.bin", &payload), Ok(payload.len()));
    assert_eq!(read_all(&mut storage, "docs/data.bin").unwrap(), payload);

    assert_eq!(storage.copy("docs/data.bin", "docs/copy.bin"), Ok(700));
    assert_eq!(read_all(&mut storage, "docs/copy.bin").unwrap(), payload);

    assert_eq!(storage.remove("docs"), Err(StorageError::NotEmpty));
    storage.remove("docs/hello.txt").expect("remove hello");
    storage.remove("docs/data.bin").expect("remove data");
    storage.remove("docs/copy.bin").expect("remove copy");
    storage.remove("docs").expect("remove empty directory");
    assert_eq!(storage.list("", |_, _, _| {}), Ok(0));

    // Writes persist across an eject/insert cycle of the same media.
    storage
        .write("persist.txt", b"saved")
        .expect("write persist");
    storage.eject().expect("eject");
    assert_eq!(storage.state(), MediaState::Ejected);
    assert_eq!(
        read_all(&mut storage, "persist.txt"),
        Err(StorageError::Ejected)
    );
    storage.insert().expect("reinsert");
    assert_eq!(read_all(&mut storage, "persist.txt").unwrap(), b"saved");
    let stats = storage.stats().expect("stats");
    assert!(stats.total_bytes > 200 * 1024);
    assert!(stats.free_bytes < stats.total_bytes);
}

#[test]
fn missing_ejected_full_and_damaged_media_are_errors_not_panics() {
    // Missing media: the fixed image cannot be opened.
    let mut disk = ImageDisk::new(128);
    disk.present = false;
    let mut storage = Storage::new(disk);
    assert_eq!(storage.insert(), Err(StorageError::NoMedia));
    assert_eq!(storage.state(), MediaState::Ejected);
    assert_eq!(storage.list("", |_, _, _| {}), Err(StorageError::Ejected));
    assert_eq!(storage.write("a.txt", b"x"), Err(StorageError::Ejected));

    // Full media: a write larger than the 64 KiB volume fails cleanly.
    let mut storage = mounted(64);
    let payload = vec![0x5Au8; 70 * 1024];
    assert_eq!(storage.write("big.bin", &payload), Err(StorageError::Full));
    assert_eq!(storage.list("", |_, _, _| {}), Ok(0));
    assert_eq!(storage.write("small.txt", b"ok"), Ok(2));
    assert_eq!(read_all(&mut storage, "small.txt").unwrap(), b"ok");

    // Read-only media reports an I/O error rather than panicking.
    let mut disk = ImageDisk::new(128);
    disk.read_only = true;
    let mut storage = Storage::new(disk);
    storage.insert().expect("insert read-only media");
    assert_eq!(storage.write("x.txt", b"x"), Err(StorageError::Io));

    // Damaged boot sector (bad signature) is rejected on insert.
    let mut disk = ImageDisk::new(128);
    disk.data[510] = 0;
    disk.data[511] = 0;
    let mut storage = Storage::new(disk);
    assert_eq!(storage.insert(), Err(StorageError::Damaged));
    assert_eq!(storage.state(), MediaState::Ejected);

    // Truncated image: the boot sector declares more sectors than the file.
    let mut disk = ImageDisk::new(128);
    disk.data.truncate(BLOCK_SIZE);
    let mut storage = Storage::new(disk);
    assert_eq!(storage.insert(), Err(StorageError::Damaged));

    // Random garbage is damaged media, not a panic.
    let mut disk = ImageDisk::new(128);
    disk.data.fill(0xA5);
    let mut storage = Storage::new(disk);
    assert_eq!(storage.insert(), Err(StorageError::Damaged));
}

#[test]
fn invalid_paths_and_media_states_are_rejected() {
    let mut storage = mounted(128);
    assert_eq!(storage.eject(), Ok(()));
    assert_eq!(storage.eject(), Err(StorageError::NotMounted));
    assert_eq!(
        storage.read("missing.txt", |_| {}),
        Err(StorageError::Ejected)
    );

    storage.insert().expect("reinsert");
    assert_eq!(storage.insert(), Err(StorageError::AlreadyMounted));
    assert_eq!(
        storage.read("missing.txt", |_| {}),
        Err(StorageError::NotFound)
    );
    assert_eq!(storage.remove("missing.txt"), Err(StorageError::NotFound));
    assert_eq!(
        storage.list("missing", |_, _, _| {}),
        Err(StorageError::NotFound)
    );
    assert_eq!(
        storage.write("../bad", b"x"),
        Err(StorageError::InvalidName)
    );
    assert_eq!(storage.write("a//b", b"x"), Err(StorageError::InvalidName));
    assert_eq!(storage.write("", b"x"), Err(StorageError::InvalidName));
    assert_eq!(
        storage.copy("same.txt", "same.txt"),
        Err(StorageError::InvalidInput)
    );

    storage.mkdir("dir").expect("mkdir dir");
    assert_eq!(storage.read("dir", |_| {}), Err(StorageError::IsDirectory));
    assert_eq!(storage.list("dir", |_, _, _| {}), Ok(0));
    storage.write("dir/file.txt", b"x").expect("write file");
    assert_eq!(
        storage.list("dir/file.txt", |_, _, _| {}),
        Err(StorageError::NotDirectory)
    );
    assert_eq!(storage.write("dir", b"x"), Err(StorageError::IsDirectory));
}
