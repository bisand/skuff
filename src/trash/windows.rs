//! The recycle bin, without the COM calls that are the usual way to it and
//! would need `unsafe`: a folder on every drive, `$Recycle.Bin`, with one in it
//! for each account. What is thrown away is `$R` and six letters there, and
//! `$I` with the same six says what it was. It has been so since Windows Vista,
//! and the one test that is ignored asks Windows whether it still is.

use std::ffi::OsString;
use std::hash::{BuildHasher as _, RandomState};
use std::io::{self, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{Trashed, outside};
use crate::folder::Entry;

/// Moves `path` to the recycle bin of the drive it is on.
pub fn put(path: &Path) -> io::Result<Trashed> {
    // The tests throw a lot away, and not where it would be found.
    if cfg!(test) {
        let own = format!("skuff-thrown-away-{}", std::process::id());
        let own = std::env::temp_dir().join(own);
        std::fs::create_dir_all(&own)?;
        return put_in(path, &own);
    }
    put_away(path)
}

fn put_away(path: &Path) -> io::Result<Trashed> {
    let parent = path.parent().unwrap_or(path).canonicalize()?;
    let Some(Component::Prefix(prefix)) = parent.components().next() else {
        return Err(no_bin());
    };
    // Not on another computer, whatever letter it has been given here.
    let (Prefix::VerbatimDisk(letter) | Prefix::Disk(letter)) = prefix.kind() else {
        return Err(no_bin());
    };
    let bins = PathBuf::from(format!("{}:\\$Recycle.Bin", char::from(letter)));
    let own = bins.join(account()?);
    // A real folder: a drive from elsewhere may have a link there, to anywhere.
    let is_there = || std::fs::symlink_metadata(&own).is_ok_and(|m| m.is_dir());
    if !is_there() {
        have_one_made(&parent, &own)?;
    }
    if !is_there() {
        return Err(no_bin());
    }
    put_in(path, &own)
}

/// Nothing here goes to the trash as a place, so none of these is asked for it:
/// see [`super::PLACE`].
pub fn list() -> io::Result<(Vec<Entry>, usize)> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn origin(_: &Path) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn still(_: &Entry) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn unlock(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn is_files(_: &Path) -> bool {
    false
}

pub fn is_shown(_: &Path) -> bool {
    false
}

pub fn forget(_: &Path) {}

fn no_bin() -> io::Error {
    io::Error::other("there is no recycle bin on that drive")
}

/// Moves `path` into `own` under a name that is free there, with the note first:
/// it is what claims the name.
fn put_in(path: &Path, own: &Path) -> io::Result<Trashed> {
    let note = note(&outside(path, own)?, path, SystemTime::now())?;
    loop {
        let mut name = OsString::from(format!("$I{}", six_letters()));
        if let Some(ending) = path.extension() {
            name.push(".");
            name.push(ending);
        }
        let info = own.join(&name);
        let mut file = match std::fs::File::create_new(&info) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            made => made?,
        };
        let at = own.join(name.to_string_lossy().replacen("$I", "$R", 1));
        let done = file
            .write_all(&note)
            .and_then(|()| crate::ops::rename(path, &at));
        drop(file);
        if let Err(e) = done {
            let _ = std::fs::remove_file(info);
            return Err(e);
        }
        return Ok(Trashed {
            from: path.to_path_buf(),
            at,
            info: Some(info),
        });
    }
}

/// What the note says: its own version, how big it was, when this was, and where.
fn note(real: &Path, path: &Path, now: SystemTime) -> io::Result<Vec<u8>> {
    let about = std::fs::symlink_metadata(path)?;
    // shortcut: a folder is said to be empty, since adding it up takes as long
    // as it is big; for when somebody sorts their recycle bin by size.
    let size = if about.is_dir() { 0 } else { about.len() };
    // In tenths of a microsecond, and from the year 1601.
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let when = since.as_nanos() / 100 + 116_444_736_000_000_000;
    // Explorer does not know the longer way to write it.
    let mut place: Vec<u16> = real.as_os_str().encode_wide().collect();
    let long: Vec<u16> = r"\\?\".encode_utf16().collect();
    if place.starts_with(&long) {
        place.drain(..long.len());
    }
    place.push(0);

    let mut note = 2_u64.to_le_bytes().to_vec();
    note.extend(size.to_le_bytes());
    note.extend(u64::try_from(when).unwrap_or(0).to_le_bytes());
    note.extend(u32::try_from(place.len()).unwrap_or(0).to_le_bytes());
    note.extend(place.iter().flat_map(|unit| unit.to_le_bytes()));
    Ok(note)
}

fn six_letters() -> String {
    const LETTERS: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    // Seeded by the system, and another one every time.
    let mut left = RandomState::new().hash_one(0);
    let mut next = || {
        let letter = LETTERS[(left % 36) as usize];
        left /= 36;
        char::from(letter)
    };
    std::iter::repeat_with(&mut next).take(6).collect()
}

/// The number Windows knows this account by: `S-1-5-21-…`.
fn account() -> io::Result<&'static str> {
    static ACCOUNT: OnceLock<String> = OnceLock::new();
    if let Some(known) = ACCOUNT.get() {
        return Ok(known);
    }
    let said = run("whoami.exe", &["/user", "/fo", "csv", "/nh"], None)?;
    let said = String::from_utf8_lossy(&said.stdout);
    let id = said.trim().rsplit(',').next().unwrap_or("");
    let id = id.trim_matches('"');
    let fits = |c: char| c.is_ascii_digit() || c == '-';
    if !id
        .strip_prefix("S-")
        .is_some_and(|rest| rest.chars().all(fits))
    {
        return Err(io::Error::other("Windows does not say whose bin it is"));
    }
    Ok(ACCOUNT.get_or_init(|| id.to_owned()))
}

