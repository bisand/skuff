//! Archives, looked in as if they were folders: `a.zip/photos/x.jpg` is a path
//! here, and nothing on the disk has it. They are read and never written.
//!
//! What is in one was put there by somebody else, so nothing in it is taken at
//! its word: a name leads nowhere outside the archive, and a size is only said.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::ops::Bound::{Included, Unbounded};
use std::ops::ControlFlow;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

use crate::folder::{Entry, name_of};

const ENDINGS: [&str; 8] = [
    ".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tzst",
];
/// More things than this are not read: each takes room, and a small file can say
/// that it has any number of them.
const MOST: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Link(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    /// What it says it is, in bytes.
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Who may do what with it, where that is known.
    pub mode: Option<u32>,
    /// Where in the archive it is, counted from 0.
    pub at: usize,
}

/// All that is in an archive, by its path there.
#[derive(Debug, Default)]
pub struct Index(BTreeMap<PathBuf, Item>);

/// The archive that `path` leads to or into, and the way from there. Nothing is
/// asked of the disk unless a name on the way is an archive's.
pub fn split(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let named = path.ancestors().filter(|at| is_named(at));
    let archive = named
        .filter(|at| fs::metadata(at).is_ok_and(|m| m.is_file()))
        .last()?;
    let inside = path.strip_prefix(archive).ok()?;
    Some((archive.to_path_buf(), inside.to_path_buf()))
}

/// The same for what is in an archive, and is not the archive itself.
pub fn holding(path: &Path) -> Option<(PathBuf, PathBuf)> {
    split(path).filter(|(_, inside)| !inside.as_os_str().is_empty())
}

fn is_named(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.to_lowercase();
    ENDINGS
        .iter()
        .any(|ending| name.len() > ending.len() && name.ends_with(ending))
}

