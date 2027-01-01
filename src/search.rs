//! Looking for a name in a folder and in all that is below it.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::archive;
use crate::folder::{self, Entry};
use crate::opener;

/// More than anyone looks through, and as many as a list is quick with.
pub const MOST: usize = 10_000;

/// How often what has been found is told of, and whether anyone listens found out.
const TELL_EVERY: Duration = Duration::from_millis(100);

/// Folders that are gone into only if they are where it starts: what a kernel
/// makes up, what a Mac has twice, and other programs' own, about each of which
/// a Mac asks the one who sits there.
const LEFT_OUT: [&str; 5] = [
    "/proc",
    "/sys",
    "/System/Volumes",
    "Library/Containers",
    "Library/Group Containers",
];

/// What has been found since the last time.
#[derive(Debug, Default)]
pub struct Found {
    /// Named by the way to them from where it started.
    pub entries: Vec<Entry>,
    /// How many folders could not be read.
    pub unread: usize,
    /// There is more than [`MOST`], and it is not looked for.
    pub more: bool,
    pub done: bool,
}

/// Looks for what has `wanted` in its name, in any case, nearest first, until
/// `tell` says that nobody listens. For no name at all, that is what is in `dir`
/// itself.
// shortcut: one folder at a time, if a disk turns out to be quicker with several.
pub fn below(dir: &Path, wanted: &str, hidden: bool, tell: &mut dyn FnMut(Found) -> bool) {
    let mut found = Found::default();
    if let Err(e) = look(dir, wanted, hidden, &mut found, tell) {
        if e.kind() == io::ErrorKind::BrokenPipe {
            return;
        }
        found.unread += 1;
    }
    found.done = true;
    tell(found);
}

/// `Err` for an archive that cannot be read, or a broken pipe for nobody there.
fn look(
    dir: &Path,
    wanted: &str,
    hidden: bool,
    found: &mut Found,
    tell: &mut dyn FnMut(Found) -> bool,
) -> io::Result<()> {
    let deep = !wanted.is_empty();
    let wanted = wanted.to_lowercase();
    let fits = |name: &Path| folder::name_of(name).to_lowercase().contains(&wanted);
    let mut count = 0;
    let mut full = |found: &mut Found, entry| {
        count += 1;
        found.more = count > MOST;
        if !found.more {
            found.entries.push(entry);
        }
        found.more
    };

    if let Some((archive, inside)) = archive::split(dir) {
        for (path, entry) in archive::below(&archive, &inside)? {
            let dotted = |part: &std::ffi::OsStr| part.as_encoded_bytes().starts_with(b".");
            let shown = hidden || !path.iter().any(dotted);
            let near = deep || path.components().count() == 1;
            if shown && near && fits(&path) && full(found, entry) {
                break;
            }
        }
        return Ok(());
    }

    let mut told = Instant::now();
    let mut ways = VecDeque::from([PathBuf::new()]);
    while let Some(way) = ways.pop_front() {
        let listed = match fs::read_dir(dir.join(&way)) {
            Ok(listed) => listed,
            // Deleted since its name was read.
            Err(e) if e.kind() == io::ErrorKind::NotFound && way != Path::new("") => continue,
            Err(_) => {
                found.unread += 1;
                continue;
            }
        };
        for one in listed {
            if told.elapsed() >= TELL_EVERY {
                if !tell(std::mem::take(found)) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                told = Instant::now();
            }
            let Ok(one) = one else {
                found.unread += 1;
                break;
            };
            let is_hidden = folder::is_hidden(&one);
            if is_hidden && !hidden {
                continue;
            }
            let (path, way) = (one.path(), way.join(one.file_name()));
            // A link is not followed: it may lead back to where this came from.
            let into = deep
                && one.file_type().is_ok_and(|kind| kind.is_dir())
                && !opener::is_program(&way)
                && !LEFT_OUT.iter().any(|end| path.ends_with(end));
            if fits(&way) {
                let entry = folder::entry(&path, way.clone().into(), is_hidden);
                if full(found, entry) {
                    return Ok(());
                }
            }
            if into {
                ways.push_back(way);
            }
        }
    }
    Ok(())
}

