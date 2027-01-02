//! Drives at the side: opening the one that is gone to, and letting go of it.

use std::path::{Path, PathBuf};

use denise::{Point, Rect, Role};
use denise_ui::widgets::List;

use super::files::Asking;
use super::{App, Command, Message};
use crate::drives::{Done, Task};
use crate::{places, trash};

impl App {
    /// The place at the side that is under `at`.
    pub(super) fn place_at(&self, at: Point) -> Option<usize> {
        let list = self.ui.widget::<List<Message>>(self.sidebar)?;
        let down = at.y - self.ui.bounds(self.sidebar)?.y;
        let row = usize::try_from(down / list.row_height(self.ui.theme())).ok()?;
        self.rows.get(row).copied().flatten()
    }

    /// Goes to a place, which a drive may have to be opened for first.
    pub(super) fn go_to_place(&mut self, at: usize) {
        let Some(place) = self.places.get(at) else {
            return;
        };
        let (dir, label, locked) = (place.dir.clone(), place.label.clone(), place.locked);
        let closed = place.plugged.clone().filter(|_| dir.as_os_str().is_empty());
        let Some(id) = closed else {
            self.panes[self.active].tab().go(dir);
            self.focus_table();
            return;
        };
        if locked {
            self.ask(Asking::Passphrase(id, label));
        } else {
            self.open_drive(id, None);
        }
    }

    pub(super) fn open_drive(&mut self, id: String, passphrase: Option<String>) {
        let here = self.panes[self.active].tab().dir.clone();
        self.opening = Some((id.clone(), self.active, here));
        self.on_drive(Task::Open(id, passphrase), "Opening the drive…");
    }

    /// The drive that can be taken out and that `dir` is on.
    pub(super) fn plugged_at(&self, dir: &Path) -> Option<String> {
        let drive = self.drive_of(dir)?;
        let mut places = self.places.iter();
        places
            .find(|place| place.drive && place.dir == drive)?
            .plugged
            .clone()
    }

    /// The menu of a drive that can be taken out.
    pub(super) fn open_drive_menu(&mut self, at: Point) {
        let place = self.place_at(at).and_then(|at| self.places.get(at));
        self.to_eject = place.and_then(|place| place.plugged.clone());
        if self.to_eject.is_some() {
            let rows = [Some(("Eject", "", true, Command::Eject))];
            let at = Rect::new(at.x, at.y, 1, 1);
            self.show_menu(self.sidebar, at, &rows, |item, _| item);
        }
    }

    pub(super) fn eject(&mut self) {
        if let Some(id) = self.to_eject.take() {
            // What is not written yet is written now, which can take its time.
            self.on_drive(Task::Eject(id), "Ejecting the drive. Leave it in…");
        }
    }

    fn on_drive(&mut self, task: Task, said: &str) {
        self.at_drives += 1;
        (self.drive_work)(task, self.drive_done.0.clone());
        self.notice = Some((Role::BaseContent, said.into()));
        self.show_status();
    }

    /// Hears which drives there are, and how it went with those opened or
    /// ejected.
    pub(super) fn hear_drives(&mut self) {
        let drives = self.plugged.try_iter().last();
        let done: Vec<Done> = self.drive_done.1.try_iter().collect();
        if drives.is_none() && done.is_empty() {
            return;
        }
        if let Some(drives) = drives {
            let open = |dir: &PathBuf| drives.iter().any(|d| d.dir.as_ref() == Some(dir));
            let before = self.drives.iter().filter_map(|drive| drive.dir.clone());
            let gone: Vec<PathBuf> = before.filter(|dir| !open(dir)).collect();
            self.drives = drives;
            for tab in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
                if gone.iter().any(|dir| tab.dir.starts_with(dir)) {
                    tab.go(places::home().unwrap_or_else(|| "/".into()));
                } else if trash::is(&tab.dir) {
                    // Each drive has its own part of it.
                    tab.refresh(Vec::new());
                }
            }
            self.look_for_places();
            // The list at the side is as tall as what is in it.
            self.lay_out();
        }
        for done in done {
            self.at_drives -= 1;
            self.notice = match done {
                Done::Opened(id, dir) => {
                    // Unless another was gone to since, or another folder.
                    if let Some((_, pane, here)) = self.opening.take_if(|(which, ..)| *which == id)
                        && !self.panes[pane].tabs.is_empty()
                        && self.panes[pane].tab().dir == here
                    {
                        self.panes[pane].tab().go(dir);
                        self.focus_table();
                    }
                    None
                }
                Done::Out => Some((Role::BaseContent, "The drive can be taken out now".into())),
                Done::Failed(why) => Some((Role::Error, format!("The drive: {why}"))),
            };
        }
        self.show_status();
    }
}
