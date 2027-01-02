//! What is in the trash: this account's own, and its own on every other disk.
//!
//! A stick may come from anywhere, and so may what is said in the trash on it.
//! So nothing there is taken for more than a name on that stick: a note cannot
//! have something put back anywhere else.

use std::collections::HashSet;
use std::io::{self, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant, SystemTime};

use super::{decoded, is_ours, on, own, parts};
use crate::folder::{self, Entry};

/// Everything in the trash. Each is named by the whole path to it, and shown by
/// the name it had.
pub fn list() -> io::Result<Vec<Entry>> {
    let mut all = listed(&own()?)?;
    let (tell, told) = channel();
    for top in crate::places::mounts() {
        let tell = tell.clone();
        // Each on a thread of its own: a share that has gone away may never
        // answer, and is then left out.
        std::thread::spawn(move || {
            for trash in on(&top, account()).filter(|trash| is_ours(trash, account())) {
                let which = std::fs::metadata(&trash).map(|m| (m.dev(), m.ino()));
                if let (Ok(which), Ok(found)) = (which, listed(&trash)) {
                    let _ = tell.send((which, found));
                }
            }
        });
    }
    drop(tell);
    let until = Instant::now() + Duration::from_secs(2);
    // One disk can be mounted in two places.
    let mut seen = HashSet::new();
    while let Ok((which, found)) =
        told.recv_timeout(until.saturating_duration_since(Instant::now()))
    {
        if seen.insert(which) {
            all.extend(found);
        }
    }
    Ok(all)
}

fn account() -> u32 {
    rustix::process::getuid().as_raw()
}

fn listed(trash: &Path) -> io::Result<Vec<Entry>> {
    let Some((files, _)) = parts(trash) else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for found in std::fs::read_dir(files)? {
        let at = found?.path();
        // None is hidden: all of it goes when the trash is emptied.
        let mut entry = folder::entry(&at, at.clone().into_os_string(), false);
        let (was, when) = noted(&at).unwrap_or_default();
        if let Some(was) = &was {
            entry.label = folder::name_of(was);
        }
        (entry.was, entry.modified) = (was, when);
        entries.push(entry);
    }
    Ok(entries)
}

/// Where what is at `at` in the trash was.
pub fn origin(at: &Path) -> io::Result<PathBuf> {
    noted(at)?
        .0
        .ok_or_else(|| io::Error::other("the trash does not say where it was"))
}

/// What the note beside `at` says: where it was, if that is somewhere it can
/// have been, and when it was thrown away.
fn noted(at: &Path) -> io::Result<(Option<PathBuf>, Option<SystemTime>)> {
    let Some(note) = note_of(at) else {
        return Ok((None, None));
    };
    // A device or a pipe in its place might never end.
    if !std::fs::symlink_metadata(&note)?.is_file() {
        return Ok((None, None));
    }
    let mut said = Vec::new();
    std::fs::File::open(&note)?
        .take(1 << 16)
        .read_to_end(&mut said)?;
    let line = |key: &[u8]| {
        let mut lines = said.split(|&b| b == b'\n');
        lines.find_map(|line| Some(line.strip_prefix(key)?.trim_ascii_end()))
    };
    let was = line(b"Path=").map(decoded);
    let was = was.and_then(|was| match trash_of(at).and_then(top) {
        Some(top) => on_that_disk(top, &was),
        None => {
            let whole = was.is_absolute() && !was.components().any(|c| c == Component::ParentDir);
            whole.then_some(was)
        }
    });
    let when = line(b"DeletionDate=")
        .and_then(|when| std::str::from_utf8(when).ok())
        .and_then(|when| chrono::NaiveDateTime::parse_from_str(when, "%Y-%m-%dT%H:%M:%S").ok())
        .and_then(|when| when.and_local_timezone(chrono::Local).earliest());
    Ok((was, when.map(Into::into)))
}

/// `way` from the top of its disk, unless it leads off it, by itself or by a
/// link.
fn on_that_disk(top: &Path, way: &Path) -> Option<PathBuf> {
    let plain = |part: Component| matches!(part, Component::Normal(_));
    if !way.components().all(plain) {
        return None;
    }
    let was = top.join(way);
    let mut above = was.parent()?.ancestors();
    let there = above.find_map(|dir| dir.canonicalize().ok())?;
    there.starts_with(top.canonicalize().ok()?).then_some(was)
}