/// What is in the folder `inside` of an archive.
pub fn read(archive: &Path, inside: &Path) -> io::Result<Vec<Entry>> {
    let index = index(archive)?;
    if !inside.as_os_str().is_empty() && index.get(inside)?.kind != Kind::Folder {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let here = index
        .under(inside)
        .filter(|(p, _)| p.parent() == Some(inside));
    let name = |path: &Path| path.file_name().unwrap_or_default().to_owned();
    Ok(here.map(|(path, item)| item.entry(name(path))).collect())
}

/// All that is below the folder `inside` of an archive, by the way from there,
/// and where each is.
pub fn below(archive: &Path, inside: &Path) -> io::Result<Vec<(usize, Entry)>> {
    let index = index(archive)?;
    let all = index.under(inside).filter_map(|(path, item)| {
        let way = path.strip_prefix(inside).ok()?;
        let some = !way.as_os_str().is_empty();
        some.then(|| (item.at, item.entry(way.into())))
    });
    Ok(all.collect())
}

impl Item {
    fn entry(&self, name: OsString) -> Entry {
        let label = name_of(Path::new(&name));
        Entry {
            folder: self.kind == Kind::Folder,
            size: (self.kind == Kind::File).then_some(self.size),
            modified: self.modified,
            hidden: label.starts_with('.'),
            was: None,
            line: None,
            label,
            name,
        }
    }
}

impl Index {
    pub fn get(&self, path: &Path) -> io::Result<&Item> {
        let item = self.0.get(path);
        item.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// What is at `inside` and all that is in it, a folder before what it has.
    pub fn under(&self, inside: &Path) -> impl Iterator<Item = (&PathBuf, &Item)> {
        let from = self.0.range::<Path, _>((Included(inside), Unbounded));
        from.take_while(move |(path, _)| path.starts_with(inside))
    }

    /// Adds something, and the folders it is in: not every archive has them.
    fn add(&mut self, name: &Path, item: Item) -> io::Result<()> {
        let Some(path) = tame(name) else {
            return Ok(());
        };
        for above in path.ancestors().skip(1) {
            if above.as_os_str().is_empty() {
                break;
            }
            let folder = self.0.entry(above.to_path_buf()).or_insert(Item {
                kind: Kind::Folder,
                size: 0,
                modified: None,
                mode: None,
                at: usize::MAX,
            });
            // Nothing is in a file, or behind a link.
            folder.kind = Kind::Folder;
        }
        // The last of a name is the one that counts, except that what has
        // something in it stays a folder.
        let full = item.kind != Kind::Folder
            && self.0.get(&path).is_some_and(|it| it.kind == Kind::Folder);
        if !full {
            self.0.insert(path, item);
        }
        if self.0.len() > MOST {
            return Err(io::Error::other("there is too much in it"));
        }
        Ok(())
    }
}

/// A name from an archive as a way from its top, if it is one. What would lead
/// out of it is left out.
fn tame(name: &Path) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.components() {
        match part {
            Component::Normal(part) => path.push(part),
            Component::CurDir | Component::RootDir => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

/// An archive as it was last written.
type Of = (PathBuf, u64, Option<SystemTime>);

/// What is in an archive. The last one is kept: most are read from end to end to
/// know, and the next folder looked at is likely to be in the same.
// shortcut: an archive that is a hundred gigabytes takes as long to open as to
// read, and is read to the end though it is left, unless those come to be used.
pub fn index(archive: &Path) -> io::Result<Arc<Index>> {
    static LAST: Mutex<Option<(Of, Arc<Index>)>> = Mutex::new(None);
    let about = fs::metadata(archive)?;
    let of = (archive.to_path_buf(), about.len(), about.modified().ok());
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((was, index)) = &*last()
        && *was == of
    {
        return Ok(Arc::clone(index));
    }
    let index = Arc::new(match open(archive)? {
        Archive::Zip(zip) => index_zip(*zip)?,
        Archive::Tar(tar) => index_tar(tar)?,
    });
    *last() = Some((of, Arc::clone(&index)));
    Ok(index)
}

type Zip = zip::ZipArchive<BufReader<File>>;

/// What is read of a tar file before it says what comes next. A name can be as
/// long as it says it is, and all of it is read before there is anything to see.
const AHEAD: u64 = 1024 * 1024;

struct Tar {
    tar: tar::Archive<Metered>,
    left: Rc<Cell<u64>>,
}

/// No more than `left` of `from`, which whoever has the other end can change.
struct Metered {
    from: Box<dyn Read>,
    left: Rc<Cell<u64>>,
}

impl Read for Metered {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let most = usize::try_from(self.left.get()).unwrap_or(usize::MAX);
        if most == 0 {
            return Err(io::Error::other("it is damaged"));
        }
        let most = most.min(into.len());
        let read = self.from.read(&mut into[..most])?;
        self.left.set(self.left.get() - read as u64);
        Ok(read)
    }
}

impl Tar {
    /// Shows `see` each thing in it, until it has seen enough.
    fn each(
        mut self,
        mut see: impl FnMut(usize, &mut tar::Entry<'_, Metered>) -> io::Result<ControlFlow<()>>,
    ) -> io::Result<()> {
        for (at, entry) in self.tar.entries()?.enumerate() {
            let mut entry = entry?;
            // One with holes in it is not as long here as it says.
            let long = if entry.header().entry_type().is_gnu_sparse() {
                entry.header().entry_size()?
            } else {
                entry.size()
            };
            self.left.set(long.saturating_add(AHEAD));
            if see(at, &mut entry)?.is_break() {
                break;
            }
        }
        Ok(())
    }
}

/// What is said of a file with holes in it, where a tar file has no other way to
/// say it: then the file there has another name, and is a list of what is where
/// with what is there after it.
struct Holed {
    name: Option<PathBuf>,
    size: u64,
    /// The one way of writing that list that is still in use.
    known: bool,
}

impl Holed {
    fn of(entry: &mut tar::Entry<'_, Metered>) -> io::Result<Option<Self>> {
        let (mut holed, mut any) = (
            Self {
                name: None,
                size: 0,
                known: false,
            },
            false,
        );
        for said in entry.pax_extensions()?.into_iter().flatten() {
            let said = said?;
            let value = String::from_utf8_lossy(said.value_bytes());
            let Some(what) = said.key_bytes().strip_prefix(b"GNU.sparse.") else {
                continue;
            };
            any = true;
            match what {
                b"name" => holed.name = Some(value.into_owned().into()),
                b"realsize" | b"size" => holed.size = value.parse().unwrap_or(0),
                b"major" => holed.known = value == "1",
                _ => {}
            }
        }
        Ok(any.then_some(holed))
    }
}

/// Such a file as it was, with nothing where the holes are.
struct Filled<R> {
    from: R,
    /// Where there is something, and how much, in order.
    parts: std::vec::IntoIter<(u64, u64)>,
    part: (u64, u64),
    at: u64,
    size: u64,
}

impl<R: Read> Filled<R> {
    fn new(mut from: R, size: u64) -> io::Result<Self> {
        let damaged = || io::Error::other("it is damaged");
        let mut read = 0;
        let mut number = || -> io::Result<u64> {
            let mut number = 0u64;
            loop {
                let mut byte = [0];
                from.read_exact(&mut byte)?;
                read += 1;
                if byte == *b"\n" {
                    return Ok(number);
                }
                let digit = char::from(byte[0]).to_digit(10).ok_or_else(damaged)?;
                let more = number
                    .checked_mul(10)
                    .and_then(|n| n.checked_add(digit.into()));
                number = more.ok_or_else(damaged)?;
            }
        };
        let (mut parts, mut end) = (Vec::new(), 0u64);
        for _ in 0..number()? {
            let (start, long) = (number()?, number()?);
            let ends = start.checked_add(long).filter(|&ends| ends <= size);
            if start < end || parts.len() == MOST {
                return Err(damaged());
            }
            end = ends.ok_or_else(damaged)?;
            parts.push((start, long));
        }
        // The list takes whole blocks.
        let rest = (512 - read % 512) % 512;
        io::copy(&mut from.by_ref().take(rest), &mut io::sink())?;
        let (parts, part) = (parts.into_iter(), (0, 0));
        Ok(Self {
            from,
            parts,
            part,
            at: 0,
            size,
        })
    }
}

impl<R: Read> Read for Filled<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.part.0 + self.part.1 && self.at < self.size {
            // After the last there is a hole to the end.
            self.part = self.parts.next().unwrap_or((self.size, 0));
        }
        let (start, long) = self.part;
        let hole = self.at < start;
        let most = if hole { start } else { start + long } - self.at;
        let most = usize::try_from(most).map_or(into.len(), |most| most.min(into.len()));
        let into = &mut into[..most];
        let read = if hole {
            into.fill(0);
            most
        } else {
            self.from.read(into)?
        };
        if read == 0 && most > 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.at += read as u64;
        Ok(read)
    }
}

enum Archive {
    Zip(Box<Zip>),
    Tar(Tar),
}

/// Opens it as what it is, whatever it is called.
fn open(archive: &Path) -> io::Result<Archive> {
    let mut file = BufReader::new(File::open(archive)?);
    let mut start = Vec::new();
    file.by_ref().take(6).read_to_end(&mut start)?;
    file.rewind()?;
    let from: Box<dyn Read> = match &start[..] {
        [b'P', b'K', ..] => return Ok(Archive::Zip(Box::new(zip::ZipArchive::new(file)?))),
        [0x1F, 0x8B, ..] => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        [0xFD, b'7', b'z', b'X', b'Z', 0] => {
            // As much as `xz -9` asks for, and some more.
            let most_kb = 256 * 1024;
            Box::new(lzma_rust2::XzReader::new_mem_limit(file, true, most_kb))
        }
        [0x28, 0xB5, 0x2F, 0xFD, ..] | [0x50..=0x5F, 0x2A, 0x4D, 0x18, ..] => Box::new(Zstd {
            file,
            decoder: FrameDecoder::new(),
        }),
        _ => Box::new(file),
    };
    let left = Rc::new(Cell::new(AHEAD));
    let metered = Metered {
        from,
        left: Rc::clone(&left),
    };
    let tar = tar::Archive::new(metered);
    Ok(Archive::Tar(Tar { tar, left }))
}

fn index_zip(mut zip: Zip) -> io::Result<Index> {
    let mut index = Index::default();
    for at in 0..zip.len() {
        let item = zip.by_index_data(at)?;
        let name = PathBuf::from(&*item.name()?);
        let (folder, link) = (item.is_dir(), item.is_symlink());
        let modified = item.last_modified().and_then(|at| {
            let at = chrono::NaiveDateTime::try_from(at).ok()?;
            let at = at.and_local_timezone(chrono::Local).earliest()?;
            Some(SystemTime::from(at))
        });
        let (size, mode) = (item.size(), item.unix_mode());
        let kind = if folder {
            Kind::Folder
        } else if link {
            // Where it leads is what is in it. Locked, it is not known.
            let mut to = String::new();
            let read = zip.by_index(at).map_err(io::Error::from);
            let _ = read.and_then(|file| file.take(4096).read_to_string(&mut to));
            Kind::Link(to.into())
        } else {
            Kind::File
        };
        let item = Item {
            kind,
            size,
            modified,
            mode,
            at,
        };
        index.add(&name, item)?;
    }
    Ok(index)
}

fn index_tar(tar: Tar) -> io::Result<Index> {
    use tar::EntryType;
    let mut index = Index::default();
    tar.each(|at, entry| {
        let on = Ok(ControlFlow::Continue(()));
        let holed = Holed::of(entry)?;
        let (mut name, mut size) = (entry.path()?.into_owned(), entry.size());
        if let Some(holed) = holed {
            size = holed.size;
            name = holed.name.unwrap_or(name);
        }
        let link =
            || -> io::Result<PathBuf> { Ok(entry.link_name()?.unwrap_or_default().into_owned()) };
        let mut at = at;
        let kind = match entry.header().entry_type() {
            EntryType::Directory => Kind::Folder,
            EntryType::Symlink => Kind::Link(link()?),
            // Another name for a file that came before it.
            EntryType::Link => {
                let first = tame(&link()?).and_then(|first| index.0.get(&first));
                let Some(first) = first.filter(|it| it.kind == Kind::File) else {
                    return on;
                };
                (at, size) = (first.at, first.size);
                Kind::File
            }
            EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
                // As it was said before there was a word for it.
                if entry.path_bytes().ends_with(b"/") {
                    Kind::Folder
                } else {
                    Kind::File
                }
            }
            // Devices and pipes, which are of no use outside the machine.
            _ => return on,
        };
        // After the year 9999 there is nothing to write the date with.
        let seconds = entry.header().mtime().ok();
        let seconds = seconds.filter(|&s| s < 253_402_300_800);
        let item = Item {
            kind,
            size,
            modified: seconds.map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s)),
            mode: entry.header().mode().ok(),
            at,
        };
        index.add(&name, item)?;
        on
    })?;
    Ok(index)
}

