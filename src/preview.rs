//! A look inside a file without opening it: a picture, the beginning of a text,
//! or what is in a folder.

use std::fs::File;
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::path::Path;

use denise::Size;

use crate::archive::{self, Kind};
use crate::folder::{self, View, name_of, printable};

/// How much of a text is read.
const TEXT: u64 = 256 * 1024;
/// How long a line of it may be: all of a line is measured to draw it, and there
/// are files that are one.
const LINE: usize = 1000;
/// The largest picture that is read, in bytes.
const PICTURE: u64 = 128 * 1024 * 1024;
/// How many names are shown of a folder.
const NAMES: usize = 1000;

pub struct Preview {
    pub name: String,
    /// How large it is and when it was changed, and what there is to say of its
    /// kind.
    pub details: String,
    pub what: What,
}

#[derive(Debug, PartialEq)]
pub enum What {
    /// No larger than the room there was for it.
    Picture(Vec<u32>, Size),
    Text(String),
    /// Nothing to show, and why.
    Nothing(String),
}

/// Looks at `path`, for showing where there are `room` pixels. Slow: it may be a
/// large file, and on a slow disk.
pub fn look(path: &Path, room: Size) -> Preview {
    let mut details = Vec::new();
    let what = inside(path, room, &mut details);
    Preview {
        name: name_of(path),
        what: what.unwrap_or_else(|e| What::Nothing(format!("It cannot be read: {e}"))),
        details: details.join("  ·  "),
    }
}

fn inside(path: &Path, room: Size, details: &mut Vec<String>) -> io::Result<What> {
    if let Some((archive, inside)) = archive::holding(path) {
        let index = archive::index(&archive)?;
        let item = index.get(&inside)?;
        let changed = item.modified.map(folder::when);
        if item.kind == Kind::File {
            details.push(folder::size(item.size));
        }
        details.extend(changed);
        return match &item.kind {
            Kind::Folder => names(path, details),
            Kind::Link(to) => {
                let to = printable(&to.to_string_lossy());
                Ok(What::Nothing(format!("This is a link to {to}")))
            }
            Kind::File => {
                let mut seen = Err(io::ErrorKind::NotFound.into());
                archive::each(&archive, &[item.at].into(), &mut |at, file| {
                    if at != item.at {
                        return ControlFlow::Continue(());
                    }
                    seen = file.and_then(|file| contents(file, item.size, room, details));
                    ControlFlow::Break(())
                })?;
                seen
            }
        };
    }
    let about = std::fs::metadata(path)?;
    let changed = about.modified().ok().map(folder::when);
    if about.is_dir() {
        details.extend(changed);
        return names(path, details);
    }
    details.push(folder::size(about.len()));
    details.extend(changed);
    // Reading a pipe waits for somebody to write to it.
    if !about.is_file() {
        return Ok(What::Nothing("This is not an ordinary file".into()));
    }
    if archive::split(path).is_some() {
        return names(path, details);
    }
    contents(&mut File::open(path)?, about.len(), room, details)
}

/// What there is to see in a file that says it is `long`.
fn contents(
    file: &mut dyn Read,
    long: u64,
    room: Size,
    details: &mut Vec<String>,
) -> io::Result<What> {
    let mut bytes = Vec::new();
    file.take(TEXT).read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Ok(What::Nothing("This file is empty".into()));
    }
    if is_text(&bytes) {
        let cut = long > bytes.len() as u64;
        if cut {
            let read = folder::size(bytes.len() as u64);
            details.insert(0, format!("the first {read}"));
        }
        return Ok(What::Text(text(&bytes, cut)));
    }
    let known: [&[u8]; 4] = [b"\x89PNG", b"\xFF\xD8\xFF", b"GIF8", b"BM"];
    if !known.iter().any(|start| bytes.starts_with(start)) {
        let said = "There is no preview of this kind of file";
        return Ok(What::Nothing(said.into()));
    }
    if long > PICTURE {
        return Ok(What::Nothing("This picture is too large to show".into()));
    }
    file.take(PICTURE).read_to_end(&mut bytes)?;
    Ok(match denise_image::decode(&bytes) {
        Ok(picture) => {
            let (pixels, size) = picture.into_parts();
            details.insert(0, format!("{} × {}", size.width, size.height));
            let (pixels, size) = shrink(pixels, size, room);
            What::Picture(pixels, size)
        }
        Err(denise_image::DecodeError::TooLarge { width, height }) => {
            details.insert(0, format!("{width} × {height}"));
            What::Nothing("This picture is too large to show".into())
        }
        Err(e) => What::Nothing(format!("This picture cannot be shown: {e}")),
    })
}

