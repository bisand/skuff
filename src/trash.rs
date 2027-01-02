//! Putting things in the trash, where they can be had back from.
//!
//! On Linux as freedesktop.org has it, so that every other file browser there
//! shows them and can restore them: the account's own trash for what is on the
//! same disk, and one at the top of any other disk. On macOS the account's
//! `.Trash`, for what is on the same disk. On Windows the recycle bin every
//! drive has of its own, as Explorer keeps it, which shows and restores them.
//!
//! Always a rename, never a copy: it is as quick for a terabyte as for a note,
//! and there is no half of one.
//!
//! On Linux it can be looked in as well, as if it were a folder: [`PLACE`].

use std::io;
use std::path::{Path, PathBuf};

/// The folder a tab is at when it shows what is in the trash. There is none of
/// that name, and what is in it is in several: each is named by its whole path,
/// which is what joining the two gives.
// shortcut: on Linux only; for when somebody misses it on a Mac, where no note
// says where things were, or on Windows, where they can be read as they are
// written.
pub const PLACE: &str = "trash:";

/// Whether `dir` is that one.
pub fn is(dir: &Path) -> bool {
    dir == Path::new(PLACE)
}

/// Whether `dir` is in a trash: what is put there goes when that is emptied.
pub fn holds(dir: &Path) -> bool {
    dir.ancestors().any(is_files)
}

/// One thing that is in the trash.
#[derive(Clone, Debug)]
pub struct Trashed {
    /// Where it was.
    pub from: PathBuf,
    /// Where it is.
    pub at: PathBuf,
    /// The note beside it that says where it was, where there is one.
    pub info: Option<PathBuf>,
}

/// Moves `path` to the trash.
#[cfg(unix)]
pub fn put(path: &Path) -> io::Result<Trashed> {
    put_in(path, &own()?)
}

/// This account's own trash.
#[cfg(unix)]
fn own() -> io::Result<PathBuf> {
    // The tests throw a lot away, and not where it would be found.
    if cfg!(test) {
        let own = format!("skuff-thrown-away-{}", std::process::id());
        return Ok(std::env::temp_dir().join(own));
    }
    let home = crate::places::home().ok_or_else(|| io::Error::other("no home folder"))?;
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    Ok(if cfg!(target_os = "macos") {
        home.join(".Trash")
    } else {
        data.join("Trash")
    })
}

#[cfg(unix)]
pub mod shown;
#[cfg(unix)]
pub use shown::{forget, is_files, is_shown, list, origin, still, unlock};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{forget, is_files, is_shown, list, origin, put, still, unlock};

/// The path with no link in it but what it names, which must not be the trash
/// at `own`: a trash cannot go in itself, nor can what is in it already.
fn outside(path: &Path, own: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("it has no name"))?;
    let parent = path.parent().unwrap_or(Path::new("/"));
    let real = parent.canonicalize()?.join(name);
    if let Ok(own) = own.canonicalize()
        && (real.starts_with(&own) || own.starts_with(&real))
    {
        return Err(io::Error::other("it is the trash, or in it"));
    }
    Ok(real)
}

/// Moves `path` to the trash at `own`, or to its own disk's if that is another.
#[cfg(unix)]
fn put_in(path: &Path, own: &Path) -> io::Result<Trashed> {
    use std::os::unix::fs::MetadataExt as _;

    let real = outside(path, own)?;
    let name = real.file_name().unwrap_or_default();
    private_dir(own)?;
    let disk = std::fs::symlink_metadata(path)?.dev();
    let (trash, noted) = if std::fs::metadata(own)?.dev() == disk {
        (own.to_path_buf(), real.clone())
    } else if cfg!(target_os = "macos") {
        // shortcut: only the start-up disk's trash on macOS; `.Trashes` on the
        // others when somebody misses it.
        return Err(io::Error::other("there is no trash on that disk"));
    } else {
        let top = top_of(&real, disk);
        // Relative to the top of the disk, wherever it is mounted next time.
        let noted = real.strip_prefix(&top).unwrap_or(&real).to_path_buf();
        (on_disk(&top)?, noted)
    };

    if cfg!(target_os = "macos") {
        return put_as(path, &trash, name, None);
    }
    private_dir(&trash.join("files"))?;
    private_dir(&trash.join("info"))?;
    let (files, infos) =
        parts(&trash).ok_or_else(|| io::Error::other("the trash on that disk is not one"))?;
    let note = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encoded(&noted),
        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
    );
    put_as(path, &files, name, Some((&infos, &note)))
}

/// Moves `path` into `dir` under the first name like `name` that is free there,
/// and among the notes, where there is a folder for them and one to leave.
#[cfg(unix)]
fn put_as(
    path: &Path,
    dir: &Path,
    name: &std::ffi::OsStr,
    note: Option<(&Path, &str)>,
) -> io::Result<Trashed> {
    use std::io::Write as _;

    let taken = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
    for n in 1..10_000 {
        let mut name = name.to_owned();
        if n > 1 {
            name.push(format!(".{n}"));
        }
        let at = dir.join(&name);
        // The note first: it is what claims the name.
        let mut info = None;
        if let Some((infos, note)) = note {
            name.push(".trashinfo");
            let file = infos.join(name);
            match std::fs::File::create_new(&file) {
                Err(e) if taken(&e) => continue,
                made => made?.write_all(note.as_bytes())?,
            }
            info = Some(file);
        }
        let moved = crate::ops::rename(path, &at);
        if moved.is_err()
            && let Some(info) = &info
        {
            let _ = std::fs::remove_file(info);
        }
        match moved {
            Err(e) if taken(&e) => {}
            moved => {
                return moved.map(|()| Trashed {
                    from: path.to_path_buf(),
                    at,
                    info,
                });
            }
        }
    }
    Err(io::Error::other("the trash is full of that name"))
}