/// Has Windows make this account's recycle bin on a drive where it has thrown
/// nothing away yet, for only Windows knows who is to be let into it: it is
/// given an empty file of ours, in `dir`, to throw away. On a drive that has no
/// recycle bin, such as a stick, that file is gone and there still is none.
///
/// shortcut: asked again for everything that is thrown away on such a drive, at
/// a second each; for when somebody throws a lot away on a stick.
fn have_one_made(dir: &Path, own: &Path) -> io::Result<()> {
    const ENDING: &str = "skuff-empty";
    let empty = dir.join(format!("{}.{ENDING}", std::process::id()));
    std::fs::File::create_new(&empty)?;
    let script = "Add-Type -AssemblyName Microsoft.VisualBasic; \
        [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($env:SKUFF_EMPTY, \
        'OnlyErrorDialogs', 'SendToRecycleBin')";
    let plain = empty.to_string_lossy().replacen(r"\\?\", "", 1);
    let asked = powershell(script, Some(("SKUFF_EMPTY", &plain)));
    let _ = std::fs::remove_file(&empty);
    asked?;
    // And out of the new one again, with what is said of it.
    for entry in std::fs::read_dir(own).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|e| e == ENDING) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn powershell(script: &str, given: Option<(&str, &str)>) -> io::Result<Output> {
    let program = r"WindowsPowerShell\v1.0\powershell.exe";
    let how = ["-NoProfile", "-NonInteractive", "-Command", script];
    run(program, &how, given)
}

/// Runs one of Windows' own programs, with no window, and waits for it.
fn run(program: &str, args: &[&str], given: Option<(&str, &str)>) -> io::Result<Output> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Command::new(Path::new(&root).join("System32").join(program))
        .args(args)
        .envs(given)
        .stdin(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Scratch;

    #[test]
    fn a_note_is_as_explorer_writes_it() {
        let scratch = Scratch::new("bin-note");
        let file = scratch.0.join("note.txt");
        let when = UNIX_EPOCH + std::time::Duration::from_secs(1);
        let note = note(Path::new(r"\\?\C:\å"), &file, when).unwrap();
        let mut is = vec![2, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0];
        is.extend(116_444_736_010_000_000_u64.to_le_bytes());
        is.extend([5, 0, 0, 0]);
        is.extend([b'C', 0, b':', 0, b'\\', 0, 0xE5, 0, 0, 0]);
        assert_eq!(note, is);
    }

    #[test]
    fn what_is_in_the_bin_keeps_its_ending_and_does_not_go_in_again() {
        let scratch = Scratch::new("bin");
        let own = scratch.0.join("bin");
        std::fs::create_dir(&own).unwrap();
        let gone = put_in(&scratch.0.join("note.txt"), &own).unwrap();
        assert_eq!(std::fs::read_to_string(&gone.at).unwrap(), "hello");
        let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
        let (at, info) = (name(&gone.at), name(gone.info.as_ref().unwrap()));
        assert!(at.starts_with("$R") && at.ends_with(".txt") && at.len() == 12);
        assert_eq!(at[2..], info[2..]);
        assert!(!scratch.0.join("note.txt").exists());
        for inside in [&gone.at, &own, &scratch.0] {
            assert!(put_in(inside, &own).is_err());
        }
        // And nothing is said of what never came.
        assert!(put_in(&scratch.0.join("nothing"), &own).is_err());
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 2);
    }

    /// Windows itself lists what was put there, by its name and where it was,
    /// and puts it back.
    #[test]
    #[ignore = "uses this account's own recycle bin"]
    fn windows_finds_it_there_and_puts_it_back() {
        let scratch = Scratch::new("bin-real");
        let dir = scratch.0.canonicalize().unwrap();
        let plain = dir.to_string_lossy().replacen(r"\\?\", "", 1);
        for name in ["å b.txt", "two"] {
            let path = dir.join(name);
            if name != "two" {
                std::fs::write(&path, "hello").unwrap();
            }
            put_away(&path).unwrap();
            assert!(!path.exists());
            // Column 1 is where it was; and there is one verb that restores.
            let script = "$bin = (New-Object -ComObject Shell.Application).NameSpace(10); \
                $it = @($bin.Items() | Where-Object { \
                    $bin.GetDetailsOf($_, 1) -eq $env:SKUFF_DIR }); \
                [Console]::Out.Write($it.Count); \
                $it | ForEach-Object { $_.InvokeVerb('undelete') }; \
                Start-Sleep -Seconds 2";
            let said = powershell(script, Some(("SKUFF_DIR", &plain))).unwrap();
            assert_eq!(String::from_utf8_lossy(&said.stdout), "1", "{said:?}");
            assert!(path.exists(), "{name} was put back: {said:?}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("å b.txt")).unwrap(),
            "hello"
        );
    }
}