/// What is left of `entries`, as they are now, and what is at `new` beside them.
pub fn again(dir: &Path, entries: Vec<Entry>, new: Vec<OsString>) -> Vec<Entry> {
    let known: std::collections::HashSet<OsString> =
        entries.iter().map(|entry| entry.name.clone()).collect();
    let new = new.into_iter().filter(|name| !known.contains(name));
    let new = new.map(|name| {
        let dotted = folder::name_of(Path::new(&name)).starts_with('.');
        (name, dotted)
    });
    let old = entries.into_iter().map(|entry| (entry.name, entry.hidden));
    old.chain(new)
        .map(|(name, hidden)| (dir.join(&name), name, hidden))
        .filter(|(path, ..)| fs::symlink_metadata(path).is_ok())
        .map(|(path, name, hidden)| folder::entry(&path, name, hidden))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Scratch;

    fn names(dir: &Path, wanted: &str, hidden: bool) -> (Vec<String>, Found) {
        let (mut names, mut last) = (Vec::new(), Found::default());
        below(dir, wanted, hidden, &mut |found| {
            let ways = found.entries.iter().map(|e| Path::new(&e.name));
            names.extend(ways.map(|way| way.to_string_lossy().replace('\\', "/")));
            last = found;
            true
        });
        names.sort();
        (names, last)
    }

    #[test]
    fn names_are_found_however_deep_and_hidden_ones_if_asked_for() {
        let scratch = Scratch::new("below");
        let dir = &scratch.0;
        fs::write(dir.join("one/deep/Notes.md"), "x").unwrap();
        fs::create_dir(dir.join(".git")).unwrap();
        fs::write(dir.join(".git/note"), "x").unwrap();
        // Round and round, if it were gone into.
        #[cfg(unix)]
        std::os::unix::fs::symlink("..", dir.join("one/notes-above")).unwrap();
        let (found, last) = names(dir, "NOTE", false);
        #[cfg(unix)]
        let all = ["note.txt", "one/deep/Notes.md", "one/notes-above"];
        #[cfg(not(unix))]
        let all = ["note.txt", "one/deep/Notes.md"];
        assert_eq!(found, all);
        assert!(last.done && !last.more && last.unread == 0);
        assert_eq!(names(dir, "note", true).0.len(), all.len() + 1);
        // The folders' names are not the file's.
        assert_eq!(names(dir, "deep", false).0, ["one/deep"]);
        assert_eq!(names(dir, "", false).0, ["note.txt", "one", "two"]);
        assert_eq!(names(&dir.join("gone"), "x", false).1.unread, 1);
    }

    #[test]
    fn it_stops_at_enough_and_when_nobody_listens() {
        let scratch = Scratch::new("enough");
        for n in 0..=MOST {
            fs::write(scratch.0.join(format!("two/{n}.x")), "").unwrap();
        }
        let (found, last) = names(&scratch.0, ".x", false);
        assert!(found.len() == MOST && last.more);
        let mut told = 0;
        below(&scratch.0, ".x", false, &mut |_| {
            told += 1;
            false
        });
        assert_eq!(told, 1);
    }

    #[test]
    fn an_archive_is_looked_through_like_a_folder() {
        let scratch = Scratch::new("below-archive");
        fs::write(scratch.0.join("a.tar"), crate::archive::tests::tar()).unwrap();
        let top = names(&scratch.0.join("a.tar"), "", true).0;
        let all = names(&scratch.0.join("a.tar"), ".", true).0;
        assert!(!top.is_empty() && top.iter().all(|name| !name.contains('/')));
        assert!(all.iter().any(|name| name.contains('/')), "{all:?}");
    }
}
