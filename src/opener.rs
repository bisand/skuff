//! Opening files, each in the program this machine has for it, or in one that
//! was chosen. Which is the usual one is the desktop's to say, so the desktop's
//! own command is asked.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::programs::Program;

pub const NO_DESKTOP: &str = "there is no desktop here to open it on";

/// Opens `paths`, `with` a program if one was chosen, and tells what went wrong
/// if anything did. Waited for on a thread, since a program that has to start
/// first can take its time.
pub fn open(paths: Vec<PathBuf>, with: Option<Program>, tell: Sender<String>) {
    std::thread::spawn(move || {
        let done = match &with {
            _ if !can_show() => Err(io::Error::other(NO_DESKTOP)),
            // The program itself, whose ending soon says it could not start.
            Some(program) => start_with(&program.file, &paths)
                .map(|children| succeeded(children, Duration::from_secs(2))),
            None => start(&paths).map(|children| succeeded(children, Duration::from_secs(10))),
        };
        let what = match &paths[..] {
            [one] => crate::folder::name_of(one),
            some => format!("{} files", some.len()),
        };
        let problem = match done {
            Ok(true) => return,
            Ok(false) => match with {
                Some(program) => format!("{what}: {} could not open it", program.name),
                None => format!("{what}: no program here could open it"),
            },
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

#[cfg(target_os = "macos")]
fn start_with(program: &Path, paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    let mut open = Command::new("/usr/bin/open");
    Ok(vec![alone(open.arg("-a").arg(program).args(paths))?])
}

/// What the desktop entry `program` says to run, in a terminal if it says so.
#[cfg(all(unix, not(target_os = "macos")))]
fn start_with(program: &Path, paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    use alpymist_core::defaults::{Places, terminal_prefix};
    use alpymist_core::desktop_entry::{Entry, exec_with, unescape};

    let entry = Entry::parse(&std::fs::read_to_string(program)?);
    let exec = unescape(entry.raw("Exec").unwrap_or_default());
    let names = paths.iter().map(|path| path.to_str().map(str::to_owned));
    let names: Vec<String> = names
        .collect::<Option<_>>()
        .ok_or_else(|| io::Error::other("its name is not text, and cannot be handed on"))?;
    let terminal = if entry.wants_terminal() {
        terminal_prefix(&Places::current())
    } else {
        Vec::new()
    };
    let one = |line: Vec<String>| {
        let mut line = terminal.iter().chain(&line);
        // `exec_with` leaves out the lines with nothing to run.
        let mut command = Command::new(line.next().map_or("", String::as_str));
        if let Some(dir) = entry.raw("Path").filter(|dir| !dir.is_empty()) {
            command.current_dir(unescape(dir));
        }
        alone(command.args(line))
    };
    exec_with(&exec, &names).into_iter().map(one).collect()
}

/// GIO's command first: it knows the types better, and does not stay for as
/// long as the program runs. Then the one every desktop has.
#[cfg(all(unix, not(target_os = "macos")))]
fn start(paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    let (mut started, mut paths_left) = (Vec::new(), Vec::new());
    for path in paths {
        match crate::programs::in_terminal(path) {
            Some(program) => started.extend(start_with(&program, std::slice::from_ref(path))?),
            None => paths_left.push(path.clone()),
        }
    }
    if !paths_left.is_empty() {
        started.extend(start_usual(&paths_left)?);
    }
    Ok(started)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn start_usual(paths: &[PathBuf]) -> io::Result<Vec<Child>> {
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

/// Never asked for: Windows opens with what was chosen in its own list.
#[cfg(windows)]
fn start_with(_: &Path, paths: &[PathBuf]) -> io::Result<Vec<Child>> {
    start(paths)
}

pub fn can_show() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    cfg!(any(windows, target_os = "macos")) || set("WAYLAND_DISPLAY") || set("DISPLAY")
}

/// Starts it so that it outlives Skuff, and a Ctrl+C meant for Skuff.
pub fn alone(command: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Waits for all of them. `xdg-open` may stay until the program it opened is
/// closed, and how that ended after longer than `opening` is not about opening
/// it.
fn succeeded(children: Vec<Child>, opening: Duration) -> bool {
    let started = Instant::now();
    let mut all = true;
    for mut child in children {
        let well = child.wait().is_ok_and(|status| status.success());
        // Explorer says 1 however it went.
        all &= well || cfg!(windows) || started.elapsed() > opening;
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
            succeeded(codes.iter().map(one).collect(), Duration::from_secs(10))
        };
        assert!(ends(&["exit 0", "exit 0"]));
        assert!(!ends(&["exit 0", "exit 3", "exit 0"]));
    }

    #[test]
    fn what_cannot_be_opened_is_named() {
        let (tell, told) = std::sync::mpsc::channel();
        // There is nothing by this name, so nothing is started by the test.
        open(vec!["/nowhere/at all/note.txt".into()], None, tell);
        let said = told.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(said.starts_with("note.txt: "), "{said}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_program_that_was_chosen_gets_the_names_whole() {
        let dir = crate::tab::tests::Scratch::new("with");
        let (entry, script) = (dir.0.join("say.desktop"), dir.0.join("say"));
        std::fs::write(&script, "printf '<%s>' \"$@\" >\"$0.said\"").unwrap();
        let text = format!("[Desktop Entry]\nExec=sh \"{}\" %F\n", script.display());
        std::fs::write(&entry, text).unwrap();
        let children = start_with(&entry, &["/a b & c".into(), "/100%25".into()]).unwrap();
        assert!(succeeded(children, Duration::from_secs(10)));
        let said = std::fs::read_to_string(dir.0.join("say.said")).unwrap();
        assert_eq!(said, "</a b & c></100%25>");
    }
}
