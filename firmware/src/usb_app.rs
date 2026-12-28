//! USB-storage product task and client API.
//!
//! The optional `usb-storage` feature owns a dedicated low-priority task that
//! is the only code allowed to run FAT filesystem operations. Shell commands
//! submit fixed-size requests through the static request/response buffers and
//! wait on kernel events; file work therefore never runs in the robot control
//! task or in interrupt handlers.
//!
//! The `Storage` value itself is a local on the storage task's stack, so no
//! other task or interrupt handler can reach the filesystem object. Client
//! calls reject interrupt context and only publish a request; the request
//! buffer is protected by the client mutex and the response is published only
//! after the storage task finishes the operation.
//!
//! On QEMU the block device is [`mps2_an386::usb_disk::SemihostingDisk`], which
//! reads and writes the single fixed host image `nano-rx-usb.img` through ARM
//! semihosting. Real USB hardware is not implemented.

use core::cell::UnsafeCell;
use core::str;

use cortex_m_arch::preempt;
use kernel::storage::{MediaState, Storage, StorageError};
use mps2_an386::usb_disk::SemihostingDisk;

/// Maximum length of a path in one request.
pub const MAX_PATH_BYTES: usize = 48;
/// Maximum inline payload for a `write` request.
pub const MAX_WRITE_BYTES: usize = 64;
/// Maximum directory entries copied into one list response.
pub const MAX_LIST_ENTRIES: usize = 16;
/// Size of one streamed read chunk.
pub const READ_CHUNK_BYTES: usize = 256;

const REQUEST_BIT: u32 = 1 << 0;
const RESPONSE_READY_BIT: u32 = 1 << 0;
const RESPONSE_DONE_BIT: u32 = 1 << 1;
const READ_ACK_BIT: u32 = 1 << 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestKind {
    Insert,
    Eject,
    Status,
    List,
    Read,
    Write,
    Copy,
    Remove,
    Mkdir,
}

#[derive(Clone, Copy)]
struct Request {
    kind: RequestKind,
    path: [u8; MAX_PATH_BYTES],
    path_len: u8,
    path2: [u8; MAX_PATH_BYTES],
    path2_len: u8,
    data: [u8; MAX_WRITE_BYTES],
    data_len: u8,
}

