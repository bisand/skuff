//! What is to be pasted: the desktop's own clipboard where there is one, so
//! that files go to and from other programs, and Skuff's own where there is not.

use std::io;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub cut: bool,
    pub paths: Vec<PathBuf>,
}

pub struct Clipboard {
    /// What was last put here.
    mine: Option<Clip>,
    /// Whether the desktop has it too. It does not take everything: it knows
    /// nothing of what is in an archive.
    shared: bool,
    /// Nothing for one that the desktop never hears of.
    #[cfg(feature = "window")]
    desktop: Option<desktop::Held>,
}

impl Clipboard {
    pub fn new() -> Self {
        Self {
            mine: None,
            shared: true,
            #[cfg(feature = "window")]
            desktop: Some(desktop::Held::default()),
        }
    }

    #[cfg(test)]
    pub fn private() -> Self {
        Self {
            mine: None,
            shared: false,
            #[cfg(feature = "window")]
            desktop: None,
        }
    }

    pub fn put(&mut self, clip: Clip) {
        #[cfg(feature = "window")]
        if let Some(desktop) = &mut self.desktop {
            self.shared = desktop.put(&clip).is_ok();
        }
        self.mine = Some(clip);
    }

    /// What gets what is there, and is to be run on a thread: the program it
    /// was copied in is asked for it. What was cut is there only once.
    pub fn taking(&self) -> impl FnOnce() -> io::Result<Option<Clip>> + Send + 'static {
        let (mine, shared) = (self.mine.clone(), self.shared);
        #[cfg(feature = "window")]
        let asked = self.desktop.is_some();
        move || {
            #[cfg(feature = "window")]
            if asked {
                return latest(desktop::take(mine.as_ref()), mine, shared);
            }
            let _ = shared;
            Ok(mine)
        }
    }

    /// What was cut has been pasted.
    pub fn forget(&mut self) {
        self.mine = None;
    }
}

/// The desktop's, or Skuff's own where there is no desktop, or where it has had
/// nothing since it did not take that.
#[cfg(feature = "window")]
fn latest(
    desktops: io::Result<Option<Clip>>,
    mine: Option<Clip>,
    shared: bool,
) -> io::Result<Option<Clip>> {
    match desktops {
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(mine),
        Ok(None) if !shared => Ok(mine),
        done => done,
    }
}

/// `Unsupported` is the error of everything here when there is no clipboard.
#[cfg(feature = "window")]
mod desktop {
    use super::*;

    /// On X11 what was copied is gone with the last of these.
    #[derive(Default)]
    pub struct Held(Option<arboard::Clipboard>);

    impl Held {
        pub fn put(&mut self, clip: &Clip) -> io::Result<()> {
            #[cfg(all(unix, not(target_os = "macos")))]
            if super::wayland::put(clip).is_ok() {
                return Ok(());
            }
            // shortcut: other programs copy what was cut here, since this
            // library has no word for it, until someone misses it on X11 or
            // Windows; a Mac's other programs have no word for it either.
            let board = match &mut self.0 {
                Some(board) => board,
                none => none.insert(arboard::Clipboard::new().map_err(none_here)?),
            };
            let put = board.set().file_list(&clip.paths);
            if put.is_err() {
                // What it has is older, and what comes is newer.
                let _ = board.clear();
            }
            put.map_err(none_here)
        }
    }

    pub fn take(mine: Option<&Clip>) -> io::Result<Option<Clip>> {
        #[cfg(all(unix, not(target_os = "macos")))]
        match super::wayland::take() {
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {}
            done => return done,
        }
        let mut board = arboard::Clipboard::new().map_err(none_here)?;
        let paths = match board.get().file_list() {
            Ok(paths) => paths,
            Err(arboard::Error::ContentNotAvailable) => return Ok(None),
            Err(e) => return Err(io::Error::other(e)),
        };
        if paths.iter().any(|path| !path.is_absolute()) {
            return Err(io::Error::other(super::ELSEWHERE));
        }
        let clip = known(paths, mine);
        if clip.cut {
            // At worst it can be pasted again, and is not there to be.
            let _ = board.clear();
        }
        Ok(Some(clip))
    }