/// The names in a folder, as they would be shown in it, with a slash after
/// those of folders.
fn names(dir: &Path, details: &mut Vec<String>) -> io::Result<What> {
    let entries = folder::read(dir)?;
    let shown = View::default().arrange(&entries);
    let hidden = entries.len() - shown.len();
    let mut count = match shown.len() {
        1 => "1 item".to_owned(),
        n => format!("{n} items"),
    };
    if hidden > 0 {
        count += &format!(", {hidden} hidden");
    }
    details.insert(0, count);
    if shown.is_empty() {
        return Ok(What::Nothing("There is nothing to see in it".into()));
    }
    let mut names: Vec<String> = shown
        .iter()
        .take(NAMES)
        .map(|&at| &entries[at])
        .map(|e| format!("{}{}", e.label, if e.folder { "/" } else { "" }))
        .collect();
    if shown.len() > NAMES {
        names.push(format!("… and {} more", shown.len() - NAMES));
    }
    Ok(What::Text(names.join("\n")))
}

/// Whether these are written by a person, or for one: nothing in them that only a
/// machine has a use for. What is written otherwise than in UTF-8 passes too.
// shortcut: UTF-16 is not seen as text, unless files from Windows are to be read.
fn is_text(bytes: &[u8]) -> bool {
    let odd = |&b: &u8| b < b'\t' || (b > b'\r' && b < b' ' && b != 0x1B);
    !bytes.iter().any(odd)
}

