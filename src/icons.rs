//! What files, places and buttons look like: drawn, so that they are the same
//! on every machine, and take the theme's colours.

use std::path::Path;

use denise::Role;
use denise::icon::{Icon, Shape};

use crate::folder::Entry;

const PAGE: Shape = Shape::fore(&[(20, 6), (60, 6), (82, 28), (82, 94), (20, 94)]);
const FOLD: Shape = Shape::back(&[(55, 6), (60, 6), (60, 28), (82, 28), (82, 33), (55, 33)]);

pub static FOLDER: Icon = Icon::new(&[
    Shape::fore(&[
        (6, 22),
        (12, 16),
        (38, 16),
        (48, 26),
        (88, 26),
        (94, 32),
        (94, 80),
        (88, 86),
        (12, 86),
        (6, 80),
    ]),
    Shape::back(&[(6, 37), (94, 37), (94, 42), (6, 42)]),
]);
static FILE: Icon = Icon::new(&[PAGE, FOLD]);
static TEXT: Icon = Icon::new(&[
    PAGE,
    FOLD,
    Shape::back(&[(31, 45), (71, 45), (71, 51), (31, 51)]),
    Shape::back(&[(31, 59), (71, 59), (71, 65), (31, 65)]),
    Shape::back(&[(31, 73), (57, 73), (57, 79), (31, 79)]),
]);
static DOCUMENT: Icon = Icon::new(&[
    PAGE,
    FOLD,
    Shape::back(&[(31, 45), (71, 45), (71, 63), (31, 63)]),
    Shape::back(&[(31, 73), (71, 73), (71, 79), (31, 79)]),
]);
static CODE: Icon = Icon::new(&[
    PAGE,
    FOLD,
    Shape::back(&[(43, 46), (49, 52), (40, 62), (49, 72), (43, 78), (28, 62)]),
    Shape::back(&[(59, 46), (74, 62), (59, 78), (53, 72), (62, 62), (53, 52)]),
]);
pub static IMAGE: Icon = Icon::new(&[
    Shape::fore(&[(6, 16), (94, 16), (94, 84), (6, 84)]),
    Shape::back(&[(14, 24), (86, 24), (86, 76), (14, 76)]),
    Shape::fore(&[(16, 76), (39, 42), (54, 62), (64, 51), (84, 76)]),
    Shape::fore(&[
        (66, 31),
        (71, 33),
        (73, 38),
        (71, 43),
        (66, 45),
        (61, 43),
        (59, 38),
        (61, 33),
    ]),
]);
pub static AUDIO: Icon = Icon::new(&[
    Shape::fore(&[
        (34, 18),
        (86, 8),
        (86, 68),
        (77, 68),
        (77, 28),
        (43, 35),
        (43, 80),
        (34, 80),
    ]),
    Shape::fore(&[
        (28, 68),
        (38, 70),
        (43, 78),
        (38, 88),
        (26, 91),
        (16, 88),
        (12, 80),
        (17, 71),
    ]),
    Shape::fore(&[
        (71, 56),
        (81, 58),
        (86, 66),
        (81, 76),
        (69, 79),
        (59, 76),
        (55, 68),
        (60, 59),
    ]),
]);
pub static VIDEO: Icon = Icon::new(&[
    Shape::fore(&[
        (12, 16),
        (88, 16),
        (94, 22),
        (94, 78),
        (88, 84),
        (12, 84),
        (6, 78),
        (6, 22),
    ]),
    Shape::back(&[(39, 32), (69, 50), (39, 68)]),
]);
static ARCHIVE: Icon = Icon::new(&[
    Shape::fore(&[(6, 14), (94, 14), (94, 34), (6, 34)]),
    Shape::fore(&[(12, 40), (88, 40), (88, 88), (12, 88)]),
    Shape::back(&[(37, 50), (63, 50), (63, 58), (37, 58)]),
]);
static PROGRAM: Icon = Icon::new(&[
    Shape::fore(&[
        (12, 14),
        (88, 14),
        (94, 20),
        (94, 80),
        (88, 86),
        (12, 86),
        (6, 80),
        (6, 20),
    ]),
    Shape::back(&[(26, 32), (46, 50), (26, 68), (20, 62), (33, 50), (20, 38)]),
    Shape::back(&[(50, 62), (76, 62), (76, 70), (50, 70)]),
]);