/// Takes what is at a place in an archive, and says whether to go on.
type See<'a> = dyn FnMut(usize, io::Result<&mut dyn Read>) -> ControlFlow<()> + 'a;

/// Goes through an archive once, and has `see` read what is at the places
/// `wanted`, in the order they come. Others may be shown to it on the way.
pub fn each(archive: &Path, wanted: &BTreeSet<usize>, see: &mut See<'_>) -> io::Result<()> {
    match open(archive)? {
        Archive::Zip(mut zip) => {
            for &at in wanted {
                let locked = zip.by_index_data(at).is_ok_and(|file| file.encrypted());
                let on = match zip.by_index(at) {
                    Err(_) if locked => {
                        let said = "it has a password, and Skuff cannot ask for one";
                        see(at, Err(io::Error::other(said)))
                    }
                    Ok(mut file) => see(at, Ok(&mut file)),
                    Err(e) => see(at, Err(e.into())),
                };
                if on.is_break() {
                    break;
                }
            }
        }
        Archive::Tar(tar) => {
            let Some(&last) = wanted.last() else {
                return Ok(());
            };
            tar.each(|at, entry| {
                let on = match Holed::of(entry)?.filter(|_| wanted.contains(&at)) {
                    None => see(at, Ok(entry)),
                    Some(holed) if holed.known => match Filled::new(entry, holed.size) {
                        Ok(mut filled) => see(at, Ok(&mut filled)),
                        Err(e) => see(at, Err(e)),
                    },
                    Some(_) => see(at, Err(io::Error::other("it is packed in an old way"))),
                };
                Ok(if at == last {
                    ControlFlow::Break(())
                } else {
                    on
                })
            })?;
        }
    }
    Ok(())
}

