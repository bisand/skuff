//! The programs there are to open a file with: those that say they open its
//! kind, the usual one first, and then the rest.

use std::io;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    /// Its desktop entry, or on a Mac the program itself.
    pub file: PathBuf,
    /// Whether it says it opens all that was asked about.
    pub fits: bool,
}

/// What there is to open all of `paths` with; nothing where the system has
/// asked by itself, and opens them too.
pub fn find(paths: &[PathBuf]) -> io::Result<Option<Vec<Program>>> {
    if !crate::opener::can_show() {
        return Err(io::Error::other(crate::opener::NO_DESKTOP));
    }
    system::find(paths)
}

/// Those in every one of `lists`, in the order of the first.
#[cfg(unix)]
fn common<T: PartialEq>(lists: Vec<Vec<T>>) -> Vec<T> {
    let mut lists = lists.into_iter();
    let mut all = lists.next().unwrap_or_default();
    lists.for_each(|list| all.retain(|one| list.contains(one)));
    all
}

/// The rest after those that fit, by name.
#[cfg(unix)]
fn with_the_rest(mut fitting: Vec<Program>, mut rest: Vec<Program>) -> Vec<Program> {
    rest.retain(|p| fitting.iter().all(|fit| fit.file != p.file));
    rest.sort_by_cached_key(|p| p.name.to_lowercase());
    fitting.append(&mut rest);
    fitting
}

#[cfg(all(unix, not(target_os = "macos")))]
pub use system::in_terminal;

/// GIO is asked what kind a file is and what opens that, as `gio open` would
/// decide it; the programs' own files say the rest.
#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use alpymist_core::defaults::{Places, usable};
    use alpymist_core::desktop_entry::{Environment, Found};

    use super::{Program, common, with_the_rest};

    pub fn find(paths: &[PathBuf]) -> io::Result<Option<Vec<Program>>> {
        let mut kinds: Vec<_> = paths.iter().map(|path| kind(path)).collect();
        kinds.sort();
        kinds.dedup();
        // Without GIO no kind is known, and there is only the rest.
        let openers = kinds.iter().map(|k| k.as_deref().map_or(vec![], openers));
        let fitting = common(openers.collect());

        let installed = Places::current().applications();
        let here = Environment::current();
        let program = |found: &Found, fits| Program {
            name: crate::folder::printable(
                &found
                    .entry
                    .localised("Name", &here.locales)
                    .unwrap_or_else(|| found.id.clone()),
            ),
            file: found.path.clone(),
            fits,
        };
        let fitting = fitting
            .iter()
            .filter_map(|id| installed.iter().find(|f| f.id == *id && usable(&f.entry)))
            .map(|found| program(found, true));
        // One that is in no menu can still open files, and says so; it is no
        // use among the rest. Nor is one that takes no files.
        let takes_files = |found: &&Found| {
            let exec = found.entry.raw("Exec").unwrap_or_default();
            ["%f", "%F", "%u", "%U"].iter().any(|c| exec.contains(c))
        };
        let rest = installed
            .iter()
            .filter(|f| usable(&f.entry) && !f.entry.yes("NoDisplay") && f.entry.applies(&here))
            .filter(takes_files)
            .map(|found| program(found, false));
        Ok(Some(with_the_rest(fitting.collect(), rest.collect())))
    }

    /// The entry of the usual program for `path`, if that one runs in a
    /// terminal. GIO knows only some terminals, and foot is not one of them.
    pub fn in_terminal(path: &Path) -> Option<PathBuf> {
        let usual = openers(&kind(path)?).into_iter().next()?;
        let installed = Places::current().applications();
        let found = installed.into_iter().find(|f| f.id == usual)?;
        (usable(&found.entry) && found.entry.wants_terminal()).then_some(found.path)
    }

    fn kind(path: &Path) -> Option<String> {
        let mut gio = Command::new("gio");
        gio.args(["info", "-a", "standard::content-type"]).arg(path);
        let said = gio.output().ok()?.stdout;
        let said = String::from_utf8_lossy(&said);
        let mut kinds = said
            .lines()
            .filter_map(|line| line.trim().strip_prefix("standard::content-type: "));
        kinds.next().map(str::to_owned)
    }

    /// The ids of what opens `kind`, the usual one first.
    fn openers(kind: &str) -> Vec<String> {
        let mut gio = Command::new("gio");
        gio.args(["mime", kind]).env("LC_ALL", "C");
        gio.output()
            .map_or(vec![], |said| ids(&String::from_utf8_lossy(&said.stdout)))
    }

    pub(super) fn ids(said: &str) -> Vec<String> {
        let mut ids = Vec::new();
        for line in said.lines() {
            let id = line.rsplit_once(": ").map_or(line, |(_, id)| id).trim();
            if id.ends_with(".desktop") && !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        }
        ids
    }
}

