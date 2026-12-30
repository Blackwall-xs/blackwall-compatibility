//! Cross-process save lock with stale-owner recovery (compat issue #11).
//!
//! A lock file is held with an exclusive byte-range lock and an owner file
//! beside it names the holder's process id. If another process finds the lock
//! held by a process that has ended, it moves the lock and owner aside to
//! `*.stale-<pid>` and takes the lock again. A live or unknown owner is never
//! disturbed.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Lock paths held by this process. Windows byte-range locks belong to the
/// process, so a second handle in the same process would not conflict on its
/// own; this set makes a second acquire fail like another process would.
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Result of an attempt to take the save lock.
#[derive(Debug)]
pub enum LockError {
    /// A live or unknown process holds the lock.
    Busy(Option<u32>),
    /// The file system refused the lock.
    Io(String),
}

/// A held save lock. Dropping it releases the byte-range lock.
pub struct SaveLock {
    _file: File,
    path: PathBuf,
}

impl Drop for SaveLock {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|p| p != &self.path);
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Sidecar file that names the process holding `lock`.
pub fn owner_path(lock: &Path) -> PathBuf {
    with_suffix(lock, ".owner")
}

/// The process id recorded beside `lock`, if any.
pub fn recorded_owner(lock: &Path) -> Option<u32> {
    std::fs::read_to_string(owner_path(lock)).ok()?.trim().parse().ok()
}

/// Whether process `pid` is still running. `Some(false)` means the process
/// has ended or does not exist. `None` means the state is unknown and the
/// caller must not treat the lock as stale.
#[cfg(windows)]
pub fn owner_alive(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if pid == 0 {
        return Some(false);
    }
    if pid == std::process::id() {
        return Some(true);
    }
    // SAFETY: query-only handle, closed before return.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return (GetLastError() == ERROR_INVALID_PARAMETER).then_some(false);
        }
        let mut code = STILL_ACTIVE;
        let ok = GetExitCodeProcess(process, &mut code) != 0;
        CloseHandle(process);
        ok.then_some(code == STILL_ACTIVE)
    }
}

#[cfg(not(windows))]
pub fn owner_alive(pid: u32) -> Option<bool> {
    if pid == 0 {
        return Some(false);
    }
    std::path::Path::new(&format!("/proc/{pid}")).exists().then_some(true)
}

#[cfg(windows)]
fn try_lock(path: &Path) -> Result<File, LockError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|e| LockError::Io(format!("{}: {e}", path.display())))?;
    let mut overlapped = [0u8; 32];
    // SAFETY: non-blocking exclusive lock over the first byte of our file.
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            overlapped.as_mut_ptr().cast(),
        )
    } != 0;
    if locked {
        return Ok(file);
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(33) {
        Err(LockError::Busy(recorded_owner(path)))
    } else {
        Err(LockError::Io(format!("{}: {error}", path.display())))
    }
}

#[cfg(not(windows))]
fn try_lock(path: &Path) -> Result<File, LockError> {
    use std::os::unix::io::AsRawFd;
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|e| LockError::Io(format!("{}: {e}", path.display())))?;
    // SAFETY: non-blocking exclusive advisory lock on our own open file.
    let rc = unsafe { libc_flock(file.as_raw_fd(), 2 | 4) };
    if rc == 0 {
        Ok(file)
    } else {
        Err(LockError::Busy(recorded_owner(path)))
    }
}

#[cfg(not(windows))]
unsafe extern "C" {
    #[link_name = "flock"]
    fn libc_flock(fd: i32, operation: i32) -> i32;
}