/// What zstd packed. It may be in pieces, one after the other, and the decoder
/// stops at the end of the first as if that were all.
struct Zstd {
    file: BufReader<File>,
    decoder: FrameDecoder,
}

impl Read for Zstd {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        while self.decoder.can_collect() == 0 {
            if !self.decoder.is_finished() {
                let some = BlockDecodingStrategy::UptoBlocks(1);
                let done = self.decoder.decode_blocks(&mut self.file, some);
                done.map_err(io::Error::other)?;
                continue;
            }
            let said = self.decoder.get_checksum_from_data();
            if said.is_some() && said != self.decoder.get_calculated_checksum() {
                return Err(io::Error::other("it is damaged"));
            }
            if self.file.fill_buf()?.is_empty() {
                return Ok(0);
            }
            match self.decoder.init(&mut self.file) {
                Ok(()) => {}
                // A note for some other program.
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                    length,
                    ..
                })) => {
                    let mut note = self.file.by_ref().take(length.into());
                    io::copy(&mut note, &mut io::sink())?;
                }
                Err(e) => return Err(io::Error::other(e)),
            }
        }
        self.decoder.read(into)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::tab::tests::Scratch;
    use std::io::Write as _;

    /// A tar file with what may be found in one, and what should not be.
    pub fn tar() -> Vec<u8> {
        use tar::EntryType as Is;
        let mut tar = tar::Builder::new(Vec::new());
        let mut add = |kind, name: &str, link: &str, text: &str| {
            let mut head = tar::Header::new_gnu();
            head.set_entry_type(kind);
            // As it is: the library would not write some of these.
            head.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            head.as_gnu_mut().unwrap().linkname[..link.len()].copy_from_slice(link.as_bytes());
            head.set_mode(if kind == Is::Directory { 0o555 } else { 0o4750 });
            head.set_mtime(1_000_000_000);
            head.set_size(text.len() as u64);
            head.set_cksum();
            tar.append(&head, text.as_bytes()).unwrap();
        };
        add(Is::Regular, "./top.txt", "", "old");
        add(Is::Directory, "docs/", "", "");
        add(Is::Regular, "docs/a.txt", "", "from the archive");
        add(Is::Regular, "deep/er/b.txt", "", "b");
        add(Is::Link, "docs/again.txt", "docs/a.txt", "");
        add(Is::Symlink, "docs/link", "/etc/passwd", "");
        add(Is::Fifo, "docs/pipe", "", "");
        add(Is::Regular, "../../out.txt", "", "out");
        add(Is::Regular, "/abs.txt", "", "abs");
        add(Is::Regular, "top.txt", "", "new");
        // A link, and then something behind it: one of them is not so.
        add(Is::Symlink, "trap", "/tmp", "");
        add(Is::Regular, "trap/inside", "", "trapped");
        tar.into_inner().unwrap()
    }

    fn zip() -> Vec<u8> {
        use zip::write::SimpleFileOptions;
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let plain = SimpleFileOptions::default();
        zip.start_file("docs/a.txt", plain.unix_permissions(0o640))
            .unwrap();
        zip.write_all("from the archive".repeat(99).as_bytes())
            .unwrap();
        zip.start_file("../out.txt", plain).unwrap();
        zip.add_directory("empty/", plain).unwrap();
        zip.add_symlink("link", "docs/a.txt", plain).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn names(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = crate::folder::read(path)
            .unwrap()
            .into_iter()
            .map(|e| e.label + if e.folder { "/" } else { "" })
            .collect();
        names.sort();
        names
    }

    fn text(path: &Path) -> String {
        let (archive, inside) = holding(path).unwrap();
        let at = index(&archive).unwrap().get(&inside).unwrap().at;
        let mut text = String::new();
        let mut see = |on, file: io::Result<&mut dyn Read>| {
            if on == at {
                file.unwrap().read_to_string(&mut text).unwrap();
            }
            ControlFlow::Continue(())
        };
        each(&archive, &[at].into(), &mut see).unwrap();
        text
    }

    #[test]
    fn every_kind_is_a_folder_of_what_is_in_it_and_nothing_leads_out() {
        let scratch = Scratch::new("archive");
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        gzip.write_all(&tar()).unwrap();
        // In two pieces with a note before each, as some programs pack it.
        let mut zstd = Vec::new();
        for piece in tar().chunks(3000) {
            zstd.extend([0x50, 0x2A, 0x4D, 0x18, 3, 0, 0, 0, 1, 2, 3]);
            let level = ruzstd::encoding::CompressionLevel::Fastest;
            zstd.extend(ruzstd::encoding::compress_to_vec(piece, level));
        }
        for (name, bytes) in [
            ("a.tar", tar()),
            ("A.TGZ", gzip.finish().unwrap()),
            ("c.tar.zst", zstd),
        ] {
            let at = scratch.0.join(name);
            fs::write(&at, bytes).unwrap();
            assert_eq!(
                names(&at),
                ["abs.txt", "deep/", "docs/", "top.txt", "trap/"]
            );
            assert_eq!(names(&at.join("docs")), ["a.txt", "again.txt", "link"]);
            assert_eq!(names(&at.join("trap")), ["inside"]);
            assert_eq!(text(&at.join("docs/again.txt")), "from the archive");
            assert_eq!(text(&at.join("top.txt")), "new", "the last one counts");
            let gone = crate::folder::read(&at.join("none")).unwrap_err();
            assert_eq!(gone.kind(), io::ErrorKind::NotFound);
            assert!(crate::folder::read(&at.join("top.txt")).is_err());
        }
        let at = scratch.0.join("d.zip");
        fs::write(&at, zip()).unwrap();
        assert_eq!(names(&at), ["docs/", "empty/", "link"]);
        assert_eq!(text(&at.join("docs/a.txt")).len(), 16 * 99);
        let index = index(&at).unwrap();
        let link = index.get(Path::new("link")).unwrap();
        assert_eq!(link.kind, Kind::Link("docs/a.txt".into()));
        let at = scratch.0.join("e.txz");
        fs::write(&at, include_bytes!("fixtures/one.tar.xz")).unwrap();
        assert_eq!(text(&at.join("in/x.txt")), "xz");
        // Written anew it is read anew.
        fs::write(&at, tar()).unwrap();
        assert!(names(&at).contains(&"docs/".to_owned()));
    }

    #[test]
    fn a_file_with_holes_is_as_it_was() {
        let scratch = Scratch::new("holes");
        let at = scratch.0.join("a.tar");
        let write = |list: &str, major: &[u8]| {
            let mut tar = tar::Builder::new(Vec::new());
            let said: [(&str, &[u8]); 3] = [
                ("GNU.sparse.major", major),
                ("GNU.sparse.name", b"in/holes"),
                ("GNU.sparse.realsize", b"12"),
            ];
            tar.append_pax_extensions(said).unwrap();
            let mut packed = list.as_bytes().to_vec();
            packed.resize(512, 0);
            packed.extend(b"abcde");
            let mut head = tar::Header::new_ustar();
            head.set_size(packed.len() as u64);
            tar.append_data(&mut head, "GNUSparseFile.0/holes", &packed[..])
                .unwrap();
            fs::write(&at, tar.into_inner().unwrap()).unwrap();
        };
        let file = at.join("in/holes");
        write("2\n1\n3\n6\n2\n", b"1");
        assert_eq!(names(&at), ["in/"]);
        assert_eq!(text(&file), "\0abc\0\0de\0\0\0\0");
        assert_eq!(
            crate::folder::read(&at.join("in")).unwrap()[0].size,
            Some(12)
        );
        write("2\n0\n5\n12\n0\n", b"1");
        assert_eq!(text(&file), "abcde\0\0\0\0\0\0\0");
        write("0\n", b"1");
        assert_eq!(text(&file), "\0".repeat(12));
        // One that says what cannot be is not half read.
        for (list, major) in [
            ("2\n6\n2\n1\n3\n", b"1"),
            ("1\n11\n3\n", b"1"),
            ("x\n", b"1"),
            ("99999999999999999999999\n", b"1"),
            ("1\n0\n5\n", b"0"),
        ] {
            write(list, major);
            let at_0 = index(&at).unwrap().get(Path::new("in/holes")).unwrap().at;
            let mut failed = false;
            let mut see = |on, file: io::Result<&mut dyn Read>| {
                failed |= on == at_0 && file.is_err();
                ControlFlow::Continue(())
            };
            each(&at, &[at_0].into(), &mut see).unwrap();
            assert!(failed, "{list}");
        }
    }

    #[test]
    fn only_a_file_with_such_a_name_is_one() {
        let scratch = Scratch::new("named");
        let dir = scratch.0.join("folder.zip");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("in.tar"), tar()).unwrap();
        assert_eq!(split(&dir), None);
        assert_eq!(split(&scratch.0.join("note.txt")), None);
        assert_eq!(split(&scratch.0.join("gone.zip/x")), None);
        let at = dir.join("in.tar");
        assert_eq!(split(&at), Some((at.clone(), "".into())));
        assert_eq!(holding(&at), None);
        let inner = at.join("docs/b.zip/c");
        assert_eq!(holding(&inner), Some((at, "docs/b.zip/c".into())));
        assert!(!is_named(Path::new("/x/.zip")));
    }

    #[test]
    fn what_is_damaged_is_an_error_and_not_half_a_list() {
        let scratch = Scratch::new("damaged");
        let at = scratch.0.join("a.tgz");
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        gzip.write_all(&tar()).unwrap();
        let bytes = gzip.finish().unwrap();
        fs::write(&at, &bytes[..bytes.len() / 2]).unwrap();
        assert!(crate::folder::read(&at).is_err());
        for junk in [
            &b"PK\x03\x04"[..],
            b"not an archive at all",
            b"\xFD7zXZ\0no",
        ] {
            fs::write(&at, junk.repeat(99)).unwrap();
            assert!(crate::folder::read(&at).is_err());
        }
        // A name that is longer than any, and would be read whole. A file that
        // is as long is none of that.
        for (kind, good) in [(b'L', false), (b'x', false), (b'0', true)] {
            let mut tar = tar::Builder::new(Vec::new());
            let mut head = tar::Header::new_gnu();
            head.set_path("long").unwrap();
            head.set_entry_type(tar::EntryType::new(kind));
            head.set_size(3 * AHEAD);
            head.set_cksum();
            tar.append(&head, io::repeat(b'a').take(3 * AHEAD)).unwrap();
            head.set_entry_type(tar::EntryType::Regular);
            head.set_size(0);
            tar.append_data(&mut head, "x", io::empty()).unwrap();
            fs::write(&at, tar.into_inner().unwrap()).unwrap();
            assert_eq!(crate::folder::read(&at).is_ok(), good);
        }
    }
}
