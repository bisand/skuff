//! One place being looked at, and the way there.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::folder::{self, Entry, View};

/// Wakes the screen when a folder has been read, where that has to be asked for.
pub static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// How a folder came to be opened, which decides what Back does afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    To,
    Back,
    Forward,
    /// The same folder again.
    Again,
}

struct Loading {
    dir: PathBuf,
    by: Move,
    answer: Receiver<io::Result<(PathBuf, Vec<Entry>)>>,
}

pub struct Tab {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    /// Indices into `entries`, in the order shown.
    pub shown: Vec<usize>,
    pub view: View,
    /// The row chosen, among those shown.
    pub selected: Option<usize>,
    /// The rows marked, which is what is done something to.
    pub marked: Vec<usize>,
    /// Names to mark once the folder has been read again.
    wanted: Vec<OsString>,
    /// The first row on screen.
    pub scroll: usize,
    pub error: Option<String>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    loading: Option<Loading>,
}

impl Tab {
    pub fn new(dir: PathBuf) -> Self {
        let mut tab = Self {
            dir,
            entries: Vec::new(),
            shown: Vec::new(),
            view: View::default(),
            selected: None,
            marked: Vec::new(),
            wanted: Vec::new(),
            scroll: 0,
            error: None,
            back: Vec::new(),
            forward: Vec::new(),
            loading: None,
        };
        tab.again();
        tab
    }

    /// Another tab looking at the same folder in the same way.
    pub fn beside(&self) -> Self {
        let mut tab = Self::new(self.dir.clone());
        tab.view = View {
            filter: String::new(),
            ..self.view.clone()
        };
        tab
    }

    /// The folder's own name, or the whole path for one that has none.
    pub fn title(&self) -> String {
        folder::printable(&self.dir.file_name().map_or_else(
            || self.dir.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        ))
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn go(&mut self, dir: PathBuf) {
        let by = if dir == self.dir {
            Move::Again
        } else {
            Move::To
        };
        self.load(dir, by);
    }

    pub fn again(&mut self) {
        self.load(self.dir.clone(), Move::Again);
    }

    /// Reads the folder again after something has been done in it, and marks
    /// these names if they are there. On its way elsewhere, it is left to go.
    pub fn refresh(&mut self, names: Vec<OsString>) {
        if self.loading.as_ref().is_none_or(|l| l.by == Move::Again) {
            self.wanted = names;
            self.again();
        }
    }

    pub fn up(&mut self) {
        if let Some(parent) = self.dir.parent() {
            self.load(parent.to_path_buf(), Move::To);
        }
    }

    pub fn back(&mut self) {
        if let Some(dir) = self.back.last() {
            self.load(dir.clone(), Move::Back);
        }
    }

    pub fn forward(&mut self) {
        if let Some(dir) = self.forward.last() {
            self.load(dir.clone(), Move::Forward);
        }
    }

    /// Reads `dir` on a thread of its own: a share that has gone away can take
    /// minutes to say so. Until it answers, the tab shows what it did, and
    /// going somewhere else leaves the answer unread.
    fn load(&mut self, dir: PathBuf, by: Move) {
        let (send, answer) = channel();
        let from = dir.clone();
        std::thread::spawn(move || {
            // Nobody there to tell is a tab that has moved on.
            if send.send(read(from, by)).is_ok()
                && let Some(wake) = WAKE.get()
            {
                wake();
            }
        });
        self.error = None;
        self.loading = Some(Loading { dir, by, answer });
    }

    /// Takes up a folder that has been read. Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let Some(loading) = self.loading.as_ref() else {
            return false;
        };
        let answer = match loading.answer.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(answer) => answer,
            Err(TryRecvError::Disconnected) => Err(io::Error::other("reading it was cut short")),
        };
        let Some(Loading { dir, by, .. }) = self.loading.take() else {
            return false;
        };
        match answer {
            Ok((dir, entries)) => self.arrive(dir, by, entries),
            // Still where it was: there is nothing to show of the other place.
            Err(e) => {
                let dir = folder::printable(&dir.to_string_lossy());
                self.error = Some(format!("{dir}: {e}"));
            }
        }
        true
    }

    fn arrive(&mut self, dir: PathBuf, by: Move, entries: Vec<Entry>) {
        // The same row after reading the folder again, and after going up the
        // folder that was come out of.
        let keep = match by {
            Move::Again if self.wanted.is_empty() => self.kept(),
            Move::Again => std::mem::take(&mut self.wanted),
            _ => child_towards(&dir, &self.dir).into_iter().collect(),
        };
        let left = std::mem::replace(&mut self.dir, dir);
        match by {
            Move::To => {
                self.back.push(left);
                self.forward.clear();
            }
            Move::Back => {
                self.back.pop();
                self.forward.push(left);
            }
            Move::Forward => {
                self.forward.pop();
                self.back.push(left);
            }
            Move::Again => {}
        }
        if by != Move::Again {
            self.view.filter.clear();
            self.scroll = 0;
            self.selected = None;
            self.wanted.clear();
        }
        self.entries = entries;
        self.arrange(keep);
    }

    /// Changes what is shown and how, keeping the row chosen if it still is.
    pub fn review(&mut self, change: impl FnOnce(&mut View)) {
        let keep = self.kept();
        change(&mut self.view);
        self.arrange(keep);
    }

    /// The names marked, with the current row's first.
    fn kept(&self) -> Vec<OsString> {
        let rows = self.selected.iter().filter(|row| self.marked.contains(row));
        let rows = rows.chain(&self.marked);
        rows.filter_map(|&row| Some(self.entry(row)?.name.clone()))
            .collect()
    }

    /// Orders the entries, and marks those named `keep` if they are shown.
    fn arrange(&mut self, keep: Vec<OsString>) {
        self.shown = self.view.arrange(&self.entries);
        let first = keep.first().cloned();
        let keep: HashSet<OsString> = keep.into_iter().collect();
        let name = |row: usize| &self.entries[self.shown[row]].name;
        let rows = 0..self.shown.len();
        self.marked = rows.filter(|&row| keep.contains(name(row))).collect();
        self.selected = self
            .marked
            .iter()
            .copied()
            .find(|&row| Some(name(row)) == first.as_ref())
            .or(self.marked.first().copied())
            // Something for the arrow keys to start from: where they were, if
            // what was there is gone.
            .or_else(|| {
                let last = self.shown.len().checked_sub(1)?;
                Some(self.selected.unwrap_or(0).min(last))
            });
        if self.marked.is_empty() {
            self.marked.extend(self.selected);
        }
    }

    /// What is marked, as paths.
    pub fn chosen(&self) -> Vec<PathBuf> {
        let entries = self.marked.iter().filter_map(|&row| self.entry(row));
        entries.map(|e| self.dir.join(&e.name)).collect()
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.entries.get(*self.shown.get(row)?)
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.entry(self.selected?)
    }
}

