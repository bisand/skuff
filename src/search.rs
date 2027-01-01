//! Looking for a name, or for what is in files, in a folder and in all that is
//! below it.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirEntry, File, Metadata};
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, TrySendError, channel, sync_channel};
use std::sync::{Mutex, PoisonError};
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

/// How many files are read at once.
const READERS: usize = 4;

/// How much of a file is looked through at a time.
const CHUNK: usize = 128 * 1024;

/// What to look for, in any case. For no text at all, what is found is what is
/// in the folder itself.
#[derive(Clone, Debug, Default)]
pub struct Wanted {
    pub text: String,
    /// In files, and not in names.
    pub inside: bool,
    /// In what is hidden as well.
    pub hidden: bool,
}

/// What has been found since the last time.
#[derive(Debug, Default)]
pub struct Found {
    /// Named by the way to them from where it started.
    pub entries: Vec<Entry>,
    /// How many folders and files could not be read.
    pub unread: usize,
    /// There is more than [`MOST`], and it is not looked for.
    pub more: bool,
    pub done: bool,
}

/// Why it ends before everything has been looked at.
enum Stop {
    Enough,
    Nobody,
}

/// Keeps what is found until it is time to tell of it.
struct Teller<'a> {
    found: Found,
    count: usize,
    told: Instant,
    nobody: bool,
    tell: &'a mut dyn FnMut(Found) -> bool,
}

impl Teller<'_> {
    /// Called often, so that it is soon known when nobody listens any more.
    fn go_on(&mut self) -> Result<(), Stop> {
        if !self.nobody && self.told.elapsed() >= TELL_EVERY {
            self.nobody = !(self.tell)(std::mem::take(&mut self.found));
            self.told = Instant::now();
        }
        if self.nobody {
            return Err(Stop::Nobody);
        }
        Ok(())
    }

    fn add(&mut self, entry: Entry) -> Result<(), Stop> {
        if self.count == MOST {
            self.found.more = true;
            return Err(Stop::Enough);
        }
        self.count += 1;
        self.found.entries.push(entry);
        Ok(())
    }
}

/// Looks for what is `wanted`, nearest first, until `tell` says that nobody
/// listens.
pub fn below(dir: &Path, wanted: &Wanted, tell: &mut dyn FnMut(Found) -> bool) {
    let mut teller = Teller {
        found: Found::default(),
        count: 0,
        told: Instant::now(),
        nobody: false,
        tell,
    };
    let text = wanted.text.to_lowercase();
    let inside = wanted.inside && !text.is_empty();
    let done = if let Some((archive, way)) = archive::split(dir) {
        in_archive(&archive, &way, wanted, &text, &mut teller)
    } else if inside {
        in_files(dir, wanted.hidden, &text, &mut teller)
    } else {
        let deep = !text.is_empty();
        every(dir, deep, wanted.hidden, &mut teller, |teller, one| {
            if !fits(&one.way, &text) {
                return Ok(());
            }
            teller.add(folder::entry(&one.it.path(), one.way.into(), one.hidden))
        })
    };
    if !matches!(done, Err(Stop::Nobody)) {
        teller.found.done = true;
        (teller.tell)(teller.found);
    }
}

fn fits(name: &Path, text: &str) -> bool {
    folder::name_of(name).to_lowercase().contains(text)
}

/// Something in one of the folders, and the way there.
struct One<'a> {
    it: &'a DirEntry,
    way: PathBuf,
    hidden: bool,
}

