# Skuff

A file browser drawn with [DeniseUI](https://deniseui.eu): in a window on Linux,
macOS and Windows, or straight on the screen of a Linux machine with no desktop.
*Skuff* is Norwegian for a drawer.

**It is young.** It finds, copies, moves, renames, throws away and opens files, and little else.

- Tabs, two panes side by side (<kbd>F3</kbd>), and a list or a grid (<kbd>Ctrl</kbd>+<kbd>G</kbd>)
- A side bar with your folders and drives, and the room left on each
- On Linux, drives that are plugged in are opened when you go to them, encrypted
  ones after asking for the passphrase, and ejected from the menu. udisks2 does
  it, so that has to be installed
- Type to filter; sort by name, size or date
- Search the folders below by name (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>),
  or by what is in the files (the same again), with the first line that has it.
  What is found can be opened, looked at, copied, moved and thrown away like
  anything else, or shown in its folder, and Back leads to the search again
- <kbd>Space</kbd> shows what is in a picture, a text or a folder without opening
  it, and the arrows go on to the next
- Archives open as folders (zip, and tar with gzip, xz or zstd): look at what is
  in one, open it, or copy it out
- Opens files in the program your desktop has for them, or in another you choose
- Copy, move, rename, new folder, trash and undo, by key or by the menu on the
  secondary button; copying goes on while you do something else
- On Linux, *Trash* at the side shows what was thrown away, at home and on every
  disk, by other programs too, and where it was. Put it back, delete it for good,
  or empty the trash, from the menu on the secondary button
- Rename many at once, by replacing a part of their names or by a pattern with
  numbers. Every new name is shown first, and all are given or none
- Files copied or cut here can be pasted in other programs, and theirs here
- Drag files into a folder, the other pane, a step of the path or a place at the
  side; what letting go will do is said beside the pointer
- On Wayland, drag them to other programs too, and theirs here
- Nothing is written over: a name that is taken is asked about, and what is
  replaced goes to the trash
- Folders are read in the background, so a dead network share does not freeze it
- Everything works from the keyboard: `skuff --help` lists the keys
- Wears [Alpymist](https://alpymist.org)'s theme, from `~/.config/alpymist/theme.toml`

## Running it

```sh
cargo run --release                    # a window
cargo run --release -- ~/Documents     # looking at a folder
```

On Linux, for the desktop to list it, and to offer it for opening folders:

```sh
sudo install -Dm755 target/release/skuff /usr/local/bin/skuff
sudo install -Dm644 desktop/skuff.desktop -t /usr/local/share/applications
sudo install -Dm644 desktop/skuff.svg -t /usr/local/share/icons/hicolor/scalable/apps
sudo update-desktop-database /usr/local/share/applications
```

If no program has been chosen for opening folders, this may make it Skuff. To
choose it, or another by its name, for your account only:

```sh
xdg-mime default skuff.desktop inode/directory
```

On a text console, as root or in the `video` and `input` groups:

```sh
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
cargo build --release --no-default-features --features console --target aarch64-unknown-linux-musl
```

That is one static file, which any machine can make: the linker comes with Rust. While it runs, another console cannot be switched to.
An account in `input` can read every key typed on the machine, so think before
adding one.

## What it does not do

- A search is for a word or a part of one as it is written, in small letters or
  large. It shows the first 10 000, does not follow links or look in archives it comes past, and
  leaves out what is hidden until <kbd>Ctrl</kbd>+<kbd>H</kbd>. On a Mac it
  leaves out other programs' own folders in the Library too
- In files it finds plain text, not what is in a PDF, a word processor's file or
  text in UTF-16. Files that are only in a cloud are not fetched for it
- What a search found is renamed one at a time
- Archives are read and never changed, and none is made. One in another is a
  file until it is copied out, and one with a password is only listed
- All of a packed tar file is read to know what is in it, so a big one takes a
  while to open
- A file opened from an archive is a read-only copy, which is thrown away when
  Skuff is closed
- On a bare screen, with no desktop, there is nothing to open files with
- Previews are of PNG, JPEG, GIF and BMP pictures of up to 32 megapixels, and of
  text that is not UTF-16. An animation is shown as its first picture
- *Open with…* does not change which program is the usual one
- What is cut is moved to or from other programs on Wayland only. Elsewhere
  they copy it, and nothing is lost
- On X11, macOS and Windows files are dragged only inside Skuff
- Some Wayland desktops, sway among them, keep the keyboard to themselves during
  a drag. There <kbd>Ctrl</kbd> and <kbd>Shift</kbd> count only if they are
  held before it starts
- On Wayland what was copied can be pasted for as long as Skuff runs
- The trash is the one other file browsers use on Linux. On macOS only for the
  start-up disk, and without Finder's *Put Back*. On Windows it is the recycle
  bin, where a folder's size is not shown, and a stick has none. On those two it
  is the system that shows and empties it, not Skuff
- Dropping something on *Trash* at the side does nothing, and what is in the trash
  is not searched below its top
- On btrfs, what was thrown away in a subvolume that is not mounted by itself is
  in a trash at its top, which is not shown. <kbd>Ctrl</kbd>+<kbd>Z</kbd> still
  takes it back while Skuff is open
- On Linux the machine's own disks are at the side only once something has
  mounted them, and there are no phones and no network places
- Another program's *Show in folder* does not open Skuff where the desktop has
  a file browser that listens for it
- On Windows links are not copied
- Copies keep permissions and times, but not extended attributes
- The room left on a drive is not shown on Windows
- Deleting with <kbd>Shift</kbd> cannot be undone, and there is no redo

## What comes next

1. Dragging to and from other programs on X11, macOS and Windows

## Where things are

| | |
|---|---|
| `src/folder.rs` | Reading a folder, sorting, filtering |
| `src/archive.rs` | What is in an archive, as if it were a folder |
| `src/search.rs` | Looking for a name, or in files, in a folder and all below it |
| `src/tab.rs` | One tab: its history and its background reading |
| `src/ops.rs` | Copying, moving, deleting and undoing, each on a thread of its own |
| `src/clipboard.rs` | What is to be pasted, shared with other programs |
| `src/preview.rs` | What there is to see in a file |
| `src/opener.rs` | Opening files in other programs |
| `src/programs.rs` | Which programs there are to open a file with |
| `src/trash.rs` | The trash: throwing things away |
| `src/trash/shown.rs` | What is in it, and where that was |
| `src/places.rs` | The side bar |
| `src/drives.rs` | Drives that are plugged in: opening and ejecting them |
| `src/crumbs.rs` | The path bar |
| `src/icons.rs` | Every icon, and which file gets which |
| `src/app.rs` | The browser; it does not know what it is drawn on |
| `src/app/drag.rs` | Dragging |
| `src/app/files.rs` | Its dialogs, its menu and what they start |
| `src/app/rename.rs` | New names for several at once |
| `src/app/look.rs` | The preview over the list |
| `src/window.rs`, `src/console.rs` | The two ways of showing it |

`alpymist-theme`, `alpymist-core` and `alpymist-dbus` come from Alpymist's own
repository. The first has to be on the same DeniseUI as Skuff is.

MIT or Apache-2.0.