/// Only the system's own library knows, and its scripting asks it without any
/// unsafe code here.
#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{Program, common, with_the_rest};

    /// A paragraph for each path, of the programs that open it.
    const ASK: &str = "
        ObjC.import('AppKit');
        function run(paths) {
            const all = $.NSWorkspace.sharedWorkspace;
            return paths.map(path => {
                const url = $.NSURL.fileURLWithPath(path);
                const usual = all.URLForApplicationToOpenURL(url);
                const some = ObjC.unwrap(all.URLsForApplicationsToOpenURL(url));
                return (usual.isNil() ? [] : [usual]).concat(some)
                    .map(app => ObjC.unwrap(app.path)).join('\\n');
            }).join('\\n\\n');
        }";

    pub fn find(paths: &[PathBuf]) -> io::Result<Option<Vec<Program>>> {
        let mut ask = Command::new("/usr/bin/osascript");
        let said = ask
            .args(["-l", "JavaScript", "-e", ASK])
            .args(paths)
            .output()?;
        let said = String::from_utf8_lossy(&said.stdout);
        let lists = said.trim_end_matches('\n').split("\n\n").map(|list| {
            let mut programs: Vec<Program> = Vec::new();
            for file in list.lines().filter(|line| !line.is_empty()) {
                let one = program(PathBuf::from(file), true);
                if !programs.contains(&one) {
                    programs.push(one);
                }
            }
            programs
        });
        let fitting = common(lists.collect());

        let home = crate::places::home().map(|home| home.join("Applications"));
        let folders = [
            "/Applications",
            "/Applications/Utilities",
            "/System/Applications",
            "/System/Applications/Utilities",
        ];
        let rest = folders
            .iter()
            .map(PathBuf::from)
            .chain(home)
            .filter_map(|folder| folder.read_dir().ok())
            .flat_map(|entries| entries.flatten().map(|e| e.path()))
            .filter(|path| crate::opener::is_program(path))
            .map(|file| program(file, false));
        Ok(Some(with_the_rest(fitting, rest.collect())))
    }

    fn program(file: PathBuf, fits: bool) -> Program {
        let name = file.file_stem().map_or(file.as_path(), Path::new);
        Program {
            name: crate::folder::printable(&name.to_string_lossy()),
            file,
            fits,
        }
    }
}

/// Windows has a list of its own, and no other program may see all of it.
#[cfg(windows)]
mod system {
    use std::io;
    use std::os::windows::process::CommandExt as _;
    use std::path::PathBuf;
    use std::process::Command;

    pub fn find(paths: &[PathBuf]) -> io::Result<Option<Vec<super::Program>>> {
        let [path] = paths else {
            return Err(io::Error::other("Windows asks about one file at a time"));
        };
        // It takes all that follows as the name, and quotes as part of it.
        crate::opener::alone(
            Command::new("rundll32.exe")
                .raw_arg("shell32.dll,OpenAs_RunDLL")
                .raw_arg(path),
        )?;
        Ok(None)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn what_fits_all_comes_first_and_nothing_twice() {
        let named = |name: &str, fits| Program {
            name: name.into(),
            file: name.into(),
            fits,
        };
        let one = vec![named("Zed", true), named("Word", true), named("Vi", true)];
        let other = vec![named("Vi", true), named("Zed", true)];
        let fitting = common(vec![one, other]);
        let rest = ["word", "Zed", "Ape"].map(|name| named(name, false));
        let all = with_the_rest(fitting, rest.into());
        let names: Vec<_> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Zed", "Vi", "Ape", "word"]);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn what_gio_says_is_read_the_usual_one_first() {
        let said = "Default application for “text/plain”: squint.desktop\n\
            Registered applications:\n\tlibreoffice-writer.desktop\n\tsquint.desktop\n\
            Recommended applications:\n\tlibreoffice-writer.desktop\n";
        assert_eq!(
            system::ids(said),
            ["squint.desktop", "libreoffice-writer.desktop"]
        );
        assert!(system::ids("No default applications for “image/zzz”\n").is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_has_something_for_a_text_and_more_besides() {
        let all = find(&["Cargo.toml", "README.md"].map(|f| std::path::absolute(f).unwrap()));
        let all = all.unwrap().unwrap();
        let there = |name: &str, fits| all.iter().any(|p| p.name == name && p.fits == fits);
        assert!(there("TextEdit", true), "{all:?}");
        assert!(there("Chess", false), "{all:?}");
    }
}