/// Has `see` see all there is in `dir`, and below it if it is to be `deep`.
fn every(
    dir: &Path,
    deep: bool,
    hidden: bool,
    teller: &mut Teller<'_>,
    mut see: impl FnMut(&mut Teller<'_>, One<'_>) -> Result<(), Stop>,
) -> Result<(), Stop> {
    let mut ways = VecDeque::from([PathBuf::new()]);
    while let Some(way) = ways.pop_front() {
        let listed = match fs::read_dir(dir.join(&way)) {
            Ok(listed) => listed,
            // Deleted since its name was read.
            Err(e) if e.kind() == io::ErrorKind::NotFound && way != Path::new("") => continue,
            Err(_) => {
                teller.found.unread += 1;
                continue;
            }
        };
        for one in listed {
            teller.go_on()?;
            let Ok(one) = one else {
                teller.found.unread += 1;
                break;
            };
            let is_hidden = folder::is_hidden(&one);
            if is_hidden && !hidden {
                continue;
            }
            let way = way.join(one.file_name());
            // A link is not followed: it may lead back to where this came from.
            let into = deep
                && one.file_type().is_ok_and(|kind| kind.is_dir())
                && !opener::is_program(&way)
                && !LEFT_OUT.iter().any(|end| one.path().ends_with(end));
            if into {
                ways.push_back(way.clone());
            }
            let one = One {
                it: &one,
                way,
                hidden: is_hidden,
            };
            see(teller, one)?;
        }
    }
    Ok(())
}

