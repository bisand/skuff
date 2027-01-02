//! What is in a folder, and the order it is shown in. Nothing here draws, and
//! nothing here writes.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One thing in a folder.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its name as the system has it, for making a path of. For one that was
    /// searched for, the way to it from where that began.
    pub name: OsString,
    /// Its name as shown: see [`printable`].
    pub label: String,
    /// The line something was found in, for what was searched for by that.
    pub line: Option<String>,
    /// A folder to go into, or a link to one.
    pub folder: bool,
    /// In bytes; `None` for a folder.
    pub size: Option<u64>,
    /// In the trash, when it was thrown away.
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    /// In the trash, where it was, if that is known.
    pub was: Option<PathBuf>,
}

/// Whether what is in `dir` is only looked at and copied out of it: nothing can
/// be put there as it is in a folder.
pub fn is_fixed(dir: &Path) -> bool {
    crate::trash::is(dir) || crate::archive::split(dir).is_some()
}

/// Reads `dir`, in no particular order.
pub fn read(dir: &Path) -> io::Result<Vec<Entry>> {
    if crate::trash::is(dir) {
        return crate::trash::list();
    }
    if let Some((archive, inside)) = crate::archive::split(dir) {
        return crate::archive::read(&archive, &inside);
    }
    let mut entries = Vec::new();
    for found in std::fs::read_dir(dir)? {
        let found = found?;
        entries.push(entry(&found.path(), found.file_name(), is_hidden(&found)));
    }
    Ok(entries)
}

/// What is at `path`, to be listed as `name`.
pub fn entry(path: &Path, name: OsString, hidden: bool) -> Entry {
    // Of what a link points at, or of the link itself where that is gone.
    // Something deleted since it was listed has neither, and is still named.
    let meta = std::fs::metadata(path)
        .or_else(|_| std::fs::symlink_metadata(path))
        .ok();
    let dir = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
    Entry {
        label: name_of(Path::new(&name)),
        line: None,
        folder: dir && !crate::opener::is_program(path),
        size: meta.as_ref().filter(|_| !dir).map(std::fs::Metadata::len),
        modified: meta.as_ref().and_then(|m| m.modified().ok()),
        hidden,
        was: None,
        name,
    }
}

#[cfg(windows)]
pub fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & HIDDEN != 0)
}

#[cfg(not(windows))]
pub fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

/// A name safe to show on one line: without line breaks, or the characters that
/// turn text around and make `gpj.exe` read as `exe.jpg`.
pub fn printable(name: &str) -> String {
    let odd = |c: char| {
        c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    name.replace(odd, "\u{FFFD}")
}

/// The last part of a path, safe to show.
pub fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    printable(&name.to_string_lossy())
}

/// What the rows are ordered by, in the order the columns stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Name,
    Size,
    Modified,
}

/// Which entries are shown, and how.
#[derive(Clone, Debug)]
pub struct View {
    pub key: Key,
    pub descending: bool,
    pub hidden: bool,
    /// Side by side with large icons, not one a line.
    pub grid: bool,
    /// Only names with this in them, in any case.
    pub filter: String,
}

impl Default for View {
    fn default() -> Self {
        Self {
            key: Key::Name,
            descending: false,
            hidden: false,
            grid: false,
            filter: String::new(),
        }
    }
}

impl View {
    /// Sorts by `key`, or turns the order round if it already does.
    pub fn sort_by(&mut self, key: Key) {
        self.descending = self.key == key && !self.descending;
        self.key = key;
    }

    /// The indices of the entries to show, in order: folders first whichever
    /// way the rest runs, and names to settle a draw.
    pub fn arrange(&self, entries: &[Entry]) -> Vec<usize> {
        let wanted = self.filter.to_lowercase();
        // Lowercased once each, not once a comparison.
        let mut rows: Vec<(usize, String)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.hidden || !e.hidden)
            .map(|(i, e)| (i, e.label.to_lowercase()))
            .filter(|(i, name)| entries[*i].line.is_some() || name.contains(&wanted))
            .collect();
        rows.sort_by(|(a, a_name), (b, b_name)| {
            let (a, b) = (&entries[*a], &entries[*b]);
            let names = || a_name.cmp(b_name).then_with(|| a.name.cmp(&b.name));
            let by_key = match self.key {
                Key::Name => names(),
                Key::Size => a.size.cmp(&b.size),
                Key::Modified => a.modified.cmp(&b.modified),
            };
            let by_key = if self.descending {
                by_key.reverse()
            } else {
                by_key
            };
            b.folder.cmp(&a.folder).then(by_key).then_with(|| {
                // Already compared, and turned round, when names are the key.
                if self.key == Key::Name {
                    Ordering::Equal
                } else {
                    names()
                }
            })
        });
        rows.into_iter().map(|(i, _)| i).collect()
    }
}

