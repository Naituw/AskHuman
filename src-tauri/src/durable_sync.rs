//! Flushing a file, or a directory entry, to stable storage.

use std::fs::File;
use std::io;

/// Flushes everything written through `file` to stable storage, as `File::sync_all` does.
///
/// A test build on macOS settles for `fsync(2)`. There `File::sync_all` is `fcntl(F_FULLFSYNC)`, which makes the drive empty its
/// own cache as well: milliseconds a call, and the tests of the journals and state files make thousands of calls, which was most
/// of the time a whole run took. A test never pulls the plug, so the guarantee it would pay for is one it cannot observe; the call
/// still reaches the kernel and still reports an error the way the real one does.
#[cfg(all(test, target_os = "macos"))]
pub fn sync_all(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor belongs to `file`, which is borrowed for the whole call.
    if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Flushes everything written through `file` to stable storage.
#[cfg(not(all(test, target_os = "macos")))]
pub fn sync_all(file: &File) -> io::Result<()> {
    file.sync_all()
}
