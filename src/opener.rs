//! Opening files, each in the program this machine has for it. Which one that
//! is, is the desktop's to say, so the desktop's own command is asked.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Opens `paths`, and tells what went wrong if anything did. Waited for on a
/// thread, since a program that has to start first can take its time.
pub fn open(paths: Vec<PathBuf>, tell: Sender<String>) {
    std::thread::spawn(move || {
        let done = if can_show() {
            start(&paths).map(succeeded)
        } else {
            Err(io::Error::other("there is no desktop here to open it on"))
        };
        let what = match &paths[..] {
            [one] => crate::folder::name_of(one),
            some => format!("{} files", some.len()),
        };
        let problem = match done {
            Ok(true) => return,
            Ok(false) => format!("{what}: no program here could open it"),
            Err(e) => format!("{what}: {e}"),
        };
        if tell.send(problem).is_ok()
            && let Some(wake) = crate::tab::WAKE.get()
        {
            wake();
        }
    });
}

#[cfg(target_os = "macos")]
fn start(paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    Ok(vec![alone(Command::new("/usr/bin/open").args(paths))?])
}

/// GIO's command first: it knows the types better, and does not stay for as
/// long as the program runs. Then the one every desktop has.
#[cfg(all(unix, not(target_os = "macos")))]
fn start(paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    match alone(Command::new("gio").arg("open").args(paths)) {
        Ok(child) => Ok(vec![child]),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let one = |path| alone(Command::new("xdg-open").arg(path));
            paths
                .iter()
                .map(one)
                .collect::<io::Result<_>>()
                .map_err(|e| {
                    if e.kind() == io::ErrorKind::NotFound {
                        io::Error::other("neither gio nor xdg-open is installed")
                    } else {
                        e
                    }
                })
        }
        Err(e) => Err(e),
    }
}

/// Explorer opens a file as a double-click in it would. Not `start`, which is
/// `cmd`'s, and would run what follows an `&` in a name.
#[cfg(windows)]
fn start(paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    use std::os::windows::process::CommandExt as _;
    let one = |path: &PathBuf| {
        // Quoted by hand, for it splits at commas; no name has a quote in it.
        let mut quoted = std::ffi::OsString::from("\"");
        quoted.push(path);
        quoted.push("\"");
        alone(Command::new("explorer.exe").raw_arg(quoted))
    };
    paths.iter().map(one).collect()
}

fn can_show() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    cfg!(any(windows, target_os = "macos")) || set("WAYLAND_DISPLAY") || set("DISPLAY")
}

/// Starts it so that it outlives Skuff, and a Ctrl+C meant for Skuff.
fn alone(command: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Waits for all of them. `xdg-open` may stay until the program it opened is
/// closed, and how that ended much later is not about opening it.
fn succeeded(children: Vec<Child>) -> bool {
    const OPENING: Duration = Duration::from_secs(10);
    let started = Instant::now();
    let mut all = true;
    for mut child in children {
        let well = child.wait().is_ok_and(|status| status.success());
        // Explorer says 1 however it went.
        all &= well || cfg!(windows) || started.elapsed() > OPENING;
    }
    all
}

/// Whether this folder is one program to its system, and opened as one.
pub fn is_program(dir: &Path) -> bool {
    cfg!(target_os = "macos")
        && dir
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn one_that_fails_is_heard_among_those_that_do_not() {
        let ends = |codes: &[&str]| {
            let one = |code: &&str| alone(Command::new("sh").args(["-c", code])).unwrap();
            succeeded(codes.iter().map(one).collect())
        };
        assert!(ends(&["exit 0", "exit 0"]));
        assert!(!ends(&["exit 0", "exit 3", "exit 0"]));
    }

    #[test]
    fn what_cannot_be_opened_is_named() {
        let (tell, told) = std::sync::mpsc::channel();
        // There is nothing by this name, so nothing is started by the test.
        open(vec!["/nowhere/at all/note.txt".into()], tell);
        let said = told.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(said.starts_with("note.txt: "), "{said}");
    }
}