/// A size as a person reads one: `512 B`, `1.4 kB`, `23 MB`.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["kB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    // 999.5 would be written as 1000.
    while value >= 999.5 {
        value /= 1000.0;
        unit += 1;
    }
    let digits = usize::from(value < 9.95);
    format!("{value:.digits$} {}", UNITS[unit])
}

/// A moment in this machine's own time.
pub fn when(at: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(at)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(name: &str, size: Option<u64>, age: u64) -> Entry {
        Entry {
            name: name.into(),
            label: name.into(),
            folder: size.is_none(),
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(age)),
            line: None,
            hidden: name.starts_with('.'),
            was: None,
        }
    }

    fn shown(view: &View) -> Vec<&'static str> {
        const NAMES: [&str; 6] = [
            "beta.txt",
            "Alpha.txt",
            "zoo",
            ".secret",
            "Attic",
            "gamma.png",
        ];
        let entries = [
            entry(NAMES[0], Some(10), 3),
            entry(NAMES[1], Some(10), 1),
            entry(NAMES[2], None, 9),
            entry(NAMES[3], Some(1), 2),
            entry(NAMES[4], None, 4),
            entry(NAMES[5], Some(5), 8),
        ];
        view.arrange(&entries)
            .into_iter()
            .map(|i| NAMES[i])
            .collect()
    }

    #[test]
    fn folders_come_first_whichever_way_the_files_run() {
        let mut view = View::default();
        assert_eq!(
            shown(&view),
            ["Attic", "zoo", "Alpha.txt", "beta.txt", "gamma.png"]
        );
        view.sort_by(Key::Name);
        assert_eq!(
            shown(&view),
            ["zoo", "Attic", "gamma.png", "beta.txt", "Alpha.txt"]
        );
        view.sort_by(Key::Size);
        assert_eq!(
            shown(&view),
            ["Attic", "zoo", "gamma.png", "Alpha.txt", "beta.txt"]
        );
        view.sort_by(Key::Modified);
        view.sort_by(Key::Modified);
        assert_eq!(
            shown(&view),
            ["zoo", "Attic", "gamma.png", "beta.txt", "Alpha.txt"]
        );
    }

    #[test]
    fn hidden_and_filtered_names_are_left_out() {
        let mut view = View {
            hidden: true,
            ..View::default()
        };
        assert!(shown(&view).contains(&".secret"));
        view.filter = "TXT".into();
        assert_eq!(shown(&view), ["Alpha.txt", "beta.txt"]);
    }

    #[test]
    fn sizes_never_read_as_a_thousand_of_anything() {
        for (bytes, text) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (9_949, "9.9 kB"),
            (9_950, "10 kB"),
            (999_499, "999 kB"),
            (999_500, "1.0 MB"),
            (u64::MAX, "18 EB"),
        ] {
            assert_eq!(size(bytes), text, "{bytes}");
        }
    }

    #[test]
    fn a_name_cannot_break_the_line_or_turn_itself_round() {
        assert_eq!(printable("a\nb"), "a\u{FFFD}b");
        assert_eq!(printable("a\u{202E}gpj.exe"), "a\u{FFFD}gpj.exe");
        assert_eq!(printable("blåbær 🫐"), "blåbær 🫐");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_what_it_points_at_and_a_broken_one_is_still_listed() {
        let dir = std::env::temp_dir().join(format!("skuff-read-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real")).unwrap();
        for (to, link) in [("real", "good"), ("nowhere", "broken")] {
            let _ = std::fs::remove_file(dir.join(link));
            std::os::unix::fs::symlink(to, dir.join(link)).unwrap();
        }
        let entries = read(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let entries = entries.unwrap();
        let folder = |name: &str| entries.iter().find(|e| e.label == name).map(|e| e.folder);
        assert_eq!(folder("real"), Some(true));
        assert_eq!(folder("good"), Some(true));
        assert_eq!(folder("broken"), Some(false));
    }
}
