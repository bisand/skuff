//! New names for several at once, all seen before any is given.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use denise::Role;
use denise_ui::widgets::{Label, List, ListItem, TextInput};

use super::App;
use super::files::{Asking, check, cut};
use super::{Message, Tab};
use crate::folder::printable;
use crate::ops::Work;

/// More than anyone looks through. What is wrong further down is said above.
const SHOWN: usize = 500;

/// Those that are to have new names, and what was typed to make them.
pub struct Renaming {
    dir: PathBuf,
    /// As they are shown, which is how they are numbered; and which are folders.
    old: Vec<(String, bool)>,
    /// What else is in the folder.
    others: HashSet<String>,
    find: String,
    with: String,
    new: Vec<String>,
}

impl Renaming {
    /// `Err` with the one that is not text, and that nothing can be found in.
    pub fn new(tab: &Tab) -> Result<Self, String> {
        let mut rows = tab.marked.clone();
        rows.sort_unstable();
        let mut old = Vec::with_capacity(rows.len());
        for entry in rows.iter().filter_map(|&row| tab.entry(row)) {
            let name = entry.name.to_str().ok_or_else(|| entry.label.clone())?;
            old.push((name.to_owned(), entry.folder));
        }
        let chosen: HashSet<&str> = old.iter().map(|(name, _)| &**name).collect();
        let others = tab.entries.iter().map(|entry| entry.name.to_string_lossy());
        let others = others.filter(|name| !chosen.contains(&**name));
        let others = others.map(|name| alike(&name)).collect();
        let mut renaming = Self {
            dir: tab.dir.clone(),
            old,
            others,
            find: String::new(),
            with: String::new(),
            new: Vec::new(),
        };
        renaming.type_in(String::new(), String::new());
        Ok(renaming)
    }

    pub fn len(&self) -> usize {
        self.old.len()
    }

    fn type_in(&mut self, find: String, with: String) {
        let old = self.old.iter().zip(1..);
        let new = old.map(|((name, folder), n)| named(name, *folder, &find, &with, n));
        self.new = new.collect();
        (self.find, self.with) = (find, with);
    }

    /// What is wrong with each of the new names, if anything is.
    fn wrong(&self) -> Vec<Option<&'static str>> {
        let mut times: HashMap<String, usize> = HashMap::new();
        for name in &self.new {
            *times.entry(alike(name)).or_default() += 1;
        }
        let wrong = |name: &String| {
            if check(name).is_err() {
                Some("not a name")
            } else if self.others.contains(&alike(name)) {
                Some("taken")
            } else if times[&alike(name)] > 1 {
                Some("used twice")
            } else {
                None
            }
        };
        self.new.iter().map(wrong).collect()
    }

    /// How it stands, and whether that is something to put right.
    fn stands(&self) -> (String, bool) {
        let wrong = self.wrong();
        if let Some((name, why)) = self
            .new
            .iter()
            .zip(&wrong)
            .find_map(|(n, w)| Some((n, (*w)?)))
        {
            let others = wrong.iter().flatten().count() - 1;
            let more = if others > 0 {
                format!("  (and {others} more)")
            } else {
                String::new()
            };
            return (
                format!("“{}”: {why}{more}", cut(&printable(name), 30)),
                true,
            );
        }
        let changed = self.changes().count();
        let said = match changed {
            0 => "Nothing changes yet".into(),
            n => format!("{n} of {} change", self.len()),
        };
        (said, false)
    }

    fn changes(&self) -> impl Iterator<Item = (&String, &String)> {
        let both = self.old.iter().map(|(old, _)| old).zip(&self.new);
        both.filter(|(old, new)| old != new)
    }

    /// What there is to do, if all of it can be done.
    pub fn work(&self) -> Option<Work> {
        let fine = self.wrong().iter().all(Option::is_none);
        let path = |name: &String| self.dir.join(name);
        let names: Vec<_> = self.changes().map(|(a, b)| (path(a), path(b))).collect();
        (fine && !names.is_empty()).then_some(Work::Rename(names))
    }

    pub fn rows(&self) -> Vec<ListItem> {
        let wrong = self.wrong();
        let mut rows: Vec<ListItem> = self
            .old
            .iter()
            .zip(&self.new)
            .zip(wrong)
            .take(SHOWN)
            .map(|(((old, _), new), wrong)| {
                let name = |name| cut(&printable(name), 24);
                let row = if old == new {
                    ListItem::new(name(old)).disabled()
                } else {
                    ListItem::new(format!("{}  →  {}", name(old), name(new)))
                };
                row.with_trailing(wrong.unwrap_or_default())
            })
            .collect();
        if self.len() > SHOWN {
            rows.push(ListItem::new(format!("and {} more", self.len() - SHOWN)).disabled());
        }
        rows
    }
}