/// A folder only this account can look in, made if it is not there.
#[cfg(unix)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// The highest folder above `path` that is still on the same disk.
#[cfg(unix)]
fn top_of(path: &Path, disk: u64) -> PathBuf {
    use std::os::unix::fs::MetadataExt as _;
    path.ancestors()
        .skip(1)
        .take_while(|dir| std::fs::metadata(dir).is_ok_and(|m| m.dev() == disk))
        .last()
        .unwrap_or(Path::new("/"))
        .to_path_buf()
}

/// Where a trash has its files and its notes, if it has: real folders, and no
/// links to somewhere else.
#[cfg(unix)]
fn parts(trash: &Path) -> Option<(PathBuf, PathBuf)> {
    let (files, infos) = (trash.join("files"), trash.join("info"));
    let real = |dir: &PathBuf| std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    (real(&files) && real(&infos)).then_some((files, infos))
}

/// Where the trash of `id` can be on the disk mounted at `top`, the better first.
#[cfg(unix)]
fn on(top: &Path, id: u32) -> impl Iterator<Item = PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    // One everybody shares counts only if it is a real folder where nobody can
    // take away what is another's: the specification's own two checks. But
    // whose it is can, so it has to be the system's or this account's.
    let shared = top.join(".Trash");
    let safe = std::fs::symlink_metadata(&shared)
        .is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0 && [0, id].contains(&m.uid()));
    let shared = safe.then(|| shared.join(id.to_string()));
    shared.into_iter().chain([top.join(format!(".Trash-{id}"))])
}

/// This account's trash on the disk mounted at `top`, made if there is none.
#[cfg(unix)]
fn on_disk(top: &Path) -> io::Result<PathBuf> {
    let id = rustix::process::getuid().as_raw();
    let mut made = Ok(());
    for own in on(top, id) {
        made = private_dir(&own);
        if made.is_ok() && is_ours(&own, id) {
            return Ok(own);
        }
    }
    made?;
    Err(io::Error::other(
        "the trash on that disk is somebody else's",
    ))
}

/// Whether `dir` is a real folder and belongs to `id`: a stick from elsewhere
/// may have a link there, to anywhere.
#[cfg(unix)]
fn is_ours(dir: &Path, id: u32) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.uid() == id)
}

/// A path as a trash note has it: like one in a URL.
#[cfg(unix)]
pub fn encoded(path: &Path) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            // Writing to a String does not fail.
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// And back again.
#[cfg(unix)]
pub fn decoded(text: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;
    let digit = |at: usize| char::from(*text.get(at)?).to_digit(16);
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(&b) = text.get(at) {
        if b == b'%'
            && let (Some(high), Some(low)) = (digit(at + 1), digit(at + 2))
        {
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(b);
            at += 1;
        }
    }
    std::ffi::OsString::from_vec(out).into()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::tab::tests::Scratch;

    #[test]
    fn two_of_the_same_name_both_fit_and_the_notes_say_where_from() {
        let scratch = Scratch::new("trash");
        let own = scratch.0.join("Trash");
        let first = put_in(&scratch.0.join("note.txt"), &own).unwrap();
        std::fs::write(scratch.0.join("note.txt"), "second").unwrap();
        let second = put_in(&scratch.0.join("note.txt"), &own).unwrap();
        assert_eq!(std::fs::read_to_string(&first.at).unwrap(), "hello");
        assert_eq!(std::fs::read_to_string(&second.at).unwrap(), "second");
        assert!(!scratch.0.join("note.txt").exists());
        if cfg!(target_os = "linux") {
            let note = std::fs::read_to_string(second.info.unwrap()).unwrap();
            assert!(note.starts_with("[Trash Info]\nPath=/"), "{note}");
            assert!(note.contains("/note.txt\nDeletionDate=20"), "{note}");
        }
    }

    #[test]
    fn the_trash_does_not_go_in_the_trash() {
        let scratch = Scratch::new("trash-self");
        let own = scratch.0.join("Trash");
        let put_away = put_in(&scratch.0.join("two"), &own).unwrap();
        assert!(put_in(&own, &own).is_err());
        assert!(put_in(&scratch.0, &own).is_err());
        assert!(put_in(&put_away.at, &own).is_err());
        assert!(put_away.at.is_dir());
    }

    #[test]
    fn a_path_is_noted_as_a_url_would_have_it() {
        assert_eq!(encoded(Path::new("/a b/å%.txt")), "/a%20b/%C3%A5%25.txt");
        assert_eq!(decoded(b"/a%20b/%C3%A5%25.txt"), Path::new("/a b/å%.txt"));
        assert_eq!(decoded(b"%zz%4"), Path::new("%zz%4"));
    }
}