impl Request {
    const fn new() -> Self {
        Self {
            // Keep the default request all-zero so the static buffer lives in
            // `.bss` instead of `.data`.
            kind: RequestKind::Insert,
            path: [0; MAX_PATH_BYTES],
            path_len: 0,
            path2: [0; MAX_PATH_BYTES],
            path2_len: 0,
            data: [0; MAX_WRITE_BYTES],
            data_len: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct ListEntry {
    name: [u8; 12],
    name_len: u8,
    is_dir: bool,
    size: u64,
}

impl ListEntry {
    const EMPTY: Self = Self {
        name: [0; 12],
        name_len: 0,
        is_dir: false,
        size: 0,
    };
}

struct Response {
    /// Zero on success; otherwise a [`StorageError::code`] value.
    error: u8,
    mounted: bool,
    bytes: u64,
    cluster_size: u32,
    total_bytes: u64,
    free_bytes: u64,
    list_total: usize,
    list_stored: usize,
    list_entries: [ListEntry; MAX_LIST_ENTRIES],
    read_len: usize,
    read_data: [u8; READ_CHUNK_BYTES],
}

impl Response {
    const fn new() -> Self {
        Self {
            error: 0,
            mounted: false,
            bytes: 0,
            cluster_size: 0,
            total_bytes: 0,
            free_bytes: 0,
            list_total: 0,
            list_stored: 0,
            list_entries: [ListEntry::EMPTY; MAX_LIST_ENTRIES],
            read_len: 0,
            read_data: [0; READ_CHUNK_BYTES],
        }
    }
}

/// Wrapper that lets the request/response buffers live in a `static`.
struct Shared<T>(UnsafeCell<T>);

// SAFETY: access is serialized by the request/response event handshake and
// the client mutex; see the comments on each access below.
unsafe impl<T> Sync for Shared<T> {}

static USB_REQUEST: Shared<Request> = Shared(UnsafeCell::new(Request::new()));
static USB_RESPONSE: Shared<Response> = Shared(UnsafeCell::new(Response::new()));

static USB_CLIENT_LOCK: preempt::Mutex = preempt::Mutex::new();
static REQUEST_EVENT: preempt::Event = preempt::Event::new();
static RESPONSE_EVENT: preempt::Event = preempt::Event::new();
static READ_ACK_EVENT: preempt::Event = preempt::Event::new();

/// Summary returned by [`status`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbStatus {
    /// Whether media is inserted and mounted.
    pub mounted: bool,
    /// FAT cluster size in bytes when mounted.
    pub cluster_size: u32,
    /// Total volume capacity in bytes when mounted.
    pub total_bytes: u64,
    /// Free volume capacity in bytes when mounted.
    pub free_bytes: u64,
}

/// Summary returned by [`list`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListReport {
    /// Total number of entries in the directory.
    pub total: usize,
    /// Number of entries copied into the response and passed to the visitor.
    pub listed: usize,
}

fn path_str(bytes: &[u8], len: u8) -> Result<&str, StorageError> {
    let end = usize::from(len);
    if end > bytes.len() {
        return Err(StorageError::InvalidName);
    }
    str::from_utf8(&bytes[..end]).map_err(|_| StorageError::InvalidName)
}

fn copy_path(destination: &mut [u8; MAX_PATH_BYTES], source: &str) -> Result<u8, StorageError> {
    let bytes = source.as_bytes();
    if bytes.len() > destination.len() {
        return Err(StorageError::InvalidName);
    }
    destination[..bytes.len()].copy_from_slice(bytes);
    Ok(bytes.len() as u8)
}

fn prepare_request(
    kind: RequestKind,
    path: &str,
    path2: &str,
    data: &[u8],
) -> Result<(), StorageError> {
    if data.len() > MAX_WRITE_BYTES {
        return Err(StorageError::InvalidInput);
    }
    // SAFETY: the client mutex is held for the whole transaction, so only
    // this task writes the request buffer. The storage task reads it only
    // after REQUEST_EVENT is set and the client waits for the response before
    // releasing the mutex or writing the buffer again.
    let request = unsafe { &mut *USB_REQUEST.0.get() };
    *request = Request::new();
    request.kind = kind;
    request.path_len = copy_path(&mut request.path, path)?;
    request.path2_len = copy_path(&mut request.path2, path2)?;
    request.data_len = data.len() as u8;
    request.data[..data.len()].copy_from_slice(data);
    let _ = REQUEST_EVENT.set(REQUEST_BIT);
    Ok(())
}

fn wait_response_ready() -> Result<(), StorageError> {
    RESPONSE_EVENT
        .wait(RESPONSE_READY_BIT, preempt::EventWaitMode::Any)
        .map_err(|_| StorageError::Io)?;
    let _ = RESPONSE_EVENT.clear(RESPONSE_READY_BIT);
    Ok(())
}

fn with_client<R>(operation: impl FnOnce() -> Result<R, StorageError>) -> Result<R, StorageError> {
    // File work is task-context only: never touch the request/response
    // buffers from an interrupt handler. The mutex below also rejects
    // interrupt context; this check makes the rule explicit.
    if preempt::in_interrupt() || USB_CLIENT_LOCK.lock().is_err() {
        return Err(StorageError::Io);
    }
    let result = operation();
    let _ = USB_CLIENT_LOCK.unlock();
    result
}

/// Inserts the simulated stick and mounts its FAT filesystem.
pub fn insert() -> Result<(), StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Insert, "", "", &[])?;
        wait_response_ready()?;
        // SAFETY: the storage task has published the response and cannot
        // modify it until the next request, which this client lock prevents.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(()),
            Some(error) => Err(error),
        }
    })
}

/// Ejects the simulated stick.
pub fn eject() -> Result<(), StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Eject, "", "", &[])?;
        wait_response_ready()?;
        // SAFETY: as in `insert`.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(()),
            Some(error) => Err(error),
        }
    })
}

/// Returns media and capacity status.
pub fn status() -> Result<UsbStatus, StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Status, "", "", &[])?;
        wait_response_ready()?;
        // SAFETY: as in `insert`.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(UsbStatus {
                mounted: response.mounted,
                cluster_size: response.cluster_size,
                total_bytes: response.total_bytes,
                free_bytes: response.free_bytes,
            }),
            Some(error) => Err(error),
        }
    })
}

