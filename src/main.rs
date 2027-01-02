//! Skuff: a file browser drawn with DeniseUI.
//!
//! `app.rs` is the browser; this is the command line and the two ways of
//! showing it, one of which is chosen when it is built (see `Cargo.toml`).

mod app;
mod archive;
mod clipboard;
#[cfg(all(feature = "console", target_os = "linux"))]
mod console;
mod crumbs;
mod drives;
mod folder;
mod icons;
mod opener;
mod ops;
mod places;
mod preview;
mod programs;
mod search;
mod tab;
mod trash;
#[cfg(all(feature = "window", not(all(feature = "console", target_os = "linux"))))]
mod window;

use std::path::PathBuf;
use std::process::ExitCode;

use app::App;
#[cfg(all(feature = "console", target_os = "linux"))]
use console::run;
use denise::Size;
use denise_text::{GlyphSource, TrueTypeSource};
#[cfg(all(feature = "window", not(all(feature = "console", target_os = "linux"))))]
use window::run;

#[cfg(not(any(feature = "window", all(feature = "console", target_os = "linux"))))]
compile_error!("nothing to draw on: build with the `window` feature, or on Linux with `console`");

const USAGE: &str = "\
usage: skuff [FOLDER]

Shows FOLDER, or the home folder.

  Enter, double-click   open a folder or an archive, or a file in its own program
  Ctrl+Enter            open with another program
  Space                 look at it, and then at the next with the arrows;
                        Space or Escape closes, PageDown reads on in a text
  Backspace, Alt+Up     the folder above
  Alt+Left, Alt+Right   back and forward
  any letter, Ctrl+F    filter by name; Escape clears it
  Ctrl+Shift+F          search the folders below by name, and pressed again by
                        what is in the files; Escape leaves, and Shift+Enter
                        shows what was found in its folder
  Ctrl+L                type a path
  Ctrl+T, W, Tab        new tab, close it, the next one
  F3, F6                two panes, the other pane
  Ctrl+1, 2, 3          sort by name, size, date; again to turn it round
  Ctrl+H                show hidden files
  Ctrl+G                a grid, or a list
  F5                    read the folder again
  Ctrl+Q                quit

  Shift, Ctrl           with a click or an arrow: choose several; Ctrl+A all
  Ctrl+C, X, V          copy, cut, paste, to and from other programs too
  Shift+F5, Shift+F6    copy or move to the other pane
  drag                  move, or to another drive copy; Ctrl copies and Shift
                        moves (on a Mac Option and Cmd), Escape lets go;
                        on Wayland to and from other programs too
  F2                    rename; with several chosen, all of them at once
  Ctrl+Shift+N          new folder
  Delete                to the trash; with Shift, for good, after asking
  Ctrl+Z                take back the last thing done

  “Trash”, at the side on Linux, shows what was thrown away. Shift+Enter puts it
  back where it was, Delete deletes it for good, after asking, and “Empty the
  trash” is in the menu.

  Drives that are plugged in are at the side on Linux, where udisks2 is. Going
  to one opens it; “Eject”, in the menu and on the secondary button, lets
  go of it so that it can be taken out.

  --snapshot FILE.ppm   draw one picture of it and leave";

fn main() -> ExitCode {
    let mut folder: Option<PathBuf> = None;
    let mut snapshot: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("skuff {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--snapshot") if snapshot.is_none() => match args.next() {
                Some(file) => snapshot = Some(file.into()),
                None => return misused(),
            },
            Some(option) if option.starts_with('-') => return misused(),
            _ if folder.is_none() => folder = Some(arg.into()),
            _ => return misused(),
        }
    }
    let start = folder.or_else(places::home).unwrap_or_else(|| ".".into());
    // Absolute, so that there is a way up from it.
    let start = std::path::absolute(&start).unwrap_or(start);
    let start = Start { folder: start };
    let done = match snapshot {
        Some(file) => draw_once(start, &file).map_err(Into::into),
        None => run(start),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skuff: {e}");
            ExitCode::FAILURE
        }
    }
}

fn misused() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// What is known before the size of the screen is.
pub struct Start {
    folder: PathBuf,
}

impl Start {
    pub fn build(self, size: Size, scale: f32) -> App {
        let theme = alpymist_theme::load();
        for problem in &theme.problems {
            eprintln!("theme {problem}");
        }
        let theme = theme.file;
        let mut app = App::new(size, scale, &self.folder, theme.denise(), theme.font_size);
        match face(&theme.font) {
            Some(face) => app.set_font(face),
            None => eprintln!("no font found; writing with the built-in one"),
        }
        app
    }
}

/// A plain sans-serif on systems that do not have the theme's: DejaVu,
/// Liberation or Noto where Alpine, Debian, Arch and Fedora keep them, and
/// what macOS and Windows come with.
const FACES: [&str; 12] = [
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
];

/// The theme's font, or the first of the others that is there and can be read.
fn face(wanted: &str) -> Option<Box<dyn GlyphSource>> {
    std::iter::once(wanted).chain(FACES).find_map(|path| {
        let bytes = std::fs::read(path).ok()?;
        match TrueTypeSource::from_vec(path, bytes) {
            Ok(face) => Some(Box::new(face) as Box<dyn GlyphSource>),
            Err(e) => {
                eprintln!("font {path}: {e}");
                None
            }
        }
    })
}

/// Draws the browser into a picture, with no screen at all.
fn draw_once(start: Start, file: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write as _;

    let size = Size::new(1100, 640);
    let mut app = start.build(size, 1.0);
    app.ui.show_cursor(false);
    while app.is_loading() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.update(&[], 0);
    }
    // The drives say how full they are at once, or are not worth waiting for.
    std::thread::sleep(std::time::Duration::from_millis(50));
    app.update(&[], 0);
    let mut pixels = vec![0u32; size.width as usize * size.height as usize];
    let mut frame = denise::Frame::new(
        &mut pixels,
        size,
        size.width,
        denise::PixelFormat::Xrgb8888,
        denise::BufferAge::Undefined,
    )
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    app.ui.paint(&mut frame);
    let mut out = std::io::BufWriter::new(std::fs::File::create(file)?);
    write!(out, "P6\n{} {}\n255\n", size.width, size.height)?;
    for pixel in pixels {
        let [_, r, g, b] = pixel.to_be_bytes();
        out.write_all(&[r, g, b])?;
    }
    out.flush()
}
