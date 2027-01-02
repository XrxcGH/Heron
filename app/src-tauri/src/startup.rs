//! Starts Heron with Windows, if the person wants that. The registry is the only place that knows it.

use crate::storage;
use std::{env, ffi::OsStr, path::Path};
use windows_registry::{Key, Result, CURRENT_USER};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager notes what it turned off. An odd first byte means off.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Windows starts Heron with this, so that no window opens.
const HIDDEN: &str = "--hidden";
/// After a restart that the person asked for, the window shows. The installer of an update passes on the arguments of the Heron that ran, so
/// this one takes back HIDDEN.
pub const SHOWN: &str = "--shown";
/// The same for a restart of Heron by itself, which cannot change its arguments. 0 asks for no window.
const SHOWN_VARIABLE: &str = "HERON_SHOWN";

/// Whether these arguments ask for no window.
pub fn asks_hidden<T: AsRef<OsStr>>(args: impl IntoIterator<Item = T>) -> bool {
    let mut hidden = false;
    for arg in args {
        if arg.as_ref() == SHOWN {
            return false;
        }
        hidden |= arg.as_ref() == HIDDEN;
    }
    hidden
}

/// Whether this Heron starts without its window. Only the first call knows.
pub fn starts_hidden() -> bool {
    let told = env::var_os(SHOWN_VARIABLE);
    // So that it does not reach the installer of an update, and through it the next version.
    env::remove_var(SHOWN_VARIABLE);
    hidden(told.as_deref(), env::args_os())
}

fn hidden<T: AsRef<OsStr>>(told: Option<&OsStr>, args: impl IntoIterator<Item = T>) -> bool {
    told.map_or_else(|| asks_hidden(args), |told| told == "0")
}

/// Before Heron starts itself again, so that the new one has its window or not.
pub fn restart_with_window(shown: bool) {
    env::set_var(SHOWN_VARIABLE, if shown { "1" } else { "0" });
}

fn is_on(user: &Key, name: &str) -> bool {
    let listed = user.open(RUN).and_then(|run| run.get_string(name)).is_ok();
    let turned_off = user
        .open(APPROVED)
        .and_then(|approved| approved.get_value(name))
        .is_ok_and(|value| value.first().is_some_and(|first| first % 2 == 1));
    listed && !turned_off
}

fn set(user: &Key, name: &str, exe: &Path, on: bool) -> Result<()> {
    if !on {
        return remove(user, RUN, name);
    }
    user.create(RUN)?
        .set_string(name, format!("\"{}\" {HIDDEN}", exe.display()))?;
    remove(user, APPROVED, name)
}

/// After Heron moved, the entry still names the place where it was. Only an entry that Heron wrote, for a program with
/// this name that is no longer there, changes, and what Task Manager noted stays. So a copy that runs once does not take
/// over from one that is installed.
fn follow(user: &Key, name: &str, exe: &Path) -> Result<()> {
    let Ok(written) = user.open(RUN).and_then(|run| run.get_string(name)) else {
        return Ok(());
    };
    let end = format!("\" {HIDDEN}");
    let Some(other) = written.strip_prefix('"').and_then(|rest| rest.strip_suffix(&end)) else {
        return Ok(());
    };
    let other = Path::new(other);
    let heron = other
        .file_name()
        .zip(exe.file_name())
        .is_some_and(|(theirs, ours)| theirs.eq_ignore_ascii_case(ours));
    // A quote inside means arguments that Heron did not write. A program that may still be there keeps its entry.
    let whole = !other.as_os_str().to_string_lossy().contains('"') && other.is_absolute();
    if !heron || !whole || !matches!(other.try_exists(), Ok(false)) {
        return Ok(());
    }
    user.create(RUN)?
        .set_string(name, format!("\"{}\" {HIDDEN}", exe.display()))
}

/// Makes the entry start this copy. Never in development, whose program must not start with Windows.
pub fn follow_this_copy() {
    if cfg!(debug_assertions) || tauri::is_dev() {
        return;
    }
    if let Ok(exe) = env::current_exe() {
        // The next start tries again.
        let _ = follow(CURRENT_USER, storage::name(), &exe);
    }
}

/// A value or a key that is not there is fine.
fn remove(user: &Key, path: &str, name: &str) -> Result<()> {
    // ERROR_FILE_NOT_FOUND, as an HRESULT.
    const NOT_THERE: i32 = 0x8007_0002_u32 as i32;
    let done = user
        .options()
        .read()
        .write()
        .open(path)
        .and_then(|key| key.remove_value(name));
    match done {
        Err(error) if error.code().0 == NOT_THERE => Ok(()),
        done => done,
    }
}

#[tauri::command]
pub fn starts_with_windows() -> bool {
    is_on(CURRENT_USER, storage::name())
}