/// Lists a directory, invoking `visitor(name, is_dir, size)` for each entry
/// stored in the fixed response snapshot.
pub fn list(
    path: &str,
    mut visitor: impl FnMut(&str, bool, u64),
) -> Result<ListReport, StorageError> {
    with_client(|| {
        prepare_request(RequestKind::List, path, "", &[])?;
        wait_response_ready()?;
        // SAFETY: as in `insert`; the response remains valid until the mutex
        // is released and the next request is submitted.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        if let Some(error) = StorageError::from_code(response.error) {
            return Err(error);
        }
        let stored = response.list_stored.min(MAX_LIST_ENTRIES);
        for entry in &response.list_entries[..stored] {
            let len = usize::from(entry.name_len).min(entry.name.len());
            let name = str::from_utf8(&entry.name[..len]).unwrap_or("?");
            visitor(name, entry.is_dir, entry.size);
        }
        Ok(ListReport {
            total: response.list_total,
            listed: stored,
        })
    })
}

/// Streams a file, invoking `visitor` for each chunk, and returns bytes read.
pub fn read(path: &str, mut visitor: impl FnMut(&[u8])) -> Result<u64, StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Read, path, "", &[])?;
        loop {
            let bits = RESPONSE_EVENT
                .wait(
                    RESPONSE_READY_BIT | RESPONSE_DONE_BIT,
                    preempt::EventWaitMode::Any,
                )
                .map_err(|_| StorageError::Io)?;
            if bits & RESPONSE_READY_BIT != 0 {
                let _ = RESPONSE_EVENT.clear(RESPONSE_READY_BIT);
                // SAFETY: the storage task is blocked waiting for the ACK
                // event, so the response buffer cannot change while this
                // chunk is copied and passed to the visitor.
                let response = unsafe { &*USB_RESPONSE.0.get() };
                let len = response.read_len.min(READ_CHUNK_BYTES);
                visitor(&response.read_data[..len]);
                let _ = READ_ACK_EVENT.set(READ_ACK_BIT);
                continue;
            }
            if bits & RESPONSE_DONE_BIT != 0 {
                let _ = RESPONSE_EVENT.clear(RESPONSE_DONE_BIT);
                // SAFETY: as in `insert`; the read operation is complete.
                let response = unsafe { &*USB_RESPONSE.0.get() };
                return match StorageError::from_code(response.error) {
                    None => Ok(response.bytes),
                    Some(error) => Err(error),
                };
            }
        }
    })
}

/// Creates or replaces a file with `data`.
pub fn write(path: &str, data: &[u8]) -> Result<usize, StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Write, path, "", data)?;
        wait_response_ready()?;
        // SAFETY: as in `insert`.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(response.bytes as usize),
            Some(error) => Err(error),
        }
    })
}

/// Copies one file to another path.
pub fn copy(source: &str, destination: &str) -> Result<u64, StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Copy, source, destination, &[])?;
        wait_response_ready()?;
        // SAFETY: as in `insert`.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(response.bytes),
            Some(error) => Err(error),
        }
    })
}

/// Removes a file or an empty directory.
pub fn remove(path: &str) -> Result<(), StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Remove, path, "", &[])?;
        wait_response_ready()?;
        // SAFETY: as in `insert`.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(()),
            Some(error) => Err(error),
        }
    })
}

/// Creates a directory.
pub fn mkdir(path: &str) -> Result<(), StorageError> {
    with_client(|| {
        prepare_request(RequestKind::Mkdir, path, "", &[])?;
        wait_response_ready()?;
        // SAFETY: as in `insert`.
        let response = unsafe { &*USB_RESPONSE.0.get() };
        match StorageError::from_code(response.error) {
            None => Ok(()),
            Some(error) => Err(error),
        }
    })
}