    /// The library gives back where links lead, and not whether it was cut. If
    /// it is what Skuff put there, Skuff knows better.
    pub(super) fn known(paths: Vec<PathBuf>, mine: Option<&Clip>) -> Clip {
        let real = |paths: &[PathBuf]| -> Vec<_> {
            paths.iter().filter_map(|p| p.canonicalize().ok()).collect()
        };
        match mine {
            Some(mine) if real(&mine.paths) == real(&paths) => mine.clone(),
            _ => Clip { cut: false, paths },
        }
    }

    fn none_here(e: arboard::Error) -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, e)
    }
}

#[cfg(feature = "window")]
const ELSEWHERE: &str = "some of what was copied is not on this computer";

/// Said as other file browsers say it, so that what is cut in one is moved by
/// the other: a list of its own for GNOME's and Xfce's, and a mark for KDE's.
#[cfg(all(feature = "window", unix, not(target_os = "macos")))]
mod wayland {
    use std::io::Read as _;
    use std::os::unix::ffi::OsStringExt as _;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use wl_clipboard_rs::{copy, paste};

    use super::*;

    const GNOME: &str = "x-special/gnome-copied-files";
    const LIST: &str = "text/uri-list";
    const KDE_CUT: &str = "application/x-kde-cutselection";

    /// A thread of the library's gives it to whoever asks, while Skuff runs.
    pub fn put(clip: &Clip) -> Result<(), copy::Error> {
        let mut offers = vec![(GNOME, gnome(clip)), (LIST, list(clip))];
        if clip.cut {
            offers.push((KDE_CUT, "1".into()));
        }
        let source = |(kind, text): (&str, String)| copy::MimeSource {
            source: copy::Source::Bytes(text.into_bytes().into()),
            mime_type: copy::MimeType::Specific(kind.into()),
        };
        let mut options = copy::Options::new();
        // It is not text to paste into a letter, or for a history to keep.
        options.omit_additional_text_mime_types(true);
        options.copy_multi(offers.into_iter().map(source).collect())
    }

    pub fn take() -> io::Result<Option<Clip>> {
        let clip = if let Some(said) = ask(GNOME)? {
            let end = said.iter().position(|&b| b == b'\n').unwrap_or(said.len());
            let (word, list) = said.split_at(end);
            Clip {
                cut: word.trim_ascii() == b"cut",
                paths: paths(list)?,
            }
        } else if let Some(list) = ask(LIST)? {
            Clip {
                cut: ask(KDE_CUT)?.is_some_and(|said| said.starts_with(b"1")),
                paths: paths(&list)?,
            }
        } else {
            return Ok(None);
        };
        if clip.cut {
            // At worst it can be pasted again, and is not there to be.
            let _ = copy::clear(copy::ClipboardType::Regular, copy::Seat::All);
        }
        Ok((!clip.paths.is_empty()).then_some(clip))
    }

