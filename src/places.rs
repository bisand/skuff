//! The places down the side: the account's own folders, and the drives.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use denise::icon::Icon;

use crate::drives::Drive;
use crate::icons;

pub struct Place {
    pub label: String,
    pub dir: PathBuf,
    pub icon: &'static Icon,
    /// A drive, and not one of the account's folders.
    pub drive: bool,
    /// Bytes left on a drive, once it has said: see [`measure`].
    pub free: Option<u64>,
    /// What udisks2 knows it by, if it can be taken out. Until it is open it
    /// has no `dir`.
    pub plugged: Option<String>,
    /// Whether it takes a passphrase to open.
    pub locked: bool,
}

impl Place {
    fn folder(label: String, dir: PathBuf, icon: &'static Icon) -> Self {
        Self {
            label,
            dir,
            icon,
            drive: false,
            free: None,
            plugged: None,
            locked: false,
        }
    }

    fn drive(label: String, dir: PathBuf) -> Self {
        Self {
            drive: true,
            ..Self::folder(label, dir, &icons::DRIVE)
        }
    }
}

/// Asks every drive how much room it has left, each on a thread of its own: a
/// share that has gone away may never answer.
#[cfg(unix)]
pub fn measure(places: &[Place]) -> Receiver<(PathBuf, u64)> {
    let (tell, answers) = channel();
    for place in places.iter().filter(|p| p.drive) {
        let (dir, tell) = (place.dir.clone(), tell.clone());
        std::thread::spawn(move || {
            if let Ok(disk) = rustix::fs::statvfs(&dir)
                && tell
                    .send((dir, disk.f_bavail.saturating_mul(disk.f_frsize)))
                    .is_ok()
                && let Some(wake) = crate::tab::WAKE.get()
            {
                wake();
            }
        });
    }
    answers
}

// shortcut: nothing is said of the room left on Windows, where asking takes
// `unsafe` or a crate; when Skuff has a windows-sys of its own, ask there too.
#[cfg(not(unix))]
pub fn measure(_: &[Place]) -> Receiver<(PathBuf, u64)> {
    channel().1
}

pub fn home() -> Option<PathBuf> {
    std::env::home_dir().filter(|dir| dir.is_absolute())
}

/// What there is on this machine now, and the drives `plugged` in to it.
/// Folders that are not there are left out.
pub fn all(plugged: &[Drive]) -> Vec<Place> {
    let mut places = Vec::new();
    if let Some(home) = home() {
        let named = user_dirs(&home);
        places.push(Place::folder("Home".into(), home, &icons::HOME));
        places.extend(named.into_iter().filter(|p| p.dir.is_dir()));
        if cfg!(target_os = "linux") {
            let trash = crate::trash::PLACE.into();
            places.push(Place::folder("Trash".into(), trash, &icons::TRASH));
        }
    }
    places.extend(drives());
    for drive in plugged {
        let open = |p: &Place| p.drive && Some(&p.dir) == drive.dir.as_ref();
        let at = places.iter().position(open).unwrap_or_else(|| {
            let dir = drive.dir.clone().unwrap_or_default();
            places.push(Place::drive(drive.name.clone(), dir));
            places.len() - 1
        });
        places[at].label.clone_from(&drive.name);
        places[at].plugged = Some(drive.id.clone());
        places[at].locked = drive.locked;
    }
    places
}

const USUAL: [(&str, &str, &Icon); 6] = [
    ("DESKTOP", "Desktop", &icons::DESKTOP),
    ("DOCUMENTS", "Documents", &icons::PAPERS),
    ("DOWNLOAD", "Downloads", &icons::DOWNLOAD),
    ("MUSIC", "Music", &icons::AUDIO),
    ("PICTURES", "Pictures", &icons::IMAGE),
    (
        "VIDEOS",
        if cfg!(target_os = "macos") {
            "Movies"
        } else {
            "Videos"
        },
        &icons::VIDEO,
    ),
];

/// The usual folders, by the names `user-dirs.dirs` gives them where there is
/// one: a Norwegian account's downloads are in `Nedlastinger`.
fn user_dirs(home: &Path) -> Vec<Place> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let file = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    USUAL
        .into_iter()
        .filter_map(|(key, usual, icon)| {
            let dir = user_dir(&file, key, home).unwrap_or_else(|| home.join(usual));
            // Turned off is written as the home folder itself.
            let label = dir.file_name()?.to_string_lossy().into_owned();
            (dir != home).then(|| Place::folder(label, dir, icon))
        })
        .collect()
}

/// One line of the file: `XDG_MUSIC_DIR="$HOME/Musikk"`, or an absolute path.
fn user_dir(file: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let start = format!("XDG_{key}_DIR=");
    let value = file.lines().find_map(|l| l.trim().strip_prefix(&start))?;
    let value = value.trim().trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|dir| dir.is_absolute()),
    }
}

#[cfg(windows)]
fn drives() -> Vec<Place> {
    ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|root| Path::new(root).is_dir())
        .map(|root| Place::drive(root.clone(), root.into()))
        .collect()
}