/// The new name of `old`, which is number `n`.
///
/// What is found is taken from before the ending only, unless it has a dot in
/// it: whoever takes away an `e` does not mean the one in `.jpeg`.
fn named(old: &str, folder: bool, find: &str, with: &str, n: usize) -> String {
    let (stem, ending) = old.split_at(if folder { old.len() } else { stem(old) });
    if find.contains('.') {
        return old.replace(find, with);
    }
    if !find.is_empty() {
        return stem.replace(find, with) + ending;
    }
    if with.is_empty() {
        return old.to_owned();
    }
    let (mut name, mut left) = (String::new(), with);
    while let Some(next) = left.chars().next() {
        let digits = left.len() - left.trim_start_matches('#').len();
        if digits > 0 {
            name += &format!("{n:0digits$}");
        } else if next == '*' {
            name += stem;
        } else {
            name.push(next);
        }
        left = &left[digits.max(next.len_utf8())..];
    }
    name + ending
}

/// Where the ending of a name begins. What is packed twice has two.
fn stem(name: &str) -> usize {
    let stem = Path::new(name).file_stem();
    let long = stem.map_or(name.len(), |stem| stem.len());
    match name[..long].strip_suffix(".tar") {
        Some(stem) if !stem.is_empty() => stem.len(),
        _ => long,
    }
}

/// What is the same for two names that the disk takes for one. It may take more
/// for one than is known here, and then it is the disk that refuses.
fn alike(name: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

impl App {
    /// Shows what the names would be, if something else was typed.
    pub(super) fn show_names(&mut self) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let (Asking::RenameAll(renaming), &[find, with]) = (&mut dialog.asking, &dialog.inputs[..])
        else {
            return;
        };
        let ui = &mut self.ui;
        let text = |id| ui.widget::<TextInput<Message>>(id).map(|i| i.text());
        let (Some(find), Some(with)) = (text(find), text(with)) else {
            return;
        };
        if (find, with) == (&*renaming.find, &*renaming.with) {
            return;
        }
        renaming.type_in(find.to_owned(), with.to_owned());
        let (said, wrong) = renaming.stands();
        if let Some(&line) = dialog.lines.last()
            && let Some(label) = ui.widget_mut::<Label>(line)
        {
            label.set_role(if wrong {
                Role::Error
            } else {
                Role::BaseContent
            });
            label.set_text(said);
        }
        if let Some((_, list)) = dialog.list
            && let Some(list) = ui.widget_mut::<List<Message>>(list)
        {
            list.set_items(renaming.rows());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_made_of_what_is_typed_and_keeps_its_ending() {
        for (old, find, with, new) in [
            ("IMG_7.jpeg", "IMG_", "Photo ", "Photo 7.jpeg"),
            ("sleeper.jpeg", "e", "", "slpr.jpeg"),
            ("a.jpeg", ".jpeg", ".jpg", "a.jpg"),
            ("a*b#.txt", "*", "#", "a#b#.txt"),
            ("a.txt", "b", "c", "a.txt"),
            ("a.txt", "", "", "a.txt"),
            ("a.txt", "", "Trip ##", "Trip 07.txt"),
            ("a.txt", "", "#", "7.txt"),
            ("blå#*.txt", "", "å*-###", "åblå#*-007.txt"),
            ("a.tar.gz", "", "b", "b.tar.gz"),
            (".bashrc", "", "*-old", ".bashrc-old"),
            (".tar.gz", "", "b", "b.gz"),
            ("README", "", "* #", "README 7"),
        ] {
            assert_eq!(named(old, false, find, with, 7), new, "{old} {find} {with}");
        }
        assert_eq!(named("v1.2", true, "", "*-old", 1), "v1.2-old");
    }

    #[test]
    fn what_cannot_be_is_said_and_not_done() {
        let old = ["a1", "a2", "b"].map(|name| (name.to_owned(), false));
        let mut renaming = Renaming {
            dir: "/x".into(),
            old: old.into(),
            others: HashSet::from(["taken1".to_owned()]),
            find: String::new(),
            with: String::new(),
            new: Vec::new(),
        };
        let mut said = |find: &str, with: &str| {
            renaming.type_in(find.into(), with.into());
            let names = match renaming.work() {
                Some(Work::Rename(names)) => names.len(),
                _ => 0,
            };
            (renaming.stands().0, names)
        };
        assert_eq!(said("", ""), ("Nothing changes yet".into(), 0));
        assert_eq!(said("a", "c"), ("2 of 3 change".into(), 2));
        assert_eq!(said("a", "taken"), ("“taken1”: taken".into(), 0));
        let twice = "“same”: used twice  (and 2 more)";
        assert_eq!(said("", "same"), (twice.into(), 0));
        // One that keeps its name has it too.
        assert_eq!(said("a1", "b").1, 0);
        assert_eq!(said("b", "").0, "“”: not a name");
        assert_eq!(said("a", "/"), ("“/1”: not a name  (and 1 more)".into(), 0));
    }
}
