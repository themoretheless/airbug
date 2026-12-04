//! Additive assertions for ordinary #[test] functions.
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, ThreadId},
    time::{SystemTime, UNIX_EPOCH},
};

static TEMP_SERIAL: AtomicU64 = AtomicU64::new(0);
/// Owner thread and nesting depth of the reentrant [`EnvScope`] lock.
static ENV_LOCK: Mutex<Option<(ThreadId, usize)>> = Mutex::new(None);
static ENV_FREE: Condvar = Condvar::new();
/// Owner thread and nesting depth of the reentrant [`DirScope`] lock.
static DIR_LOCK: Mutex<Option<(ThreadId, usize)>> = Mutex::new(None);
static DIR_FREE: Condvar = Condvar::new();

/// Reentrant hold on [`ENV_LOCK`]: one test may nest several [`EnvScope`]s.
#[derive(Debug)]
struct EnvLock;

impl EnvLock {
    fn acquire() -> Self {
        let me = thread::current().id();
        let mut owner = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &mut *owner {
                None => {
                    *owner = Some((me, 1));
                    return Self;
                }
                Some((id, depth)) if *id == me => {
                    *depth += 1;
                    return Self;
                }
                Some(_) => owner = ENV_FREE.wait(owner).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }
}

impl Drop for EnvLock {
    fn drop(&mut self) {
        let mut owner = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, depth)) = &mut *owner {
            *depth -= 1;
            if *depth == 0 {
                *owner = None;
                ENV_FREE.notify_one();
            }
        }
    }
}

/// Unique temporary directory removed on [`Drop`].
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Create a new empty directory under the process temp dir.
    pub fn new() -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let serial = TEMP_SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "airbug-temp-{}-{stamp}-{serial}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    /// Borrowed path of the temporary directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Owned path of the temporary directory.
    pub fn path_buf(&self) -> PathBuf {
        self.path.clone()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Sets an environment variable and restores the previous value on [`Drop`].
///
/// Holds a process-wide reentrant lock while alive, so concurrent tests using
/// [`EnvScope`] do not race on environment mutations and one test can nest
/// several scopes. Drop nested scopes in reverse order. The lock does not cover
/// code that reads the environment without it (C libraries calling `getenv`).
#[derive(Debug)]
pub struct EnvScope {
    key: OsString,
    previous: Option<OsString>,
    _lock: EnvLock,
}

impl EnvScope {
    /// Set `key` to `value` for the lifetime of the returned guard.
    #[allow(unsafe_code)]
    pub fn set(key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        let lock = EnvLock::acquire();
        let key = key.as_ref().to_os_string();
        let previous = env::var_os(&key);
        // SAFETY: serialized against other `EnvScope`s by `ENV_LOCK`; readers that bypass
        // the lock (foreign `getenv`) are outside this guarantee, as documented above.
        unsafe {
            env::set_var(&key, value.as_ref());
        }
        Self {
            key,
            previous,
            _lock: lock,
        }
    }
}

impl Drop for EnvScope {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: serialized by `self._lock` (`ENV_LOCK`); restores the value captured in `set`.
        unsafe {
            match &self.previous {
                Some(value) => env::set_var(&self.key, value),
                None => env::remove_var(&self.key),
            }
        }
    }
}

/// Reentrant hold on [`DIR_LOCK`]: serializes process-wide working directory mutations.
#[derive(Debug)]
struct DirLock;

impl DirLock {
    fn acquire() -> Self {
        let me = thread::current().id();
        let mut owner = DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &mut *owner {
                None => {
                    *owner = Some((me, 1));
                    return Self;
                }
                Some((id, depth)) if *id == me => {
                    *depth += 1;
                    return Self;
                }
                Some(_) => owner = DIR_FREE.wait(owner).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        let mut owner = DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, depth)) = &mut *owner {
            *depth -= 1;
            if *depth == 0 {
                *owner = None;
                DIR_FREE.notify_one();
            }
        }
    }
}

/// Changes the process working directory and restores it on [`Drop`].
///
/// Holds a process-wide reentrant lock while alive so concurrent tests using
/// [`DirScope`] do not race on `current_dir` / `set_current_dir` and restore a
/// sibling test's deleted temporary directory.
#[derive(Debug)]
pub struct DirScope {
    previous: PathBuf,
    _lock: DirLock,
}

impl DirScope {
    /// `chdir` into `path` until the guard is dropped.
    pub fn set(path: impl AsRef<Path>) -> io::Result<Self> {
        let lock = DirLock::acquire();
        let previous = env::current_dir()?;
        env::set_current_dir(path.as_ref())?;
        Ok(Self {
            previous,
            _lock: lock,
        })
    }
}

impl Drop for DirScope {
    fn drop(&mut self) {
        let _ = env::set_current_dir(&self.previous);
    }
}

/// Check collection membership. Each expression is evaluated exactly once.
#[macro_export]
macro_rules! assert_contains {
    ($collection:expr, $expected:expr $(,)?) => {{
        match (&$collection, &$expected) {
            (collection, expected) => assert!(
                collection.contains(expected),
                "expected {:?} to contain {:?}",
                collection,
                expected
            ),
        }
    }};
}

/// Compare slices ignoring order, but preserving duplicate counts. O(n²).
#[track_caller]
pub fn assert_same_items<T: PartialEq + std::fmt::Debug>(actual: &[T], expected: &[T]) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "different collection lengths: actual {actual:?}, expected {expected:?}"
    );
    let mut matched = vec![false; expected.len()];
    for item in actual {
        let index = expected
            .iter()
            .enumerate()
            .position(|(index, value)| !matched[index] && item == value);
        match index {
            Some(index) => matched[index] = true,
            None => panic!(
                "different collection contents: actual {actual:?}, expected {expected:?}; unmatched {item:?}"
            ),
        }
    }
}

/// Compare collections without imposing an ordering or requiring Ord/Hash.
#[macro_export]
macro_rules! assert_same_items {
    ($actual:expr, $expected:expr $(,)?) => {{
        $crate::native::assert_same_items(&$actual, &$expected);
    }};
}

/// Evaluate every boolean check and report all false expressions together.
/// User panics propagate immediately; this does not catch assert! panics.
#[macro_export]
macro_rules! check_all {
    ($($check:expr);+ $(;)?) => {{
        let mut failures = ::std::vec::Vec::<&str>::new();
        $(if !$check { failures.push(stringify!($check)); })+
        assert!(failures.is_empty(), "failed checks:\n{}", failures.join("\n"));
    }};
}

#[cfg(test)]
mod env_scope_tests {
    use super::EnvScope;

    #[test]
    fn nested_scopes_do_not_deadlock_and_restore_in_order() {
        let key = "AIRBUG_ENV_SCOPE_NESTED_TEST";
        {
            let _outer = EnvScope::set(key, "outer");
            {
                let _inner = EnvScope::set(key, "inner");
                assert_eq!(std::env::var(key).as_deref(), Ok("inner"));
            }
            assert_eq!(std::env::var(key).as_deref(), Ok("outer"));
        }
        assert!(std::env::var_os(key).is_none());
    }
}
