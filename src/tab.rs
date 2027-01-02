//! One place being looked at, and the way there.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::archive;
use crate::folder::{self, Entry, View};
use crate::search::{self, Found, Wanted};
use crate::trash;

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
    answer: Receiver<io::Result<Read>>,
}

/// The folder that was read, what is in it, and how many disks with more of it
/// did not answer.
type Read = (PathBuf, Vec<Entry>, usize);

/// A search on its way.
struct Search {
    answer: Receiver<Found>,
    /// Nothing has been heard of it, and what was shown before still is.
    fresh: bool,
}

/// A folder, what was searched for in it, if anything was, and whether that was
/// in its files.
type Visit = (PathBuf, String, bool);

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
    /// Whether the filter is for what is in the folders below as well. Then
    /// `entries` are what has been found, each named by the way to it.
    pub deep: bool,
    /// And then, whether for what is in files, and not for their names.
    pub inside: bool,
    /// How many folders could not be searched, or disks were not heard from
    /// about their trash, and whether there is more than is shown.
    pub unread: usize,
    pub more: bool,
    searching: Option<Search>,
    /// Names to mark once the folder has been read again.
    wanted: Vec<OsString>,
    /// The first row on screen.
    pub scroll: usize,
    pub error: Option<String>,
    back: Vec<Visit>,
    forward: Vec<Visit>,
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
            deep: false,
            inside: false,
            unread: 0,
            more: false,
            searching: None,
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
        if trash::is(&self.dir) {
            return "Trash".into();
        }
        folder::printable(&self.dir.file_name().map_or_else(
            || self.dir.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        ))
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some() || self.is_searching()
    }

    pub fn is_searching(&self) -> bool {
        self.searching.is_some()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn go(&mut self, dir: PathBuf) {
        // Out of a search is somewhere else, and Back leads into it again.
        let by = if dir == self.dir && !self.deep {
            Move::Again
        } else {
            Move::To
        };
        self.load(dir, by);
    }

    pub fn again(&mut self) {
        if self.deep {
            let keep = self.kept();
            self.search(keep);
        } else {
            self.load(self.dir.clone(), Move::Again);
        }
    }

    /// Takes the filter to be for the folders below as well, until the tab goes
    /// somewhere: for names, or for what is `inside` files.
    pub fn search_below(&mut self, inside: bool) {
        // Of what is in the trash, only the names.
        if trash::is(&self.dir) {
            return;
        }
        if !self.deep || self.inside != inside {
            (self.deep, self.inside) = (true, inside);
            if !self.view.filter.is_empty() {
                self.search(Vec::new());
            }
        }
    }

    /// Goes to the folder that what was found is in, and marks it there.
    pub fn show_in_folder(&mut self) {
        let found = self.selected_entry().filter(|_| self.deep);
        let Some(path) = found.map(|entry| self.dir.join(&entry.name)) else {
            return;
        };
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            self.go(dir.to_path_buf());
            self.wanted = vec![name.to_owned()];
        }
    }

    /// Searches from the start, and marks these if they are found. Until then
    /// nothing is: what is done is done to what somebody chose.
    fn search(&mut self, wanted: Vec<OsString>) {
        self.loading.take_if(|loading| loading.by == Move::Again);
        (self.wanted, self.error) = (wanted, None);
        (self.selected, self.scroll) = (None, 0);
        self.marked.clear();
        let (dir, wanted) = (self.dir.clone(), self.looked_for());
        self.listen(move |tell| search::below(&dir, &wanted, tell));
    }

    fn looked_for(&self) -> Wanted {
        Wanted {
            text: self.view.filter.clone(),
            inside: self.inside,
            hidden: self.view.hidden,
        }
    }

    /// Runs `work` on a thread of its own, until it is done or there is another.
    fn listen(&mut self, work: impl FnOnce(&mut dyn FnMut(Found) -> bool) + Send + 'static) {
        let (send, answer) = channel();
        std::thread::spawn(move || {
            work(&mut |found| {
                let heard = send.send(found).is_ok();
                if heard && let Some(wake) = WAKE.get() {
                    wake();
                }
                heard
            });
        });
        self.searching = Some(Search {
            answer,
            fresh: true,
        });
    }

    /// Reads the folder again after something has been done in it, and marks
    /// these names if they are there. On its way elsewhere, it is left to go.
    pub fn refresh(&mut self, names: Vec<OsString>) {
        if self.loading.as_ref().is_some_and(|l| l.by != Move::Again) {
            return;
        }
        if !self.deep {
            self.wanted = names;
            self.again();
        } else if self.is_searching() || archive::split(&self.dir).is_some() {
            let keep = if names.is_empty() { self.kept() } else { names };
            self.search(keep);
        } else {
            // What was found is only looked at again: to search a whole disk
            // for what one thing done has changed would take too long.
            let (dir, entries) = (self.dir.clone(), self.entries.clone());
            let (unread, more) = (self.unread, self.more);
            let looked_for = self.looked_for();
            self.wanted.clone_from(&names);
            self.listen(move |tell| {
                tell(Found {
                    entries: search::again(&dir, entries, names, &looked_for),
                    unread,
                    more,
                    done: true,
                });
            });
        }
    }

    /// The folder above, if there is one.
    pub fn above(&self) -> Option<&Path> {
        let above = self.dir.parent();
        above.filter(|dir| !dir.as_os_str().is_empty())
    }

    pub fn up(&mut self) {
        if let Some(above) = self.above() {
            self.load(above.to_path_buf(), Move::To);
        }
    }

    pub fn back(&mut self) {
        if let Some((dir, ..)) = self.back.last() {
            self.load(dir.clone(), Move::Back);
        }
    }

    pub fn forward(&mut self) {
        if let Some((dir, ..)) = self.forward.last() {
            self.load(dir.clone(), Move::Forward);
        }
    }

    /// Reads `dir` on a thread of its own: a share that has gone away can take
    /// minutes to say so. Until it answers, the tab shows what it did, and
    /// going somewhere else leaves the answer unread.
    fn load(&mut self, mut dir: PathBuf, by: Move) {
        // Out of a folder in the trash is the trash, and not where it keeps them.
        if trash::is_shown(&dir) {
            dir = trash::PLACE.into();
        }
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
        if by != Move::Again {
            self.wanted.clear();
        }
        self.loading = Some(Loading { dir, by, answer });
    }

    /// Takes up what has been read and found. Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let found = self.hear();
        self.hear_folder() || found
    }

    fn hear(&mut self) -> bool {
        let Some(search) = &mut self.searching else {
            return false;
        };
        let (mut heard, mut done) = (Vec::new(), false);
        while !done {
            match search.answer.try_recv() {
                Ok(found) => {
                    done = found.done;
                    heard.push(found);
                }
                Err(TryRecvError::Empty) => break,
                // It fell over, which its thread has said on stderr.
                Err(TryRecvError::Disconnected) => done = true,
            }
        }
        if heard.is_empty() && !done {
            return false;
        }
        let fresh = std::mem::take(&mut search.fresh);
        let mut keep = self.kept();
        if !self.wanted.is_empty() && (fresh || keep.is_empty()) {
            keep.clone_from(&self.wanted);
        }
        if fresh {
            self.entries.clear();
            (self.unread, self.more) = (0, false);
        }
        for found in heard {
            self.entries.extend(found.entries);
            self.unread += found.unread;
            self.more |= found.more;
        }
        if done {
            self.searching = None;
            self.wanted.clear();
        }
        let was = self.selected;
        self.arrange(keep);
        // What is found above the one chosen does not push it off the screen.
        if let (Some(was), Some(now)) = (was, self.selected) {
            self.scroll = (self.scroll + now).saturating_sub(was);
        }
        true
    }

    fn hear_folder(&mut self) -> bool {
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
            Ok((dir, entries, silent)) => {
                self.unread = silent;
                self.arrive(dir, by, entries);
            }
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
            _ if !self.wanted.is_empty() => std::mem::take(&mut self.wanted),
            Move::Again => self.kept(),
            _ => child_towards(&dir, &self.dir).into_iter().collect(),
        };
        let left = std::mem::replace(&mut self.dir, dir);
        if by == Move::Again {
            self.entries = entries;
            self.arrange(keep);
            return;
        }
        let searched = std::mem::take(&mut self.view.filter);
        let searched = if self.deep { searched } else { String::new() };
        let left = (left, searched, self.inside);
        let mut search = (String::new(), false);
        match by {
            // Out of a search for nothing is no way gone.
            Move::To if left.0 == self.dir && left.1.is_empty() => {}
            Move::To => {
                self.back.push(left.clone());
                self.forward.clear();
            }
            Move::Back => {
                search = self.back.pop().map_or(search, |visit| (visit.1, visit.2));
                self.forward.push(left.clone());
            }
            Move::Forward => {
                search = self
                    .forward
                    .pop()
                    .map_or(search, |visit| (visit.1, visit.2));
                self.back.push(left.clone());
            }
            Move::Again => {}
        }
        self.scroll = 0;
        self.selected = None;
        self.searching = None;
        (self.view.filter, self.inside) = search;
        self.deep = !self.view.filter.is_empty();
        self.entries = entries;
        self.arrange(keep);
        if self.deep {
            let from = left.0.strip_prefix(&self.dir).ok();
            self.search(from.map(Into::into).into_iter().collect());
        }
    }

    /// Changes what is shown and how, keeping the row chosen if it still is.
    pub fn review(&mut self, change: impl FnOnce(&mut View)) {
        let mut keep = self.kept();
        let (filter, hidden) = (self.view.filter.clone(), self.view.hidden);
        change(&mut self.view);
        if self.deep && (filter, hidden) != (self.view.filter.clone(), self.view.hidden) {
            keep.clear();
            self.search(Vec::new());
        }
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
                // In a search that is for a hand to choose: a moment later it
                // would be something else.
                if self.deep && self.selected.is_none() {
                    return None;
                }
                let last = self.shown.len().checked_sub(1)?;
                Some(self.selected.unwrap_or(0).min(last))
            });
        if self.marked.is_empty() {
            self.marked.extend(self.selected);
        }
    }

    /// What is marked, as paths. What is in a folder that is marked as well goes
    /// where that goes.
    pub fn chosen(&self) -> Vec<PathBuf> {
        let names = || self.marked_entries().map(|entry| Path::new(&entry.name));
        let all: HashSet<&Path> = names().collect();
        names()
            .filter(|name| !name.ancestors().skip(1).any(|above| all.contains(above)))
            .map(|name| self.dir.join(name))
            .collect()
    }

    pub fn marked_entries(&self) -> impl Iterator<Item = &Entry> {
        self.marked.iter().filter_map(|&row| self.entry(row))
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
fn read(mut dir: PathBuf, by: Move) -> io::Result<Read> {
    if trash::is(&dir) {
        return trash::list().map(|(entries, silent)| (dir, entries, silent));
    }
    loop {
        match folder::read(&dir) {
            Ok(entries) => return Ok((dir, entries, 0)),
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
            let mut hidden = std::fs::File::options();
            // Where the dot before its name does not hide it.
            #[cfg(windows)]
            std::os::windows::fs::OpenOptionsExt::attributes(&mut hidden, 0x2);
            hidden.write(true).create(true).truncate(true);
            hidden.open(dir.join(".hidden")).unwrap();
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