/// Looks in the files, several at a time: most of it is waiting for the disk to
/// open them.
fn in_files(dir: &Path, hidden: bool, text: &str, teller: &mut Teller<'_>) -> Result<(), Stop> {
    let readers = std::thread::available_parallelism().map_or(1, |n| n.get().min(READERS));
    let (give, take) = sync_channel::<(PathBuf, PathBuf, bool)>(1000);
    let take = Mutex::new(take);
    // `None` for one that could not be read.
    let (say, heard) = channel::<Option<Entry>>();
    let over = AtomicBool::new(false);
    let read = |(path, way, hidden): (PathBuf, PathBuf, bool)| {
        let mut go_on = || !over.load(Ordering::Relaxed);
        match File::open(&path).and_then(|mut file| find(&mut file, text, &mut go_on)) {
            Ok(None) => None,
            Ok(line) => Some(Some(Entry {
                line,
                ..folder::entry(&path, way.into(), hidden)
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => Some(None),
        }
    };
    let hear = |teller: &mut Teller<'_>, one: Option<Entry>| match one {
        Some(entry) => teller.add(entry),
        None => {
            teller.found.unread += 1;
            Ok(())
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..readers {
            let (say, take, over) = (say.clone(), &take, &over);
            scope.spawn(move || {
                while !over.load(Ordering::Relaxed) {
                    let next = take.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(next) = next else {
                        break;
                    };
                    if let Some(said) = read(next)
                        && say.send(said).is_err()
                    {
                        break;
                    }
                }
            });
        }
        drop(say);
        let walked = every(dir, true, hidden, teller, |teller, one| {
            if !one.it.file_type().is_ok_and(|kind| kind.is_file()) {
                return Ok(());
            }
            if one.it.metadata().is_ok_and(|about| is_away(&about)) {
                teller.found.unread += 1;
                return Ok(());
            }
            let mut next = (one.it.path(), one.way, one.hidden);
            loop {
                for one in heard.try_iter() {
                    hear(teller, one)?;
                }
                match give.try_send(next) {
                    Ok(()) | Err(TrySendError::Disconnected(_)) => return Ok(()),
                    Err(TrySendError::Full(back)) => next = back,
                }
                teller.go_on()?;
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        drop(give);
        let done = walked.and_then(|()| {
            loop {
                match heard.recv_timeout(TELL_EVERY) {
                    Ok(one) => hear(teller, one)?,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
                teller.go_on()?;
            }
        });
        over.store(true, Ordering::Relaxed);
        done
    })
}

/// Whether a file is somewhere else, and would be fetched to be read: a whole
/// cloud must not come down because something was searched for.
#[cfg(target_os = "macos")]
fn is_away(about: &Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const DATALESS: u32 = 0x4000_0000;
    about.st_flags() & DATALESS != 0
}

#[cfg(windows)]
fn is_away(about: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    about.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

#[cfg(not(any(target_os = "macos", windows)))]
fn is_away(_: &Metadata) -> bool {
    false
}

fn in_archive(
    archive: &Path,
    way: &Path,
    wanted: &Wanted,
    text: &str,
    teller: &mut Teller<'_>,
) -> Result<(), Stop> {
    let Ok(all) = archive::below(archive, way) else {
        teller.found.unread += 1;
        return Ok(());
    };
    let dotted = |part: &OsStr| part.as_encoded_bytes().starts_with(b".");
    let shown = |entry: &Entry| wanted.hidden || !Path::new(&entry.name).iter().any(dotted);
    let all = all.into_iter().filter(|(_, entry)| shown(entry));
    if !wanted.inside || text.is_empty() {
        for (_, entry) in all {
            let name = Path::new(&entry.name);
            let near = !text.is_empty() || name.components().count() == 1;
            if near && fits(name, text) {
                teller.add(entry)?;
            }
        }
        return Ok(());
    }
    // Only a file has a size.
    let files: BTreeMap<usize, Entry> = all.filter(|(_, entry)| entry.size.is_some()).collect();
    let places = files.keys().copied().collect();
    let mut done = Ok(());
    let read = archive::each(archive, &places, &mut |at, file| {
        done = teller.go_on();
        if let (Ok(()), Some(entry)) = (&done, files.get(&at)) {
            let mut go_on = || teller.go_on().is_ok();
            let line = file.and_then(|file| find(file, text, &mut go_on));
            done = match line {
                Ok(None) => Ok(()),
                Ok(line) => teller.add(Entry {
                    line,
                    ..entry.clone()
                }),
                Err(_) => {
                    teller.found.unread += 1;
                    Ok(())
                }
            };
        }
        match done {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        }
    });
    if read.is_err() {
        teller.found.unread += 1;
    }
    done
}

/// The first line with `text` in it, which is in small letters, and its number.
/// There is none in a file that only a machine reads, nor once it is not to
/// `go_on`.
fn find(
    file: &mut dyn Read,
    text: &str,
    go_on: &mut dyn FnMut() -> bool,
) -> io::Result<Option<String>> {
    let mut bytes = Vec::with_capacity(CHUNK);
    let mut above = 0;
    while go_on() {
        let known = bytes.len();
        file.take((CHUNK - known) as u64).read_to_end(&mut bytes)?;
        if bytes[known..].contains(&0) {
            return Ok(None);
        }
        let last = bytes.len() < CHUNK;
        // Up to the end of a line, where nothing looked for can be cut in two.
        let end = bytes.iter().rposition(|&b| b == b'\n').filter(|_| !last);
        let whole = end.map_or(bytes.len(), |at| at + 1);
        let all = String::from_utf8_lossy(&bytes[..whole]);
        let low = all.to_lowercase();
        if let Some(at) = low.find(text) {
            let before = &low[..at];
            let row = before.matches('\n').count();
            let start = before.rfind('\n').map_or(0, |at| at + 1);
            let line = all.split('\n').nth(row).unwrap_or_default();
            let line = shown(line, before[start..].chars().count());
            return Ok(Some(format!("{}: {line}", above + row + 1)));
        }
        if last {
            break;
        }
        above += low.matches('\n').count();
        // In a line that is longer than that, it may begin where this ends. The
        // rest is to have something to show before it.
        let begun = if end.is_none() { text.len() + 200 } else { 0 };
        bytes.drain(..whole - begun.min(CHUNK / 2));
    }
    Ok(None)
}

/// A line to be shown in a list, with what was found `at` letters into it.
fn shown(line: &str, at: usize) -> String {
    const BEFORE: usize = 8;
    let words = line.trim_start();
    let at = at.saturating_sub(line[..line.len() - words.len()].chars().count());
    let skip = if at > BEFORE * 2 { at - BEFORE } else { 0 };
    let cut: String = words.chars().skip(skip).take(200).collect();
    let cut = folder::printable(&cut.trim().replace('\t', " "));
    if skip > 0 { format!("…{cut}") } else { cut }
}

/// What is left of `entries`, as they are now, and what is at `new` beside them,
/// if that is what is `wanted`.
pub fn again(dir: &Path, entries: Vec<Entry>, new: Vec<OsString>, wanted: &Wanted) -> Vec<Entry> {
    let known: HashSet<OsString> = entries.iter().map(|entry| entry.name.clone()).collect();
    let new = new.into_iter().filter(|name| !known.contains(name));
    let new = new.map(|name| {
        let dotted = folder::name_of(Path::new(&name)).starts_with('.');
        (name, dotted)
    });
    let text = wanted.text.to_lowercase();
    let inside = wanted.inside && !text.is_empty();
    let old = entries.into_iter().map(|entry| (entry.name, entry.hidden));
    let one = |(name, hidden): (OsString, bool)| {
        let path = dir.join(&name);
        let about = fs::symlink_metadata(&path).ok()?;
        let mut line = None;
        if inside {
            if !about.is_file() || is_away(&about) {
                return None;
            }
            let mut file = File::open(&path).ok()?;
            line = Some(find(&mut file, &text, &mut || true).ok()??);
        }
        Some(Entry {
            line,
            ..folder::entry(&path, name, hidden)
        })
    };
    old.chain(new).filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Scratch;

    fn names(dir: &Path, wanted: &str, hidden: bool) -> (Vec<String>, Found) {
        all(dir, wanted, hidden, false)
    }

    fn all(dir: &Path, text: &str, hidden: bool, inside: bool) -> (Vec<String>, Found) {
        let wanted = Wanted {
            text: text.into(),
            inside,
            hidden,
        };
        let (mut names, mut last) = (Vec::new(), Found::default());
        below(dir, &wanted, &mut |found| {
            names.extend(found.entries.iter().map(|entry| {
                let way = entry.name.to_string_lossy().replace('\\', "/");
                let line = entry.line.iter().map(|line| format!(" {line}"));
                way + &line.collect::<String>()
            }));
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
        if cfg!(windows) {
            let mut attrib = std::process::Command::new("attrib");
            let done = attrib.arg("+h").arg(dir.join(".git")).status();
            assert!(done.unwrap().success());
        }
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
        let wanted = Wanted {
            text: "no such thing".into(),
            ..Wanted::default()
        };
        // Until then it takes a while to say anything.
        for n in 0..200 {
            fs::create_dir(scratch.0.join(format!("one/{n}"))).unwrap();
        }
        below(&scratch.0, &wanted, &mut |_| {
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

    #[test]
    fn what_is_in_files_is_found_with_the_line_it_is_in() {
        let scratch = Scratch::new("in-files");
        let dir = &scratch.0;
        let write = |way: &str, what: &[u8]| fs::write(dir.join(way), what).unwrap();
        write("one/deep/a.txt", "first\r\n\tÆØÅ og  hello\r\n".as_bytes());
        write("two/hello", b"only in the name");
        write("two/program", b"hello\0hello");
        // Over the end of what is read at a time, in one line and in many.
        let mut long = vec![b'x'; CHUNK - 2];
        long.extend(b"hello");
        write("long", &long);
        let lines = "line\n".repeat(CHUNK / 2) + "say hello";
        write("many", lines.as_bytes());
        let (found, last) = all(dir, "HELLO", false, true);
        let many = format!("many {}: say hello", CHUNK / 2 + 1);
        let long = format!("long 1: …{}hello", "x".repeat(8));
        assert_eq!(
            found,
            [
                &long,
                &many,
                "note.txt 1: hello",
                "one/deep/a.txt 2: ÆØÅ og  hello"
            ]
        );
        assert!(last.done && last.unread == 0);
        assert_eq!(all(dir, "æøå", false, true).0.len(), 1);
        assert_eq!(
            all(dir, "", false, true).0.len(),
            5,
            "what is in the folder"
        );

        // Looked at again, it is what is in them now.
        let wanted = Wanted {
            text: "hello".into(),
            inside: true,
            hidden: false,
        };
        let entry = |way: &str| folder::entry(&dir.join(way), way.into(), false);
        write("long", b"nothing");
        let old = vec![entry("long"), entry("many"), entry("gone")];
        let now = again(dir, old, vec!["note.txt".into(), "two".into()], &wanted);
        let now: Vec<_> = now.iter().map(|entry| &*entry.label).collect();
        assert_eq!(now, ["many", "note.txt"]);
    }

    #[test]
    fn files_in_an_archive_are_read_there() {
        let scratch = Scratch::new("in-archive");
        fs::write(scratch.0.join("a.tar"), crate::archive::tests::tar()).unwrap();
        let (found, last) = all(&scratch.0.join("a.tar/deep"), "b", false, true);
        assert_eq!((found, last.unread), (vec!["er/b.txt 1: b".to_owned()], 0));
    }
}