#[tauri::command]
pub fn set_start_with_windows(on: bool) -> std::result::Result<(), String> {
    let exe = env::current_exe().map_err(|error| error.to_string())?;
    set(CURRENT_USER, storage::name(), &exe, on).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key of one test, in place of the whole of the person's own. It goes away, also after a failure.
    struct User {
        path: String,
        key: Key,
    }

    impl User {
        fn new(test: &str) -> User {
            let path = format!(r"Software\Heron unit test {} {test}", std::process::id());
            let key = CURRENT_USER.create(&path).unwrap();
            User { path, key }
        }
    }

    impl Drop for User {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.path);
        }
    }

    const EXE: &str = r"C:\Users\Public\Heron test\heron.exe";

    #[test]
    fn turning_on_and_off_writes_and_removes_the_value() {
        let user = User::new("on and off");
        assert!(!is_on(&user.key, "Heron"));
        // Nothing to remove is fine.
        set(&user.key, "Heron", Path::new(EXE), false).unwrap();
        set(&user.key, "Heron", Path::new(EXE), true).unwrap();
        assert!(is_on(&user.key, "Heron"));
        let written = user.key.open(RUN).unwrap().get_string("Heron").unwrap();
        assert_eq!(written, format!("\"{EXE}\" --hidden"));
        set(&user.key, "Heron", Path::new(EXE), false).unwrap();
        assert!(!is_on(&user.key, "Heron"));
        assert!(user.key.open(RUN).unwrap().get_string("Heron").is_err());
    }

    #[test]
    fn what_task_manager_turned_off_is_off_until_turned_on_here() {
        let user = User::new("task manager");
        set(&user.key, "Heron", Path::new(EXE), true).unwrap();
        let approved = user.key.create(APPROVED).unwrap();
        let note = |first: u8| {
            approved
                .set_bytes("Heron", windows_registry::Type::Bytes, &[first, 0, 0, 0])
                .unwrap();
        };
        note(2);
        assert!(is_on(&user.key, "Heron"));
        note(3);
        assert!(!is_on(&user.key, "Heron"));
        set(&user.key, "Heron", Path::new(EXE), true).unwrap();
        assert!(is_on(&user.key, "Heron"));
        assert!(approved.get_value("Heron").is_err());
    }

    #[test]
    fn only_an_own_entry_for_another_copy_follows_this_one() {
        let user = User::new("follow");
        let here = Path::new(r"C:\Users\Public\Heron new\heron.exe");
        let read = || user.key.open(RUN).unwrap().get_string("Heron").unwrap();
        // No entry stays no entry.
        follow(&user.key, "Heron", here).unwrap();
        assert!(!is_on(&user.key, "Heron"));
        set(&user.key, "Heron", Path::new(EXE), true).unwrap();
        let approved = user.key.create(APPROVED).unwrap();
        approved
            .set_bytes("Heron", windows_registry::Type::Bytes, &[3, 0, 0, 0])
            .unwrap();
        follow(&user.key, "Heron", here).unwrap();
        assert_eq!(read(), format!("\"{}\" --hidden", here.display()));
        assert!(!is_on(&user.key, "Heron"), "what Task Manager turned off stays off");
        // Not what Heron writes, and not a program of Heron.
        for other in [
            format!("\"{EXE}\""),
            format!("{EXE} --hidden"),
            r#""C:\Users\Public\other.exe" --hidden"#.to_string(),
            r#""C:\Users\Public\Heron test\heron.exe" --profile "a\heron.exe" --hidden"#.to_string(),
            r#""heron.exe" --hidden"#.to_string(),
        ] {
            user.key.create(RUN).unwrap().set_string("Heron", &other).unwrap();
            follow(&user.key, "Heron", here).unwrap();
            assert_eq!(read(), other);
        }
    }

    #[test]
    fn an_entry_for_a_copy_that_is_still_there_stays() {
        let user = User::new("still there");
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("heron.exe");
        std::fs::write(&installed, "").unwrap();
        set(&user.key, "Heron", &installed, true).unwrap();
        let read = || user.key.open(RUN).unwrap().get_string("Heron").unwrap();
        let before = read();
        follow(&user.key, "Heron", Path::new(EXE)).unwrap();
        assert_eq!(read(), before);
        std::fs::remove_file(&installed).unwrap();
        follow(&user.key, "Heron", Path::new(EXE)).unwrap();
        assert_eq!(read(), format!("\"{EXE}\" --hidden"));
    }

    #[test]
    fn only_a_start_with_windows_has_no_window() {
        assert!(asks_hidden(["heron.exe", HIDDEN]));
        assert!(!asks_hidden(["heron.exe"]));
        // After the person chose Restart for an update.
        assert!(!asks_hidden(["heron.exe", HIDDEN, SHOWN]));
    }

    #[test]
    fn a_restart_by_itself_can_keep_the_window_away() {
        assert!(hidden(None, ["heron.exe", HIDDEN]));
        assert!(!hidden(Some(OsStr::new("1")), ["heron.exe", HIDDEN]));
        assert!(hidden(Some(OsStr::new("0")), ["heron.exe"]));
    }
}