/// The root, and what is mounted where systems mount what is plugged in.
#[cfg(not(windows))]
fn drives() -> Vec<Place> {
    let mut places = vec![Place::drive("System".into(), "/".into())];
    let mut parents = vec![PathBuf::from("/Volumes"), "/media".into(), "/mnt".into()];
    if let Some(user) = std::env::var_os("USER") {
        parents.push(Path::new("/run/media").join(&user));
        parents.push(Path::new("/media").join(&user));
    }
    for parent in parents {
        let Ok(found) = std::fs::read_dir(&parent) else {
            continue;
        };
        let mut here: Vec<Place> = found
            .flatten()
            .filter(|e| is_mounted(&e.path()))
            // The system's own disk is in /Volumes too, as a link to the root.
            .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|e| {
                let name = crate::folder::printable(&e.file_name().to_string_lossy());
                Place::drive(name, e.path())
            })
            // Debian's /media/USER is a folder of drives, not a drive.
            .filter(|p| Some(p.label.as_ref()) != std::env::var_os("USER").as_deref())
            .collect();
        here.sort_by(|a, b| a.label.cmp(&b.label));
        places.extend(here);
    }
    places
}

/// Alpine keeps folders in /media for drives that are not there. They are not
/// looked at themselves: a share that has gone away may never answer.
#[cfg(target_os = "linux")]
fn is_mounted(dir: &Path) -> bool {
    mounts().iter().any(|mount| mount == dir)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn is_mounted(_: &Path) -> bool {
    true
}

/// Where anything is mounted, which only Linux is asked.
#[cfg(unix)]
pub fn mounts() -> Vec<PathBuf> {
    let all = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    mounts_in(&all)
}

/// The fifth field of each line of `mountinfo`, where a space and what else
/// would end it are written as `\040`.
#[cfg(unix)]
fn mounts_in(all: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let lines = all.split(|&b| b == b'\n');
    let fields = lines.filter_map(|line| line.split(|&b| b == b' ').nth(4));
    let plain = |field: &[u8]| {
        let mut parts = field.split(|&b| b == b'\\');
        let mut out = parts.next().unwrap_or_default().to_vec();
        for part in parts {
            let (code, rest) = part.split_at(part.len().min(3));
            out.push(code.iter().fold(0, |n: u8, b| {
                n.wrapping_mul(8).wrapping_add(b.wrapping_sub(b'0'))
            }));
            out.extend(rest);
        }
        std::ffi::OsString::from_vec(out).into()
    };
    fields.map(plain).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_where_the_account_s_own_file_says() {
        let file = "# made by xdg-user-dirs\nXDG_DOWNLOAD_DIR=\"$HOME/Nedlastinger\"\n\
                    XDG_MUSIC_DIR=\"/srv/music\"\nXDG_VIDEOS_DIR=\"$HOME/\"\nXDG_PICTURES_DIR=\"pics\"\n";
        let home = Path::new("/home/ola");
        let dir = |key| user_dir(file, key, home);
        assert_eq!(dir("DOWNLOAD"), Some("/home/ola/Nedlastinger".into()));
        assert_eq!(dir("MUSIC"), Some("/srv/music".into()));
        assert_eq!(dir("VIDEOS"), Some("/home/ola/".into()));
        assert_eq!(dir("PICTURES"), None, "neither absolute nor from home");
        assert_eq!(dir("DESKTOP"), None);
    }

    #[test]
    fn a_folder_for_a_drive_that_is_not_there_is_not_a_drive() {
        let all = "31 1 254:2 / / rw,relatime - ext4 /dev/vda2 rw\n\
                   90 31 8:1 / /media/Mine\\040bøker rw,nosuid - vfat /dev/sda1 rw\n";
        let mounts = mounts_in(all.as_bytes());
        assert_eq!(mounts, ["/", "/media/Mine bøker"].map(PathBuf::from));
    }

    #[test]
    fn a_drive_that_is_open_is_listed_once_and_each_that_is_not_as_well() {
        let drive = |id: &str, dir: Option<&str>| Drive {
            id: id.into(),
            name: id.into(),
            dir: dir.map(Into::into),
            locked: false,
        };
        let plugged = [drive("open", Some("/")), drive("a", None), drive("b", None)];
        let places = all(&plugged);
        let found = places.iter().filter_map(|p| p.plugged.as_deref());
        assert_eq!(found.collect::<Vec<_>>(), ["open", "a", "b"]);
        assert_eq!(places.iter().filter(|p| p.dir == Path::new("/")).count(), 1);
    }

    #[test]
    fn a_drive_says_how_much_room_it_has_and_a_folder_is_not_asked() {
        let places = [
            Place::folder("Temp".into(), "/tmp".into(), &icons::FOLDER),
            Place::drive("System".into(), "/".into()),
            Place::drive("Gone".into(), "/nowhere/at/all".into()),
        ];
        let answers: Vec<_> = measure(&places).iter().collect();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].0, Path::new("/"));
    }
}