fn handle_request(storage: &mut Storage<SemihostingDisk>, request: &Request) {
    // SAFETY: the storage task is the only writer of the response buffer. It
    // writes only while the client is waiting for READY/DONE, and the client
    // never writes the buffer.
    let response = unsafe { &mut *USB_RESPONSE.0.get() };
    *response = Response::new();
    let path = path_str(&request.path, request.path_len);
    let path2 = path_str(&request.path2, request.path2_len);

    match request.kind {
        RequestKind::Insert => {
            if let Err(error) = storage.insert() {
                response.error = error.code();
            }
            response.mounted = storage.is_mounted();
        }
        RequestKind::Eject => {
            if let Err(error) = storage.eject() {
                response.error = error.code();
            }
            response.mounted = storage.is_mounted();
        }
        RequestKind::Status => {
            response.mounted = storage.state() == MediaState::Mounted;
            if response.mounted {
                match storage.stats() {
                    Ok(stats) => {
                        response.cluster_size = stats.cluster_size;
                        response.total_bytes = stats.total_bytes;
                        response.free_bytes = stats.free_bytes;
                    }
                    Err(error) => response.error = error.code(),
                }
            }
        }
        RequestKind::List => match path {
            Ok(path) => {
                let mut total = 0usize;
                let result = storage.list(path, |name, is_dir, size| {
                    if response.list_stored < MAX_LIST_ENTRIES {
                        let bytes = name.as_bytes();
                        let len = bytes.len().min(12);
                        response.list_entries[response.list_stored] = ListEntry {
                            name: [0; 12],
                            name_len: len as u8,
                            is_dir,
                            size,
                        };
                        response.list_entries[response.list_stored].name[..len]
                            .copy_from_slice(&bytes[..len]);
                        response.list_stored += 1;
                    }
                    total += 1;
                });
                if let Err(error) = result {
                    response.error = error.code();
                }
                response.list_total = total;
            }
            Err(error) => response.error = error.code(),
        },
        RequestKind::Read => {
            let mut sent = 0u64;
            let result = match path {
                Ok(path) => storage.read(path, |chunk| {
                    let len = chunk.len().min(READ_CHUNK_BYTES);
                    response.read_data[..len].copy_from_slice(&chunk[..len]);
                    response.read_len = len;
                    sent += len as u64;
                    let _ = RESPONSE_EVENT.set(RESPONSE_READY_BIT);
                    if READ_ACK_EVENT
                        .wait(READ_ACK_BIT, preempt::EventWaitMode::Any)
                        .is_ok()
                    {
                        let _ = READ_ACK_EVENT.clear(READ_ACK_BIT);
                    }
                }),
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                response.error = error.code();
            }
            response.bytes = sent;
            response.read_len = 0;
            let _ = RESPONSE_EVENT.set(RESPONSE_DONE_BIT);
            return;
        }
        RequestKind::Write => match path {
            Ok(path) => {
                let len = usize::from(request.data_len).min(MAX_WRITE_BYTES);
                let result = storage.write(path, &request.data[..len]);
                match result {
                    Ok(bytes) => response.bytes = bytes as u64,
                    Err(error) => response.error = error.code(),
                }
            }
            Err(error) => response.error = error.code(),
        },
        RequestKind::Copy => match (path, path2) {
            (Ok(source), Ok(destination)) => match storage.copy(source, destination) {
                Ok(bytes) => response.bytes = bytes,
                Err(error) => response.error = error.code(),
            },
            (Err(error), _) | (_, Err(error)) => response.error = error.code(),
        },
        RequestKind::Remove => match path {
            Ok(path) => {
                if let Err(error) = storage.remove(path) {
                    response.error = error.code();
                }
            }
            Err(error) => response.error = error.code(),
        },
        RequestKind::Mkdir => match path {
            Ok(path) => {
                if let Err(error) = storage.mkdir(path) {
                    response.error = error.code();
                }
            }
            Err(error) => response.error = error.code(),
        },
    }

    let _ = RESPONSE_EVENT.set(RESPONSE_READY_BIT);
}

/// Storage task: the only context that performs file I/O.
///
/// The `Storage` object lives on this task's stack, so filesystem state cannot
/// be reached from the robot control task or an interrupt handler. Other tasks
/// only exchange fixed-size requests and responses through the event
/// handshake.
pub extern "C" fn usb_storage_task(_arg: u32) -> ! {
    let mut storage = Storage::new(SemihostingDisk::new());
    loop {
        if REQUEST_EVENT
            .wait(REQUEST_BIT, preempt::EventWaitMode::Any)
            .is_err()
        {
            continue;
        }
        let _ = REQUEST_EVENT.clear(REQUEST_BIT);
        // SAFETY: the client wrote the request before setting REQUEST_EVENT
        // and waits for the response before reusing the buffer.
        let request = unsafe { &*USB_REQUEST.0.get() };
        handle_request(&mut storage, request);
    }
}
