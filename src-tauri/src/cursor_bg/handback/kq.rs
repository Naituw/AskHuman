//! A small kqueue wrapper: one blocking call that wakes for a process exit, for a file that
//! changed, or for a deadline. Nothing here polls.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

/// What woke [`Kqueue::wait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ready {
    /// The watched process exited.
    ProcessExited,
    /// A watched file was written to or grew.
    FileChanged,
    /// A watched file was deleted, renamed or revoked.
    FileGone,
}

pub(crate) struct Kqueue {
    fd: OwnedFd,
}

fn change(ident: usize, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident: ident as libc::uintptr_t,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}

impl Kqueue {
    pub(crate) fn new() -> io::Result<Self> {
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `kqueue` returned a fresh descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd })
    }

    fn register(&self, change: libc::kevent) -> io::Result<()> {
        let rc = unsafe {
            libc::kevent(
                self.fd.as_raw_fd(),
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Starts watching for the exit of `pid`. `Ok(false)` when the process is already gone, in which
    /// case no event will ever arrive.
    pub(crate) fn watch_exit(&self, pid: u32) -> io::Result<bool> {
        let request = change(
            pid as usize,
            libc::EVFILT_PROC,
            libc::EV_ADD | libc::EV_ONESHOT,
            libc::NOTE_EXIT,
        );
        match self.register(request) {
            Ok(()) => Ok(true),
            Err(err) if err.raw_os_error() == Some(libc::ESRCH) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Starts watching the open file `fd` for writes, growth and removal. The events are
    /// edge-triggered: one is reported when something changed since the last report, however much.
    pub(crate) fn watch_file(&self, fd: RawFd) -> io::Result<()> {
        self.register(change(
            fd as usize,
            libc::EVFILT_VNODE,
            libc::EV_ADD | libc::EV_CLEAR,
            libc::NOTE_WRITE
                | libc::NOTE_EXTEND
                | libc::NOTE_DELETE
                | libc::NOTE_RENAME
                | libc::NOTE_REVOKE,
        ))
    }

    /// Blocks until something happens or `timeout` passes (`None` waits for ever). An empty result
    /// means the timeout passed. A signal that interrupts the wait does not cut it short.
    pub(crate) fn wait(&self, timeout: Option<Duration>) -> io::Result<Vec<Ready>> {
        let deadline = timeout.map(|limit| Instant::now() + limit);
        loop {
            let mut buffer: [libc::kevent; 8] = unsafe { std::mem::zeroed() };
            let spec = deadline.map(|at| {
                let left = at.saturating_duration_since(Instant::now());
                libc::timespec {
                    tv_sec: left.as_secs() as libc::time_t,
                    tv_nsec: left.subsec_nanos() as libc::c_long,
                }
            });
            let spec_ptr = spec
                .as_ref()
                .map_or(std::ptr::null(), |spec| spec as *const libc::timespec);
            let count = unsafe {
                libc::kevent(
                    self.fd.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    buffer.as_mut_ptr(),
                    buffer.len() as libc::c_int,
                    spec_ptr,
                )
            };
            if count < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            return Ok(buffer[..count as usize].iter().filter_map(decode).collect());
        }
    }
}

fn decode(event: &libc::kevent) -> Option<Ready> {
    if event.flags & libc::EV_ERROR != 0 {
        return None;
    }
    match event.filter {
        libc::EVFILT_PROC if event.fflags & libc::NOTE_EXIT != 0 => Some(Ready::ProcessExited),
        libc::EVFILT_VNODE => {
            let gone = libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE;
            if event.fflags & gone != 0 {
                Some(Ready::FileGone)
            } else {
                Some(Ready::FileChanged)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::process::Command;

    #[test]
    fn a_wait_with_nothing_to_report_ends_at_the_timeout() {
        let kq = Kqueue::new().unwrap();
        let started = Instant::now();
        let ready = kq.wait(Some(Duration::from_millis(80))).unwrap();
        let waited = started.elapsed();
        assert!(ready.is_empty());
        assert!(waited >= Duration::from_millis(75), "{waited:?}");
        assert!(waited < Duration::from_millis(1500), "{waited:?}");
    }

    #[test]
    fn a_zero_timeout_returns_at_once() {
        let kq = Kqueue::new().unwrap();
        let started = Instant::now();
        assert!(kq.wait(Some(Duration::ZERO)).unwrap().is_empty());
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn appending_to_a_watched_file_wakes_the_wait() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("log");
        std::fs::write(&path, b"").unwrap();
        let watched = std::fs::File::open(&path).unwrap();
        let kq = Kqueue::new().unwrap();
        kq.watch_file(watched.as_raw_fd()).unwrap();

        let writer = std::thread::spawn({
            let path = path.clone();
            move || {
                std::thread::sleep(Duration::from_millis(40));
                let mut file = OpenOptions::new().append(true).open(path).unwrap();
                file.write_all(b"hello\n").unwrap();
            }
        });
        let started = Instant::now();
        let ready = kq.wait(Some(Duration::from_secs(10))).unwrap();
        writer.join().unwrap();
        assert_eq!(ready, [Ready::FileChanged]);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_write_made_before_the_wait_is_not_lost() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("log");
        std::fs::write(&path, b"").unwrap();
        let watched = std::fs::File::open(&path).unwrap();
        let kq = Kqueue::new().unwrap();
        kq.watch_file(watched.as_raw_fd()).unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"early\n").unwrap();
        let ready = kq.wait(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(ready, [Ready::FileChanged]);
        // The event is edge-triggered: once reported, a quiet file reports nothing.
        assert!(kq.wait(Some(Duration::from_millis(50))).unwrap().is_empty());
    }

    #[test]
    fn deleting_a_watched_file_is_reported_as_gone() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("log");
        std::fs::write(&path, b"").unwrap();
        let watched = std::fs::File::open(&path).unwrap();
        let kq = Kqueue::new().unwrap();
        kq.watch_file(watched.as_raw_fd()).unwrap();
        std::fs::remove_file(&path).unwrap();
        let ready = kq.wait(Some(Duration::from_secs(10))).unwrap();
        assert!(ready.contains(&Ready::FileGone), "{ready:?}");
    }

    #[test]
    fn the_exit_of_a_watched_process_is_reported_and_an_unrelated_wait_stays_quiet() {
        let kq = Kqueue::new().unwrap();
        let mut child = Command::new("/bin/sleep").arg("0.3").spawn().unwrap();
        assert!(kq.watch_exit(child.id()).unwrap());
        // Still running: nothing to report yet.
        assert!(kq.wait(Some(Duration::from_millis(50))).unwrap().is_empty());
        let started = Instant::now();
        let ready = kq.wait(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(ready, [Ready::ProcessExited]);
        assert!(started.elapsed() < Duration::from_secs(5));
        child.wait().unwrap();
    }

    #[test]
    fn watching_a_process_that_is_already_gone_says_so() {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let kq = Kqueue::new().unwrap();
        assert!(!kq.watch_exit(pid).unwrap());
    }

    #[test]
    fn a_process_that_exited_but_was_not_collected_yet_is_not_waited_for_in_vain() {
        // The forked job of a fast command is a zombie until Cursor's shell collects it, which may
        // be after the waiter starts: either the watch says the process is gone or an event is
        // delivered at once, never silence.
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let kq = Kqueue::new().unwrap();
        if kq.watch_exit(child.id()).unwrap() {
            let ready = kq.wait(Some(Duration::from_secs(5))).unwrap();
            assert_eq!(ready, [Ready::ProcessExited]);
        }
        child.wait().unwrap();
    }

    #[test]
    fn process_and_file_events_arrive_in_one_wait_when_both_are_ready() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("log");
        std::fs::write(&path, b"").unwrap();
        let watched = std::fs::File::open(&path).unwrap();
        let kq = Kqueue::new().unwrap();
        kq.watch_file(watched.as_raw_fd()).unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", "echo done >> \"$1\"", "sh", path.to_str().unwrap()])
            .spawn()
            .unwrap();
        assert!(kq.watch_exit(child.id()).unwrap());
        child.wait().unwrap();
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.extend(kq.wait(Some(Duration::from_millis(200))).unwrap());
            if seen.contains(&Ready::ProcessExited) && seen.contains(&Ready::FileChanged) {
                break;
            }
        }
        assert!(seen.contains(&Ready::ProcessExited), "{seen:?}");
        assert!(seen.contains(&Ready::FileChanged), "{seen:?}");
    }
}