/// Reads `dir`, or, for a folder that was being looked at and has gone, the
/// nearest one above it that has not.
fn read(mut dir: PathBuf, by: Move) -> io::Result<(PathBuf, Vec<Entry>)> {
    loop {
        match folder::read(&dir) {
            Ok(entries) => return Ok((dir, entries)),
            Err(e) if by == Move::Again && e.kind() == io::ErrorKind::NotFound => {
                if !dir.pop() {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// The name in `above` that leads to `below`, if one does.
fn child_towards(above: &Path, below: &Path) -> Option<OsString> {
    let rest = below.strip_prefix(above).ok()?;
    Some(rest.components().next()?.as_os_str().to_owned())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder of its own for one test, gone when it is dropped.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("skuff-{name}-{}", std::process::id()));
            for inner in ["one/deep", "two"] {
                std::fs::create_dir_all(dir.join(inner)).unwrap();
            }
            std::fs::write(dir.join("note.txt"), "hello").unwrap();
            std::fs::write(dir.join(".hidden"), "").unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn settle(tab: &mut Tab) {
        for _ in 0..500 {
            if !tab.is_loading() {
                return;
            }
            tab.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the folder was never read");
    }

    fn chosen(tab: &Tab) -> &str {
        tab.selected_entry().map_or("", |e| &e.label)
    }

    #[test]
    fn back_and_forward_retrace_the_way_and_up_lands_on_where_it_came_from() {
        let scratch = Scratch::new("history");
        let root = scratch.0.clone();
        let mut tab = Tab::new(root.clone());
        settle(&mut tab);
        assert!(!tab.can_go_back());

        tab.go(root.join("two"));
        settle(&mut tab);
        tab.up();
        settle(&mut tab);
        assert_eq!((tab.dir.as_path(), chosen(&tab)), (root.as_path(), "two"));

        tab.back();
        settle(&mut tab);
        assert_eq!(tab.dir, root.join("two"));
        tab.back();
        settle(&mut tab);
        assert_eq!(tab.dir, root);
        assert!(!tab.can_go_back());
        tab.forward();
        settle(&mut tab);
        assert_eq!(tab.dir, root.join("two"));

        // Somewhere new, and there is no more forward.
        tab.go(root.join("one"));
        settle(&mut tab);
        assert!(!tab.can_go_forward());
    }

    #[test]
    fn a_folder_that_cannot_be_read_leaves_the_tab_where_it_was() {
        let scratch = Scratch::new("error");
        let mut tab = Tab::new(scratch.0.clone());
        settle(&mut tab);
        tab.go(scratch.0.join("gone"));
        settle(&mut tab);
        assert!(tab.error.as_deref().is_some_and(|e| e.contains("gone")));
        assert_eq!(tab.dir, scratch.0);
        assert_eq!(tab.shown.len(), 3);
        assert!(!tab.can_go_back());
    }

    #[test]
    fn the_row_chosen_stays_chosen_through_a_filter_and_a_refresh() {
        let scratch = Scratch::new("keep");
        let mut tab = Tab::new(scratch.0.clone());
        settle(&mut tab);
        (tab.selected, tab.marked) = (Some(1), vec![1]);
        assert_eq!(chosen(&tab), "two");
        tab.review(|view| view.filter = "t".into());
        assert_eq!(chosen(&tab), "two");
        tab.again();
        settle(&mut tab);
        assert_eq!((chosen(&tab), tab.view.filter.as_str()), ("two", "t"));
    }
}