fn text(bytes: &[u8], cut: bool) -> String {
    let all = String::from_utf8_lossy(bytes);
    // Cut in the middle of a letter, perhaps.
    let all = if cut {
        all.trim_end_matches('\u{FFFD}')
    } else {
        &all
    };
    let lines = all.lines().map(|line| {
        let mut shown: String = line.chars().take(LINE).collect();
        if shown.len() < line.len() {
            shown.push('…');
        }
        printable(&shown.replace('\t', "    "))
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Makes a picture small enough for `room`, where it is not: each pixel the mean
/// of those it stands for. Drawing it at another size would pick one of them.
fn shrink(pixels: Vec<u32>, from: Size, room: Size) -> (Vec<u32>, Size) {
    let (wide, tall) = (from.width as usize, from.height as usize);
    let (most_wide, most_tall) = (room.width.max(1) as usize, room.height.max(1) as usize);
    if wide <= most_wide && tall <= most_tall {
        return (pixels, from);
    }
    let (to_wide, to_tall) = if wide * most_tall >= tall * most_wide {
        (most_wide, (tall * most_wide / wide).max(1))
    } else {
        ((wide * most_tall / tall).max(1), most_tall)
    };
    // What a row or a column of the small one stands for, never nothing.
    let of = |at: usize, all: usize, to: usize| {
        let start = at * all / to;
        start..((at + 1) * all / to).max(start + 1)
    };
    let mut small = Vec::with_capacity(to_wide * to_tall);
    for y in 0..to_tall {
        for x in 0..to_wide {
            let (mut sums, mut count) = ([0u64; 4], 0);
            for row in of(y, tall, to_tall) {
                for pixel in &pixels[row * wide..][of(x, wide, to_wide)] {
                    for (sum, part) in sums.iter_mut().zip(pixel.to_be_bytes()) {
                        *sum += u64::from(part);
                    }
                    count += 1;
                }
            }
            small.push(u32::from_be_bytes(sums.map(|sum| (sum / count) as u8)));
        }
    }
    (small, Size::new(to_wide as u32, to_tall as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Scratch;

    const ROOM: Size = Size::new(100, 50);

    fn said(preview: &Preview) -> &str {
        match &preview.what {
            What::Text(said) | What::Nothing(said) => said,
            What::Picture(..) => "a picture",
        }
    }

    #[test]
    fn a_picture_is_made_to_fit_and_keeps_its_shape() {
        let fit = |w: u32, h: u32| {
            let (pixels, size) = shrink(vec![7; (w * h) as usize], Size::new(w, h), ROOM);
            assert_eq!(pixels.len() as u32, size.width * size.height);
            assert!(pixels.iter().all(|&p| p == 7));
            (size.width, size.height)
        };
        assert_eq!(fit(100, 50), (100, 50));
        assert_eq!(fit(30, 20), (30, 20), "a small one is as it is");
        assert_eq!(fit(400, 100), (100, 25));
        assert_eq!(fit(100, 400), (12, 50));
        assert_eq!(fit(4000, 1), (100, 1));
        assert_eq!(fit(101, 50), (100, 49));
        let (mean, _) = shrink(
            vec![0xFF00_0000, 0xFF10_2030],
            Size::new(2, 1),
            Size::new(1, 1),
        );
        assert_eq!(mean, [0xFF08_1018]);
    }

    #[test]
    fn what_is_in_a_file_says_what_it_is_and_not_its_name() {
        let scratch = Scratch::new("look");
        let at = |name: &str, bytes: &[u8]| {
            let path = scratch.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            look(&path, ROOM)
        };
        // Red, one pixel of it, and uncompressed.
        let mut bmp = b"BM\x3A\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x01\0\0\0\x01\0\0\0".to_vec();
        bmp.extend(b"\x01\0\x18\0");
        bmp.resize(54, 0);
        bmp.extend([0, 0, 255, 0]);
        let red = at("red.txt", &bmp);
        assert_eq!(red.what, What::Picture(vec![0xFFFF_0000], Size::new(1, 1)));
        assert!(
            red.details.starts_with("1 × 1  ·  58 B  ·  "),
            "{}",
            red.details
        );

        assert_eq!(said(&at("a.png", b"BMW\n\tbl\xC3\xA5\r\n")), "BMW\n    blå");
        assert_eq!(said(&at("b", b"")), "This file is empty");
        assert!(said(&at("c.txt", b"\x7FELF\0\0")).starts_with("There is no preview"));
        assert!(said(&at("d.png", b"\x89PNG\r\n\x1a\n")).starts_with("This picture cannot"));
        assert!(said(&look(&scratch.0.join("gone"), ROOM)).starts_with("It cannot be read"));

        let long = at("long", &"å".repeat(200_001).into_bytes());
        assert_eq!(said(&long).chars().count(), LINE + 1);
        assert!(long.details.starts_with("the first 262 kB  ·  400 kB"));
        assert_eq!(text("aå".as_bytes().split_last().unwrap().1, true), "a");
    }

    #[test]
    fn a_folder_shows_its_names_and_a_pipe_is_not_waited_for() {
        let scratch = Scratch::new("look-in");
        let folder = look(&scratch.0, ROOM);
        assert_eq!(said(&folder), "one/\ntwo/\nnote.txt");
        assert!(folder.details.starts_with("3 items, 1 hidden  ·  "));
        let empty = look(&scratch.0.join("two"), ROOM);
        assert_eq!(said(&empty), "There is nothing to see in it");
        #[cfg(unix)]
        {
            let pipe = scratch.0.join("pipe");
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            assert_eq!(said(&look(&pipe, ROOM)), "This is not an ordinary file");
        }
    }
}