    /// What is there of this kind, if anything is.
    fn ask(kind: &str) -> io::Result<Option<Vec<u8>>> {
        /// Far more than all the files anyone copies.
        const MOST: u64 = 64 << 20;
        let kind = paste::MimeType::Specific(kind);
        let clipboard = paste::ClipboardType::Regular;
        let pipe = match paste::get_contents(clipboard, paste::Seat::Unspecified, kind) {
            Ok((pipe, _)) => pipe,
            Err(paste::Error::ClipboardEmpty | paste::Error::NoMimeType) => return Ok(None),
            Err(e) => return Err(io::Error::new(io::ErrorKind::Unsupported, e)),
        };
        let (tell, told) = channel();
        std::thread::spawn(move || {
            let mut said = Vec::new();
            let read = pipe.take(MOST).read_to_end(&mut said);
            let _ = tell.send(read.map(|_| said));
        });
        let said = told
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| io::Error::other("the program it was copied in does not answer"))??;
        if said.len() as u64 == MOST {
            return Err(io::Error::other("that is too much to paste"));
        }
        Ok(Some(said))
    }

    pub(super) fn gnome(clip: &Clip) -> String {
        let word = if clip.cut { "cut" } else { "copy" };
        let uris = clip.paths.iter().map(|path| uri(path));
        // Without a line end after the last, which some take for a file.
        [word.to_owned()]
            .into_iter()
            .chain(uris)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn list(clip: &Clip) -> String {
        clip.paths.iter().map(|path| uri(path) + "\r\n").collect()
    }

    fn uri(path: &std::path::Path) -> String {
        format!("file://{}", crate::trash::encoded(path))
    }

    /// All of them or none: part of what was copied is worse than being told.
    pub(super) fn paths(list: &[u8]) -> io::Result<Vec<PathBuf>> {
        list.split(|&b| b == b'\n')
            .map(<[u8]>::trim_ascii)
            .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
            .map(|uri| {
                let path = uri.strip_prefix(b"file://")?;
                let path = path.strip_prefix(b"localhost").unwrap_or(path);
                let path: Vec<u8> = percent_encoding::percent_decode(path).collect();
                path.starts_with(b"/")
                    .then(|| std::ffi::OsString::from_vec(path).into())
            })
            .collect::<Option<_>>()
            .ok_or_else(|| io::Error::other(ELSEWHERE))
    }
}

#[cfg(all(test, unix, feature = "window"))]
mod tests {
    use super::*;

    #[test]
    fn what_skuff_put_there_is_known_again_links_and_all() {
        let dir = crate::tab::tests::Scratch::new("clip");
        let (note, link) = (dir.0.join("note.txt"), dir.0.join("link"));
        std::os::unix::fs::symlink(&note, &link).unwrap();
        let mine = Clip {
            cut: true,
            paths: vec![link],
        };
        let real = vec![note.canonicalize().unwrap()];
        assert_eq!(desktop::known(real, Some(&mine)), mine);
        let other = vec![dir.0.join("one")];
        assert!(!desktop::known(other, Some(&mine)).cut);
    }

    #[test]
    fn what_the_desktop_did_not_take_is_pasted_until_it_has_something_newer() {
        let clip = |path: &str| {
            let paths = vec![path.into()];
            Some(Clip { cut: false, paths })
        };
        let (mine, newer) = (clip("/a.zip/x"), clip("/y"));
        let pasted = |desktops, shared| latest(desktops, mine.clone(), shared).unwrap();
        assert_eq!(pasted(Ok(None), false), mine);
        assert_eq!(pasted(Ok(newer.clone()), false), newer);
        assert_eq!(pasted(Ok(None), true), None, "it was cut, and pasted");
        assert_eq!(pasted(Err(io::ErrorKind::Unsupported.into()), true), mine);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn names_come_back_as_they_were_and_other_computers_are_refused() {
        use std::os::unix::ffi::OsStringExt as _;
        let odd = std::ffi::OsString::from_vec(b"/x/\xff".to_vec());
        let clip = Clip {
            cut: true,
            paths: vec!["/a b/å%20#\n&.txt".into(), odd.into()],
        };
        let said = wayland::gnome(&clip);
        let (word, list) = said.split_once('\n').unwrap();
        assert_eq!(word, "cut");
        assert_eq!(wayland::paths(list.as_bytes()).unwrap(), clip.paths);
        let of = |list: &str| wayland::paths(list.as_bytes());
        assert_eq!(
            of("# one\r\nfile://localhost/a\r\n").unwrap(),
            [PathBuf::from("/a")]
        );
        assert!(of("file:///a\nsmb://there/b").is_err());
        assert!(of("file://there/b").is_err());
    }
}