/// The top of the disk that `trash` is for; none for the account's own.
fn top(trash: &Path) -> Option<&Path> {
    let (name, above) = (trash.file_name()?, trash.parent()?);
    let id = account().to_string();
    if name == format!(".Trash-{id}").as_str() {
        Some(above)
    } else if name == id.as_str() && above.file_name()? == ".Trash" {
        above.parent()
    } else {
        None
    }
}

/// The trash that `at` is directly in, if it is in one of this account's.
fn trash_of(at: &Path) -> Option<&Path> {
    at.parent()
        .filter(|files| is_files(files))
        .and_then(Path::parent)
}

/// Whether `dir` is where one of this account's trashes has its files.
pub fn is_files(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| name == "files")
        && dir
            .parent()
            .is_some_and(|trash| top(trash).is_some() || own().is_ok_and(|own| own == trash))
}

fn note_of(at: &Path) -> Option<PathBuf> {
    let mut name = at.file_name()?.to_owned();
    name.push(".trashinfo");
    Some(trash_of(at)?.join("info").join(name))
}

/// Takes away what is said of `at`, which has left the trash.
pub fn forget(at: &Path) {
    if let Some(note) = note_of(at) {
        // Left behind, it is a line about nothing, and does no harm.
        let _ = std::fs::remove_file(note);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::tab::tests::Scratch;
    use std::fs;

    /// A trash at the top of `disk` with a file `name` in it, and this said of
    /// where it was. Returns where the file is.
    pub fn thrown_away(disk: &Path, name: &str, was: &str) -> PathBuf {
        let trash = disk.join(format!(".Trash-{}", account()));
        for part in ["files", "info"] {
            fs::create_dir_all(trash.join(part)).unwrap();
        }
        let note = format!("[Trash Info]\nPath={was}\nDeletionDate=2027-01-02T03:04:05\n");
        fs::write(trash.join(format!("info/{name}.trashinfo")), note).unwrap();
        let at = trash.join("files").join(name);
        fs::write(&at, name).unwrap();
        at
    }

    #[test]
    fn what_is_there_has_the_name_and_the_place_it_had() {
        let scratch = Scratch::new("shown");
        let at = thrown_away(&scratch.0, "b.txt.2", "one/%C3%A5%20b.txt");
        let nowhere = at.with_file_name("no note");
        fs::write(&nowhere, "").unwrap();
        let mut all = listed(trash_of(&at).unwrap()).unwrap();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        let [known, unknown] = &all[..] else {
            panic!("{all:?}");
        };
        assert_eq!(known.label, "å b.txt");
        assert_eq!(known.was, Some(scratch.0.join("one/å b.txt")));
        assert_eq!(Path::new(&known.name), at);
        assert_eq!(folder::when(known.modified.unwrap()), "2027-01-02 03:04");
        assert_eq!((unknown.label.as_str(), &unknown.was), ("no note", &None));
        assert!(origin(&nowhere).is_err());
        forget(&at);
        assert!(!note_of(&at).unwrap().exists());
    }

    #[test]
    fn a_stick_cannot_have_things_put_back_anywhere_but_on_it() {
        let scratch = Scratch::new("shown-off");
        let (disk, home) = (scratch.0.join("one"), scratch.0.join("two"));
        std::os::unix::fs::symlink(&home, disk.join("link")).unwrap();
        for was in ["/etc/passwd", "../two/a", "deep/../../two/a", "link/a", ""] {
            let at = thrown_away(&disk, "a", was);
            assert!(origin(&at).is_err(), "{was}");
        }
        let at = thrown_away(&disk, "a", "gone/too/a");
        assert_eq!(origin(&at).unwrap(), disk.join("gone/too/a"));
        // Nor pass a folder from elsewhere for what is in its trash.
        let trash = trash_of(&at).unwrap();
        fs::remove_dir_all(trash.join("files")).unwrap();
        std::os::unix::fs::symlink(&home, trash.join("files")).unwrap();
        fs::write(home.join("mine"), "").unwrap();
        assert!(listed(trash).unwrap().is_empty());
    }
}
