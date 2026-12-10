//! Flushing written files and directory entries to stable storage.
//!
//! On macOS, `File::sync_all` issues `F_FULLFSYNC`, which also drains the
//! drive's write cache and serializes every process writing to that device.
//! Test builds (the `test-support` feature) use plain `fsync(2)` instead: the
//! call still runs and can still fail, but concurrent tests no longer queue
//! behind each other's cache flushes. Tests cannot observe power-loss
//! durability, so coverage is unchanged. Other platforms always use
//! `File::sync_all`.
use std::fs::File;
use std::io;
use std::path::Path;

/// Flushes `file`'s data and metadata to stable storage.
pub fn sync(file: &File) -> io::Result<()> {
    #[cfg(all(target_os = "macos", feature = "test-support"))]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: `file` owns a valid open descriptor for this call.
        if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(all(target_os = "macos", feature = "test-support")))]
    file.sync_all()
}

/// Flushes the directory at `path`, making entries created, renamed or removed
/// in it durable.
pub fn sync_dir(path: &Path) -> io::Result<()> {
    sync(&File::open(path)?)
}
