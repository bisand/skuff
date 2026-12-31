//! The places down the side: the account's own folders, and the drives.

use std::path::{Path, PathBuf};

pub struct Place {
    pub label: String,
    pub dir: PathBuf,
}

pub fn home() -> Option<PathBuf> {
    std::env::home_dir().filter(|dir| dir.is_absolute())
}

/// What there is on this machine now. Folders that are not there are left out.
pub fn all() -> Vec<Place> {
    let mut places = Vec::new();
    if let Some(home) = home() {
        let named = user_dirs(&home);
        places.push(Place {
            label: "Home".into(),
            dir: home,
        });
        places.extend(named.into_iter().filter(|p| p.dir.is_dir()));
    }
    places.extend(drives());
    places
}

const USUAL: [(&str, &str); 6] = [
    ("DESKTOP", "Desktop"),
    ("DOCUMENTS", "Documents"),
    ("DOWNLOAD", "Downloads"),
    ("MUSIC", "Music"),
    ("PICTURES", "Pictures"),
    (
        "VIDEOS",
        if cfg!(target_os = "macos") {
            "Movies"
        } else {
            "Videos"
        },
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
        .filter_map(|(key, usual)| {
            let dir = user_dir(&file, key, home).unwrap_or_else(|| home.join(usual));
            // Turned off is written as the home folder itself.
            let label = dir.file_name()?.to_string_lossy().into_owned();
            (dir != home).then_some(Place { label, dir })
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
        .map(|root| Place {
            label: root.clone(),
            dir: root.into(),
        })
        .collect()
}

/// The root, and what is mounted where systems mount what is plugged in.
#[cfg(not(windows))]
fn drives() -> Vec<Place> {
    let mut places = vec![Place {
        label: "/".into(),
        dir: "/".into(),
    }];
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
            // The system's own disk is in /Volumes too, as a link to the root.
            .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|e| Place {
                label: crate::folder::printable(&e.file_name().to_string_lossy()),
                dir: e.path(),
            })
            // Debian's /media/USER is a folder of drives, not a drive.
            .filter(|p| Some(p.label.as_ref()) != std::env::var_os("USER").as_deref())
            .collect();
        here.sort_by(|a, b| a.label.cmp(&b.label));
        places.extend(here);
    }
    places
}

#[cfg(test)]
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
}