/// Move a lock whose recorded owner has ended out of the way. Returns the
/// dead owner's pid when the lock was moved.
pub fn move_stale_aside(path: &Path) -> Option<u32> {
    let pid = recorded_owner(path)?;
    if owner_alive(pid) != Some(false) {
        return None;
    }
    let stale = with_suffix(path, &format!(".stale-{pid}"));
    if stale.exists() {
        let _ = std::fs::remove_file(&stale);
    }
    if std::fs::rename(path, &stale).is_err() {
        return None;
    }
    let owner = owner_path(path);
    let stale_owner = with_suffix(&owner, &format!(".stale-{pid}"));
    if stale_owner.exists() {
        let _ = std::fs::remove_file(&stale_owner);
    }
    let _ = std::fs::rename(&owner, &stale_owner);
    tracing::warn!(pid, "save lock: previous owner has ended; stale lock moved aside");
    Some(pid)
}

/// Take the save lock at `path`, moving a stale lock aside once if its owner
/// has ended. On success the owner file records this process id.
pub fn acquire(path: &Path) -> Result<SaveLock, LockError> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    {
        let held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        if held.iter().any(|p| p == path) {
            return Err(LockError::Busy(Some(std::process::id())));
        }
    }
    let mut first = true;
    loop {
        match try_lock(path) {
            Ok(file) => {
                let _ = std::fs::write(owner_path(path), std::process::id().to_string());
                HELD.lock().unwrap_or_else(|e| e.into_inner()).push(path.to_path_buf());
                return Ok(SaveLock { _file: file, path: path.to_path_buf() });
            }
            Err(LockError::Busy(owner)) if first => {
                first = false;
                if move_stale_aside(path).is_some() {
                    continue;
                }
                return Err(LockError::Busy(owner));
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .expect("spawn child");
        let pid = child.id();
        let _ = child.wait();
        pid
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bwcompat-save-lock-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn current_process_is_alive_and_ended_child_is_not() {
        assert_eq!(owner_alive(std::process::id()), Some(true));
        assert_eq!(owner_alive(dead_pid()), Some(false));
        assert_eq!(owner_alive(0), Some(false));
    }

    #[test]
    fn stale_lock_from_ended_process_is_moved_aside() {
        let dir = temp_dir("stale");
        let lock = dir.join("save.lock");
        let dead = dead_pid();
        std::fs::write(&lock, b"lock").unwrap();
        std::fs::write(owner_path(&lock), dead.to_string()).unwrap();

        assert_eq!(move_stale_aside(&lock), Some(dead));
        let stale = with_suffix(&lock, &format!(".stale-{dead}"));
        assert!(stale.exists(), "stale lock should be kept beside the live lock");
        assert!(with_suffix(&owner_path(&lock), &format!(".stale-{dead}")).exists());
        assert!(!lock.exists());
        assert!(!owner_path(&lock).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_owner_lock_is_not_moved() {
        let dir = temp_dir("livemove");
        let lock = dir.join("save.lock");
        std::fs::write(&lock, b"lock").unwrap();
        std::fs::write(owner_path(&lock), std::process::id().to_string()).unwrap();
        assert_eq!(move_stale_aside(&lock), None);
        assert!(lock.exists());
        assert!(owner_path(&lock).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_owner_lock_is_refused() {
        let dir = temp_dir("live");
        let lock = dir.join("save.lock");
        let held = acquire(&lock).expect("first lock");
        match acquire(&lock) {
            Err(LockError::Busy(Some(pid))) => assert_eq!(pid, std::process::id()),
            other => panic!("expected busy with live owner, got {}", match other {
                Ok(_) => "acquired".to_string(),
                Err(LockError::Busy(p)) => format!("busy {p:?}"),
                Err(LockError::Io(e)) => format!("io {e}"),
            }),
        }
        drop(held);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_without_owner_file_is_not_moved() {
        let dir = temp_dir("noowner");
        let lock = dir.join("save.lock");
        let held = acquire(&lock).expect("first lock");
        std::fs::remove_file(owner_path(&lock)).unwrap();
        assert!(matches!(acquire(&lock), Err(LockError::Busy(Some(pid))) if pid == std::process::id()));
        assert!(lock.exists());
        drop(held);
        let _ = std::fs::remove_dir_all(dir);
    }
}