pub static HOME: Icon = Icon::new(&[
    Shape::fore(&[(50, 8), (96, 48), (90, 55), (50, 20), (10, 55), (4, 48)]),
    Shape::fore(&[
        (50, 27),
        (82, 55),
        (82, 90),
        (60, 90),
        (60, 64),
        (40, 64),
        (40, 90),
        (18, 90),
        (18, 55),
    ]),
]);
pub static DESKTOP: Icon = Icon::new(&[
    Shape::fore(&[(6, 14), (94, 14), (94, 70), (6, 70)]),
    Shape::back(&[(14, 22), (86, 22), (86, 62), (14, 62)]),
    Shape::fore(&[
        (42, 70),
        (58, 70),
        (58, 80),
        (72, 80),
        (72, 88),
        (28, 88),
        (28, 80),
        (42, 80),
    ]),
]);
pub static DOWNLOAD: Icon = Icon::new(&[
    Shape::fore(&[
        (42, 8),
        (58, 8),
        (58, 40),
        (76, 40),
        (50, 68),
        (24, 40),
        (42, 40),
    ]),
    Shape::fore(&[
        (8, 62),
        (18, 62),
        (18, 82),
        (82, 82),
        (82, 62),
        (92, 62),
        (92, 92),
        (8, 92),
    ]),
]);
pub static PAPERS: Icon = Icon::new(&[
    PAGE,
    FOLD,
    Shape::back(&[(31, 45), (71, 45), (71, 51), (31, 51)]),
    Shape::back(&[(31, 59), (71, 59), (71, 65), (31, 65)]),
]);
pub static DRIVE: Icon = Icon::new(&[
    Shape::fore(&[(22, 18), (78, 18), (94, 54), (94, 84), (6, 84), (6, 54)]),
    Shape::back(&[(6, 54), (94, 54), (94, 59), (6, 59)]),
    Shape::back(&[(70, 68), (82, 68), (82, 75), (70, 75)]),
]);

pub static TRASH: Icon = Icon::new(&[
    Shape::fore(&[
        (38, 6),
        (62, 6),
        (62, 14),
        (88, 14),
        (88, 24),
        (12, 24),
        (12, 14),
        (38, 14),
    ]),
    Shape::fore(&[(18, 30), (82, 30), (76, 94), (24, 94)]),
    Shape::back(&[(36, 40), (43, 40), (45, 84), (38, 84)]),
    Shape::back(&[(57, 40), (64, 40), (62, 84), (55, 84)]),
]);

pub static BACK: Icon = Icon::new(&[Shape::fore(&[
    (60, 14),
    (71, 25),
    (46, 50),
    (71, 75),
    (60, 86),
    (24, 50),
])]);
pub static FORWARD: Icon = Icon::new(&[Shape::fore(&[
    (40, 14),
    (76, 50),
    (40, 86),
    (29, 75),
    (54, 50),
    (29, 25),
])]);
pub static UP: Icon = Icon::new(&[Shape::fore(&[
    (50, 24),
    (86, 60),
    (75, 71),
    (50, 46),
    (25, 71),
    (14, 60),
])]);
pub static LIST: Icon = Icon::new(&[
    Shape::fore(&[(12, 18), (24, 18), (24, 30), (12, 30)]),
    Shape::fore(&[(34, 18), (88, 18), (88, 30), (34, 30)]),
    Shape::fore(&[(12, 44), (24, 44), (24, 56), (12, 56)]),
    Shape::fore(&[(34, 44), (88, 44), (88, 56), (34, 56)]),
    Shape::fore(&[(12, 70), (24, 70), (24, 82), (12, 82)]),
    Shape::fore(&[(34, 70), (88, 70), (88, 82), (34, 82)]),
]);
pub static GRID: Icon = Icon::new(&[
    Shape::fore(&[(12, 12), (44, 12), (44, 44), (12, 44)]),
    Shape::fore(&[(56, 12), (88, 12), (88, 44), (56, 44)]),
    Shape::fore(&[(12, 56), (44, 56), (44, 88), (12, 88)]),
    Shape::fore(&[(56, 56), (88, 56), (88, 88), (56, 88)]),
]);
pub static MENU: Icon = Icon::new(&[
    Shape::fore(&[(12, 20), (88, 20), (88, 31), (12, 31)]),
    Shape::fore(&[(12, 45), (88, 45), (88, 56), (12, 56)]),
    Shape::fore(&[(12, 70), (88, 70), (88, 81), (12, 81)]),
]);

pub static CLOSE: Icon = Icon::new(&[Shape::fore(&[
    (26, 16),
    (50, 40),
    (74, 16),
    (84, 26),
    (60, 50),
    (84, 74),
    (74, 84),
    (50, 60),
    (26, 84),
    (16, 74),
    (40, 50),
    (16, 26),
])]);

/// What an entry is drawn as, and in which of the theme's colours. By the
/// ending of its name: looking inside every file is slow on a slow disk.
pub fn of(entry: &Entry) -> (&'static Icon, Role) {
    if entry.folder {
        return (&FOLDER, Role::Primary);
    }
    let ending = Path::new(&entry.label).extension().unwrap_or_default();
    match ending.to_string_lossy().to_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tif" | "tiff" | "avif"
        | "heic" | "ico" | "raw" | "xcf" | "psd" => (&IMAGE, Role::Success),
        "mp3" | "flac" | "ogg" | "oga" | "opus" | "wav" | "m4a" | "aac" | "mid" | "aif"
        | "aiff" | "wma" => (&AUDIO, Role::Secondary),
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "mpg" | "mpeg" | "ogv" | "wmv" => {
            (&VIDEO, Role::Accent)
        }
        "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "apk" | "deb"
        | "rpm" | "iso" | "img" | "dmg" | "jar" | "cpio" | "pkg" => (&ARCHIVE, Role::Warning),
        "pdf" => (&DOCUMENT, Role::Error),
        "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp"
        | "epub" | "pages" | "numbers" | "key" => (&DOCUMENT, Role::Info),
        "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "py" | "js" | "ts" | "jsx" | "tsx" | "go"
        | "java" | "kt" | "swift" | "rb" | "php" | "cs" | "lua" | "zig" | "html" | "css"
        | "xml" | "json" | "toml" | "yaml" | "yml" | "sql" | "diff" | "patch" => {
            (&CODE, Role::Info)
        }
        "sh" | "bash" | "zsh" | "fish" | "exe" | "bat" | "cmd" | "ps1" | "appimage" | "app"
        | "msi" | "run" => (&PROGRAM, Role::Success),
        "txt" | "md" | "log" | "csv" | "conf" | "cfg" | "ini" | "org" | "rst" | "tex"
        | "desktop" => (&TEXT, Role::BaseContent),
        _ => (&FILE, Role::BaseContent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_drawn_as_what_its_name_says_and_a_folder_as_a_folder() {
        let drawn = |name: &str, folder| {
            of(&Entry {
                name: name.into(),
                label: name.into(),
                folder,
                size: None,
                modified: None,
                line: None,
                hidden: false,
                was: None,
            })
            .0
        };
        assert_eq!(drawn("holiday.JPG", false), &IMAGE);
        assert_eq!(drawn("backup.tar.gz", false), &ARCHIVE);
        assert_eq!(drawn("photos.zip", true), &FOLDER);
        assert_eq!(drawn("Makefile", false), &FILE);
        assert_eq!(drawn(".png", false), &FILE, "a hidden file, and no ending");
    }
}
