//! What a hand does to files: the jobs it starts, the questions they ask, and
//! the menu they are all in.

use std::path::PathBuf;
use std::sync::mpsc::{TryRecvError, channel};

use denise::{InputEvent, KeyCode, Point, Rect, Role};
use denise_ui::NodeId;
use denise_ui::widgets::{
    Button, Checkbox, Label, List, ListItem, MenuEvent, MenuItem, Panel, Progress, Table,
    TextInput, open_menu_at,
};

use super::rename::Renaming;
use super::{App, Command, Message};
use crate::archive;
use crate::clipboard::Clip;
use crate::folder::{self, Entry, Key, name_of};
use crate::ops::{self, Answer, Job, News, Question, Report, Work};
use crate::programs::Program;
use crate::trash;

/// What a button in a dialog says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Yes,
    No,
    Answer(Answer),
}

/// What a dialog is about.
pub(super) enum Asking {
    NewFolder(PathBuf),
    Rename(PathBuf),
    RenameAll(Renaming),
    Taken(Question),
    Delete(Vec<PathBuf>),
    /// Of what is in the trash, some or all.
    Discard(Vec<Entry>),
    Empty(Vec<Entry>),
    With(Vec<PathBuf>, Vec<Program>),
    /// The one of the drive with this id, and what it is called.
    Passphrase(String, String),
    Quit,
}

pub struct Dialog {
    pub(super) asking: Asking,
    panel: NodeId,
    pub(super) lines: Vec<NodeId>,
    /// What there is to choose among, and what it is scrolled in.
    pub(super) list: Option<(NodeId, NodeId)>,
    pub(super) inputs: Vec<NodeId>,
    for_all: Option<NodeId>,
    buttons: Vec<NodeId>,
}

/// How often the way a job has come is drawn anew.
const LOOK_EVERY_MS: u64 = 100;

impl App {
    /// Whether anything is being done to files.
    pub fn is_working(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// Whether to close now. If something is still being done, that is asked
    /// about first, and `quit` says it later.
    pub fn may_quit(&mut self) -> bool {
        if self.is_working() && self.dialog.is_none() {
            self.ui.close_popup();
            self.ask(Asking::Quit);
        }
        !self.is_working()
    }

    /// Ends what is being done, leaving no file half-way, nor any that was only
    /// taken out of an archive to be opened.
    pub fn stop_jobs(&mut self) {
        // All told first, and then waited for.
        self.jobs.iter().for_each(Job::stop);
        self.jobs.clear();
        // Not what somebody saved beside them.
        ops::unmake(std::mem::take(&mut self.taken_out).iter());
    }

    pub(super) fn start(&mut self, work: Work) {
        self.jobs.push(Job::start(work));
        self.lay_out_status();
    }

    /// Hears from the jobs.
    pub(super) fn hear(&mut self, now_ms: u64) {
        let mut done = Vec::new();
        self.jobs.retain(|job| {
            loop {
                match job.news.try_recv() {
                    Ok(News::Asks(question)) => self.asked.push_back(question),
                    Ok(News::Done(report)) => {
                        done.push((job.undoing, job.opening, report));
                        return false;
                    }
                    Err(TryRecvError::Empty) => return true,
                    // It fell over, which its thread has said on stderr.
                    Err(TryRecvError::Disconnected) => {
                        let problem = Some("something went wrong in Skuff".to_owned());
                        done.push((
                            job.undoing,
                            job.opening,
                            Report {
                                problems: 1,
                                problem,
                                ..Report::default()
                            },
                        ));
                        return false;
                    }
                }
            }
        });
        let ended = !done.is_empty();
        for (undoing, opening, report) in done {
            if opening {
                self.taken_out(report);
            } else {
                self.done(undoing, report);
            }
        }
        if ended {
            self.lay_out_status();
            if !self.is_working()
                && let Some(Dialog {
                    asking: Asking::Quit,
                    ..
                }) = self.dialog
            {
                self.choose(Choice::Yes);
            }
        } else if self.is_working() && now_ms >= self.looked_ms + LOOK_EVERY_MS {
            self.looked_ms = now_ms;
            self.show_status();
        }
        if self.dialog.is_none()
            && !self.ui.popup_open()
            && !self.is_dragging()
            && let Some(question) = self.asked.pop_front()
        {
            self.ask(Asking::Taken(question));
        }
    }

    fn done(&mut self, undoing: bool, report: Report) {
        let problem = problem(&report);
        if !undoing && !report.steps.is_empty() {
            self.undo.push(report.steps);
        }
        self.notice = match problem {
            Some(problem) => Some((Role::Error, problem)),
            None if report.stopped => Some((
                Role::BaseContent,
                "Stopped. What was finished is still there; Ctrl+Z takes it back".into(),
            )),
            None => None,
        };
        // There is more room on a drive now, or less.
        self.look_for_places();
        // Every tab: which folders a job has been in is more than its ends.
        for tab in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
            let here = |path: &PathBuf| {
                let way = path.strip_prefix(&tab.dir).ok()?;
                // In a search, what is further down is there as well.
                (tab.deep || way.components().count() == 1).then(|| way.into())
            };
            let here = report.made.iter().filter_map(here).collect();
            tab.refresh(here);
        }
    }

    /// What the status bar says of the jobs, and how far they are, if that is
    /// known.
    pub(super) fn at_work(&self) -> Option<(String, f32)> {
        let job = self.jobs.last()?;
        let now = job.progress();
        let mut said = format!("{} {}", job.verb, short(&now.name));
        let mut part = 0.0;
        if now.total > 0 {
            let (done, total) = (folder::size(now.done), folder::size(now.total));
            said += &format!("  ·  {done} of {total}");
            // A file may have grown since it was counted.
            part = (now.done as f64 / now.total as f64).min(1.0) as f32;
        }
        if self.jobs.len() > 1 {
            said += &format!("  ·  {} at once", self.jobs.len());
        }
        Some((said, part))
    }

    /// The status bar, with room for a job where there is one.
    pub(super) fn lay_out_status(&mut self) {
        let style = self.style();
        let em = i32::from(style.size_px);
        let (row, gap) = (em * 2, em / 2);
        let (width, floor) = (
            self.size.width as i32,
            (self.size.height as i32 - row).max(0),
        );
        let left = self.ui.layout(self.side).map_or(0, |side| side.right());
        let left = if self.ui.visible(self.side) { left } else { 0 };
        let working = self.is_working();
        let (bar, stop) = if working { (em * 8, em * 5) } else { (0, 0) };
        let said = width - left - bar - stop - gap * 4;
        for (id, x, y, width, height) in [
            (self.status, left + gap, floor, said, row),
            (
                self.bar,
                left + gap * 2 + said,
                floor + row / 2 - em / 4,
                bar,
                em / 2,
            ),
            (
                self.stop,
                left + gap * 3 + said + bar,
                floor + 1,
                stop,
                row - 2,
            ),
        ] {
            self.ui
                .set_layout(id, Rect::new(x, y, width.max(0), height.max(1)));
        }
        self.ui.set_visible(self.bar, working);
        self.ui.set_visible(self.stop, working);
        if let Some(button) = self.ui.widget_mut::<Button<Message>>(self.stop) {
            button.set_style(style);
        }
        self.show_status();
    }

    pub(super) fn show_work(&mut self, part: f32) {
        if let Some(bar) = self.ui.widget_mut::<Progress>(self.bar) {
            bar.set_value(part);
        }
    }

    // ------------------------------------------------------------ the commands

    pub(super) fn run_on_files(&mut self, command: Command) {
        let split = self.is_split();
        let other = split.then(|| self.panes[1 - self.active].tab().dir.clone());
        let tab = self.panes[self.active].tab();
        let (dir, chosen) = (tab.dir.clone(), tab.chosen());
        let one = tab.selected_entry().map(|e| dir.join(&e.name));
        let entries = tab.marked_entries().cloned().collect();
        let changes = !matches!(command, Command::Copy | Command::CopyOver | Command::Undo);
        if changes && archive::split(&dir).is_some() {
            let said = match command {
                Command::OpenWith => "Copy it out of the archive first",
                _ => "Nothing in an archive can be changed, only copied out of it",
            };
            self.notice = Some((Role::BaseContent, said.into()));
            return;
        }
        let in_trash = trash::is(&dir);
        if in_trash
            && matches!(
                command,
                Command::Cut
                    | Command::Paste
                    | Command::MoveOver
                    | Command::Rename
                    | Command::NewFolder
            )
        {
            let said = "What is in the trash can be put back, copied or deleted";
            self.notice = Some((Role::BaseContent, said.into()));
            return;
        }
        if matches!(command, Command::Paste | Command::NewFolder) && trash::holds(&dir) {
            let said = "This folder is in the trash. Put it back first";
            self.notice = Some((Role::BaseContent, said.into()));
            return;
        }
        let needs_some = !matches!(
            command,
            Command::Paste | Command::NewFolder | Command::Undo | Command::Empty
        );
        if needs_some && chosen.is_empty() {
            return;
        }
        match command {
            Command::Copy | Command::Cut => {
                let cut = command == Command::Cut;
                self.notice = Some((
                    Role::BaseContent,
                    format!(
                        "{} to {}. Ctrl+V puts {} in the folder you go to",
                        count(chosen.len()),
                        if cut { "move" } else { "copy" },
                        if chosen.len() == 1 { "it" } else { "them" },
                    ),
                ));
                self.clipboard.put(Clip { cut, paths: chosen });
            }
            Command::Paste => self.ask_clipboard(dir),
            Command::CopyOver | Command::MoveOver => {
                let Some(to) = other else {
                    return;
                };
                if folder::is_fixed(&to) || trash::holds(&to) {
                    let said = "Nothing can be put there";
                    self.notice = Some((Role::BaseContent, said.into()));
                    return;
                }
                self.start(if command == Command::CopyOver {
                    Work::Copy { from: chosen, to }
                } else {
                    Work::Move { from: chosen, to }
                });
            }
            Command::OpenWith if self.few_enough(&chosen) => self.look_for_programs(chosen),
            Command::Trash | Command::Delete if in_trash => self.ask(Asking::Discard(entries)),
            Command::Trash => self.start(Work::Trash(chosen)),
            Command::Delete => self.ask(Asking::Delete(chosen)),
            Command::InFolder if in_trash => self.start(Work::PutBack(entries)),
            Command::Empty if in_trash => {
                // What is shown, and not what has come there since.
                let all = self.panes[self.active].tab().entries.clone();
                self.ask(Asking::Empty(all));
            }
            Command::NewFolder => self.ask(Asking::NewFolder(dir)),
            Command::Rename => match one {
                Some(path) if chosen.len() == 1 => self.ask(Asking::Rename(path)),
                // Those are in many folders, and each has names of its own.
                _ if self.panes[self.active].tab().deep => {
                    let said = "What a search found can only be renamed one at a time";
                    self.notice = Some((Role::BaseContent, said.into()));
                }
                _ => match Renaming::new(self.panes[self.active].tab()) {
                    Ok(renaming) => self.ask(Asking::RenameAll(renaming)),
                    Err(name) => {
                        let said = format!("“{}” can only be renamed alone", short(&name));
                        self.notice = Some((Role::BaseContent, said));
                    }
                },
            },
            Command::Undo => match self.undo.pop() {
                Some(steps) => self.start(Work::Undo(steps)),
                None => {
                    self.notice = Some((Role::BaseContent, "There is nothing to undo".into()));
                }
            },
            _ => {}
        }
    }

    // --------------------------------------------------------------- the clipboard

    /// Fetches what is to be pasted in `dir`, on a thread: it may be another
    /// program's.
    fn ask_clipboard(&mut self, dir: PathBuf) {
        // A key held down is one paste, and what was cut is moved once.
        if self.pasting.is_some() {
            return;
        }
        let (tell, clip) = channel();
        self.pasting = Some((dir, clip));
        let take = self.clipboard.taking();
        std::thread::spawn(move || {
            if tell.send(take()).is_ok()
                && let Some(wake) = crate::tab::WAKE.get()
            {
                wake();
            }
        });
    }

    pub(super) fn hear_clipboard(&mut self) {
        let Some((to, clip)) = &self.pasting else {
            return;
        };
        let (to, clip) = match clip.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => (to.clone(), Ok(None)),
            Ok(clip) => (to.clone(), clip),
        };
        self.pasting = None;
        self.notice = Some(match clip {
            Ok(Some(Clip { cut, paths: from })) => {
                if cut {
                    self.clipboard.forget();
                    self.start(Work::Move { from, to });
                } else {
                    self.start(Work::Copy { from, to });
                }
                return;
            }
            Ok(None) => (Role::BaseContent, "There are no files to paste".into()),
            Err(e) => (Role::Error, format!("Nothing was pasted: {e}")),
        });
        self.show_status();
    }

    // ----------------------------------------------------------------- opening

    /// More than a few at once is a slip of the hand, and is said to be.
    pub(super) fn few_enough(&mut self, files: &[PathBuf]) -> bool {
        const MOST: usize = 20;
        let few = files.len() <= MOST;
        if !few {
            let count = count(files.len());
            let said = format!("That is {count}. Skuff opens {MOST} at a time at most");
            self.notice = Some((Role::BaseContent, said));
        }
        few
    }

    pub(super) fn open_files(&mut self, files: Vec<PathBuf>, with: Option<Program>) {
        let said = format!("Opening {}…", these(&files));
        self.notice = Some((Role::BaseContent, said));
        (self.opener)(files, with, self.unopened.0.clone());
    }

    /// Opens files that are in an archive: copies of them, which go when Skuff
    /// does.
    pub(super) fn take_out_to_open(&mut self, from: Vec<PathBuf>) {
        let names = (0..).map(|n| format!("skuff-{}-{n}", std::process::id()));
        let mut dirs = names.map(|name| std::env::temp_dir().join(name));
        // Nobody else's, and nothing that is there already.
        let made = dirs.find_map(|dir| match ops::make_folder(&dir, 0o700) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
            made => Some(made.map(|()| dir)),
        });
        match made {
            Some(Ok(to)) => {
                self.taken_out.push(to.clone());
                self.start(Work::Copy { from, to });
                if let Some(job) = self.jobs.last_mut() {
                    (job.verb, job.opening) = ("Taking out", true);
                }
            }
            Some(Err(e)) => {
                let said = format!("{}: {e}", these(&from));
                self.notice = Some((Role::Error, said));
            }
            None => {}
        }
    }

    /// Opens what was taken out to be.
    fn taken_out(&mut self, report: Report) {
        let problem = problem(&report);
        let mut files = report.made;
        self.taken_out.extend(files.iter().cloned());
        // Where a link leads is for who made the archive to say, and not to open.
        files.retain(|file| std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file()));
        for file in &files {
            // So that a program says it, and not that work in it is lost.
            if let Ok(meta) = std::fs::metadata(file) {
                let mut kept = meta.permissions();
                kept.set_readonly(true);
                let _ = std::fs::set_permissions(file, kept);
            }
        }
        if !report.stopped && !files.is_empty() {
            self.open_files(files, None);
        } else if !report.stopped {
            self.notice = Some((Role::BaseContent, "That is a link, and not a file".into()));
        }
        if let Some(problem) = problem {
            self.notice = Some((Role::Error, problem));
        }
    }

    /// Finds what there is to open them with, on a thread: other programs are
    /// asked.
    fn look_for_programs(&mut self, files: Vec<PathBuf>) {
        let (tell, offer) = channel();
        self.offer = Some(offer);
        let find = self.finder;
        std::thread::spawn(move || {
            let found = find(&files);
            if tell.send((files, found)).is_ok()
                && let Some(wake) = crate::tab::WAKE.get()
            {
                wake();
            }
        });
    }

    /// Asks which program, once it is known what there is, and when nothing else
    /// is being asked.
    pub(super) fn hear_offer(&mut self) {
        if self.dialog.is_some() || self.ui.popup_open() || self.is_dragging() {
            return;
        }
        let Some(offer) = &self.offer else {
            return;
        };
        let found = match offer.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
            Ok(found) => Some(found),
        };
        self.offer = None;
        let problem = match found {
            Some((_, Ok(None))) => return,
            Some((files, Ok(Some(programs)))) if !programs.is_empty() => {
                self.ask(Asking::With(files, programs));
                return;
            }
            Some((files, Err(e))) => format!("{}: {e}", these(&files)),
            _ => "There is no program here to open it with".into(),
        };
        self.notice = Some((Role::Error, problem));
        self.show_status();
    }

    // ---------------------------------------------------------------- the menu

    /// After a click in a list: beside the rows, nothing is chosen; and with
    /// the secondary button, there is a menu.
    pub(super) fn clicked_list(&mut self, at: Point, secondary: bool) {
        for index in 0..self.panes.len() {
            let id = self.panes[index].nodes.table;
            let Some(bounds) = self.ui.bounds(id).filter(|b| b.contains(at)) else {
                continue;
            };
            if self.panes[index].tabs.is_empty() {
                continue;
            }
            let theme = *self.ui.theme();
            let Some(table) = self.ui.widget_mut::<Table<Message>>(id) else {
                return;
            };
            if at.y - bounds.y < table.row_height(&theme) {
                return;
            }
            if table.row_at(&theme, bounds, at).is_none() {
                table.set_marked([]);
                self.panes[index].tab().marked.clear();
                self.active = index;
            }
            self.show_status();
            if secondary {
                self.open_menu(index, at);
            }
            return;
        }
    }

    fn open_menu(&mut self, index: usize, at: Point) {
        let split = self.is_split();
        let some = !self.panes[index].tab().marked.is_empty();
        let anchor = self.panes[index].nodes.table;
        if trash::is(&self.panes[index].tab().dir) {
            let any = !self.panes[index].tab().entries.is_empty();
            let rows = [
                Some(("Put back", "Shift+Enter", some, Command::InFolder)),
                None,
                Some(("Open", "Enter", some, Command::Open)),
                Some(("Preview", "Space", some, Command::Look)),
                Some(("Copy", "Cmd+C", some, Command::Copy)),
                None,
                Some(("Delete for good…", "Delete", some, Command::Delete)),
                Some(("Empty the trash…", "", any, Command::Empty)),
                None,
                Some(("Undo", "Cmd+Z", !self.undo.is_empty(), Command::Undo)),
            ];
            self.show_menu(anchor, Rect::new(at.x, at.y, 1, 1), &rows, |item, _| item);
            return;
        }
        // In an archive there is only looking, and copying out of it.
        let free = archive::split(&self.panes[index].tab().dir).is_none();
        let mut rows = vec![
            Some(("Open", "Enter", some, Command::Open)),
            Some(("Open with…", "Cmd+Enter", some && free, Command::OpenWith)),
            Some(("Preview", "Space", some, Command::Look)),
        ];
        if self.panes[index].tab().deep {
            rows.push(Some((
                "Show in its folder",
                "Shift+Enter",
                some,
                Command::InFolder,
            )));
        }
        rows.extend([
            None,
            Some(("Cut", "Cmd+X", some && free, Command::Cut)),
            Some(("Copy", "Cmd+C", some, Command::Copy)),
            Some(("Paste", "Cmd+V", free, Command::Paste)),
            None,
        ]);
        if split {
            rows.extend([
                Some((
                    "Copy to the other pane",
                    "Shift+F5",
                    some,
                    Command::CopyOver,
                )),
                Some((
                    "Move to the other pane",
                    "Shift+F6",
                    some && free,
                    Command::MoveOver,
                )),
                None,
            ]);
        }
        rows.extend([
            Some(("Rename…", "F2", some && free, Command::Rename)),
            Some(("Move to the trash", "Delete", some && free, Command::Trash)),
            None,
            Some(("New folder…", "Cmd+Shift+N", free, Command::NewFolder)),
            Some(("Undo", "Cmd+Z", !self.undo.is_empty(), Command::Undo)),
        ]);
        self.show_menu(anchor, Rect::new(at.x, at.y, 1, 1), &rows, |item, _| item);
    }

    /// The menu behind the button: what is about the window, not about a file.
    pub(super) fn open_main_menu(&mut self, index: usize) {
        let split = self.is_split();
        let undo = !self.undo.is_empty();
        let view = self.panes[index].tab().view.clone();
        let dir = self.panes[index].tab().dir.clone();
        self.to_eject = self.plugged_at(&dir);
        let anchor = self.panes[index].nodes.menu;
        let Some(bounds) = self.ui.bounds(anchor) else {
            return;
        };
        // The menu would write it with ⌘, which hides the whole window.
        let hide = if cfg!(target_os = "macos") {
            ""
        } else {
            "Ctrl+H"
        };
        let mut rows = vec![
            Some(("New folder…", "Cmd+Shift+N", true, Command::NewFolder)),
            Some(("New tab", "Cmd+T", true, Command::NewTab)),
            Some((
                "Search below…",
                "Cmd+Shift+F",
                true,
                Command::Search(Some(false)),
            )),
            Some(("Search in files…", "", true, Command::Search(Some(true)))),
            None,
            Some(("Paste", "Cmd+V", true, Command::Paste)),
            Some(("Undo", "Cmd+Z", undo, Command::Undo)),
            None,
            Some(("Grid", "Cmd+G", true, Command::Grid)),
            Some(("Two panes", "F3", true, Command::Panes)),
            Some(("Hidden files", hide, true, Command::Hidden)),
            None,
            Some(("By name", "Cmd+1", true, Command::Sort(Key::Name))),
            Some(("By size", "Cmd+2", true, Command::Sort(Key::Size))),
            Some(("By date", "Cmd+3", true, Command::Sort(Key::Modified))),
            None,
            Some(("Read again", "F5", true, Command::Again)),
            Some(("Quit", "Cmd+Q", true, Command::Quit)),
        ];
        if trash::is(&dir) {
            let any = !self.panes[index].tab().entries.is_empty();
            rows.insert(0, Some(("Empty the trash…", "", any, Command::Empty)));
            rows.insert(1, None);
        }
        if self.to_eject.is_some() {
            let last = rows.len() - 1;
            rows.insert(last, Some(("Eject the drive", "", true, Command::Eject)));
        }
        self.show_menu(anchor, bounds, &rows, |item, command| {
            item.checked(match command {
                Command::Grid => view.grid,
                Command::Panes => split,
                Command::Hidden => view.hidden,
                Command::Sort(key) => view.key == key,
                _ => false,
            })
        });
    }

    pub(super) fn show_menu(
        &mut self,
        anchor: NodeId,
        at: Rect,
        rows: &[Option<(&str, &str, bool, Command)>],
        finish: impl Fn(MenuItem, Command) -> MenuItem,
    ) {
        let items: Vec<MenuItem> = rows
            .iter()
            .map(|row| match row {
                Some((label, keys, enabled, command)) => finish(
                    MenuItem::new(*label).with_shortcut(keys).enabled(*enabled),
                    *command,
                ),
                None => MenuItem::separator(),
            })
            .collect();
        self.menu = rows.iter().map(|row| row.map(|(.., c)| c)).collect();
        let style = self.style();
        open_menu_at(&mut self.ui, anchor, at, &items, style, Message::Menu);
    }

    pub(super) fn on_menu(&mut self, event: MenuEvent) {
        self.ui.close_popup();
        if let MenuEvent::Picked(at) = event
            && let Some(&Some(command)) = self.menu.get(at)
        {
            self.run(command);
        }
    }

    // ------------------------------------------------------------- the dialogs

    pub(super) fn ask(&mut self, asking: Asking) {
        self.let_go();
        let (lines, buttons) = said(&asking);
        // What is in each field, and what one is for.
        let fields = match &asking {
            Asking::NewFolder(_) => vec![("New folder".to_owned(), "")],
            Asking::Rename(path) => vec![(name_of(path), "")],
            Asking::RenameAll(_) => ["Find", "Replace with"]
                .map(|what| (String::new(), what))
                .into(),
            Asking::Passphrase(..) => vec![(String::new(), "")],
            _ => Vec::new(),
        };
        let hidden = matches!(asking, Asking::Passphrase(..));
        let ui = &mut self.ui;
        let nowhere = Rect::new(0, 0, 0, 0);
        let scene = ui.push_scene(128);
        // `add` refuses only a parent that is gone, and the scene is new.
        const HERE: &str = "a new scene takes children";
        let panel = ui.add(scene, Panel::default(), nowhere).expect(HERE);
        let lines = lines
            .into_iter()
            .map(|line| ui.add(scene, Label::new(line), nowhere).expect(HERE))
            .collect();
        let list = match &asking {
            Asking::With(_, programs) => {
                let rows = rows(programs);
                let first = rows.iter().position(Option::is_some);
                let items = rows.iter().enumerate().map(|(at, row)| match row {
                    Some(program) => ListItem::new(programs[*program].name.clone()),
                    None if at == 0 && programs[0].fits => {
                        ListItem::new("For this kind").disabled()
                    }
                    None => ListItem::new("Others").disabled(),
                });
                let items = List::inert(items).with_selected(first);
                Some(items.on_activate(|_| Message::Choice(Choice::Yes)))
            }
            Asking::RenameAll(renaming) => Some(List::inert(renaming.rows())),
            _ => None,
        };
        let list = list.map(|items| {
            let items = items.soft(Role::Base200);
            let view = ui.add(scene, Panel::default(), nowhere).expect(HERE);
            ui.set_scrollable(view, true);
            (view, ui.add(view, items, nowhere).expect(HERE))
        });
        let mut typed = None;
        let mut inputs = Vec::new();
        for (text, what) in fields {
            let input = TextInput::new()
                .with_placeholder(what)
                .with_password(hidden);
            let input = input.with_submit(Message::Choice(Choice::Yes));
            let id = ui.add(scene, input, nowhere).expect(HERE);
            inputs.push(id);
            typed = typed.or(Some((id, text)));
        }
        // The ending is what says what a file is, and seldom what is changed.
        let stem = match &asking {
            Asking::Rename(path) if !path.is_dir() => path.file_stem(),
            _ => None,
        };
        let stem = stem.map(|stem| stem.to_string_lossy().chars().count());
        let for_all = matches!(asking, Asking::Taken(_)).then(|| {
            let all = Checkbox::inert("The same for the rest");
            ui.add(scene, all, nowhere).expect(HERE)
        });
        let buttons: Vec<NodeId> = buttons
            .into_iter()
            .map(|(label, choice, role)| {
                let button = Button::new(label, Message::Choice(choice)).with_role(role);
                ui.add(scene, button, nowhere).expect(HERE)
            })
            .collect();
        // Where there is nothing to type, on what does no harm.
        let first = inputs
            .first()
            .copied()
            .or(list.map(|(_, list)| list))
            .or(buttons.first().copied());
        self.dialog = Some(Dialog {
            asking,
            panel,
            lines,
            list,
            inputs,
            for_all,
            buttons,
        });
        self.lay_out_dialog();
        // Only now: what has no size yet does not take it.
        self.ui.focus(first);
        if let Some((id, text)) = typed
            && let Some(input) = self.ui.widget_mut::<TextInput<Message>>(id)
        {
            let end = stem.unwrap_or(text.chars().count());
            input.set_text(text);
            input.select_range(0, end);
        }
    }

    pub(super) fn lay_out_dialog(&mut self) {
        let style = self.style();
        let Some(dialog) = &self.dialog else {
            return;
        };
        let em = i32::from(style.size_px);
        let (row, gap) = (em * 2, em / 2);
        let (screen_width, screen_height) = (self.size.width as i32, self.size.height as i32);
        let width = (em * 34).min(screen_width - gap * 2).max(0);
        let line = em * 3 / 2;
        let rows = dialog.inputs.len() as i32 + i32::from(dialog.for_all.is_some()) + 1;
        let mut height = em * 2 + line * dialog.lines.len() as i32 + (row + gap) * rows;
        // As much of the list as there is, and is room for.
        let theme = *self.ui.theme();
        let mut listed = (0, 0);
        if let Some((_, id)) = dialog.list
            && let Some(list) = self.ui.widget_mut::<List<Message>>(id)
        {
            list.set_style(style);
            let tall = list.preferred_height(&theme);
            let room = (screen_height - gap * 2 - height - gap).clamp(0, em * 24);
            let each = tall / list.items().len().max(1) as i32;
            // Half a row at the end says that there are more.
            let cut = (room - room % each.max(1) - each / 2).max(0);
            listed = (tall, if tall > room { cut } else { tall });
            height += listed.1 + gap;
        }
        let (left, top) = (
            (screen_width - width) / 2,
            ((screen_height - height) / 3).max(0),
        );
        let ui = &mut self.ui;
        ui.set_layout(dialog.panel, Rect::new(left, top, width, height));
        let (x, inner) = (left + em, (width - em * 2).max(0));
        let mut y = top + em;
        for &id in &dialog.lines {
            ui.set_layout(id, Rect::new(x, y, inner, line));
            if let Some(label) = ui.widget_mut::<Label>(id) {
                label.set_style(style);
            }
            y += line;
        }
        y += gap;
        if let Some((view, list)) = dialog.list {
            ui.set_layout(view, Rect::new(x, y, inner, listed.1));
            ui.set_layout(list, Rect::new(0, 0, inner, listed.0));
            y += listed.1 + gap;
        }
        for &id in &dialog.inputs {
            ui.set_layout(id, Rect::new(x, y, inner, row));
            if let Some(input) = ui.widget_mut::<TextInput<Message>>(id) {
                input.set_style(style);
            }
            y += row + gap;
        }
        if let Some(id) = dialog.for_all {
            ui.set_layout(id, Rect::new(x, y, inner, row));
            if let Some(all) = ui.widget_mut::<Checkbox<Message>>(id) {
                all.set_style(style);
            }
            y += row + gap;
        }
        // From the right, and all as wide as each other.
        let count = dialog.buttons.len() as i32;
        let each = ((inner - gap * (count - 1)) / count.max(1)).min(em * 8);
        let mut x = x + inner - each * count - gap * (count - 1);
        for &id in &dialog.buttons {
            ui.set_layout(id, Rect::new(x, y, each.max(0), row));
            if let Some(button) = ui.widget_mut::<Button<Message>>(id) {
                button.set_style(style);
            }
            x += each + gap;
        }
    }

    /// Whether a dialog had the event, as it does everything while there is one.
    pub(super) fn dialog_takes(&mut self, event: &InputEvent, now_ms: u64) -> bool {
        if self.dialog.is_none() {
            return false;
        }
        match event {
            InputEvent::Key {
                code: KeyCode::Escape,
                state: denise::ElementState::Down,
                ..
            } => self.choose(Choice::No),
            InputEvent::Text { ch } if self.next_named(*ch) => {}
            _ => self.pass(event, now_ms),
        }
        true
    }

    /// A letter typed at a list goes to the next in it that begins with that.
    fn next_named(&mut self, letter: char) -> bool {
        let Some(Dialog {
            asking: Asking::With(_, programs),
            list: Some((view, id)),
            ..
        }) = &self.dialog
        else {
            return false;
        };
        let (view, id, theme) = (*view, *id, *self.ui.theme());
        let rows = rows(programs);
        let begins = |row: usize| {
            let name = rows[row].map_or("", |at| &programs[at].name);
            let first = name.chars().next();
            first.is_some_and(|c| c.to_lowercase().eq(letter.to_lowercase()))
        };
        let Some(list) = self.ui.widget_mut::<List<Message>>(id) else {
            return false;
        };
        let after = list.selected().map_or(0, |at| at + 1);
        let next = (after..rows.len()).chain(0..after).find(|&row| begins(row));
        let row = list.preferred_height(&theme) / rows.len().max(1) as i32;
        if let Some(next) = next {
            list.set_selected(Some(next));
            // In the middle, or as near it as the list goes.
            let half = self.ui.layout(view).map_or(0, |view| view.height / 2);
            let at = Point::new(0, row * next as i32 - half);
            self.ui.set_scroll(view, at);
        }
        true
    }

    pub(super) fn choose(&mut self, choice: Choice) {
        let Some(dialog) = &self.dialog else {
            return;
        };
        let text = |id| self.ui.widget::<TextInput<Message>>(id);
        let typed = dialog
            .inputs
            .first()
            .copied()
            .and_then(text)
            .map(|i| i.text().to_owned());
        let list = |(_, id)| self.ui.widget::<List<Message>>(id);
        let row = dialog.list.and_then(list).and_then(List::selected);
        let all = |id| self.ui.widget::<Checkbox<Message>>(id);
        let for_all = dialog.for_all.and_then(all).is_some_and(Checkbox::checked);

        // A name that cannot be one leaves the dialog where it is.
        if choice == Choice::Yes
            && let Asking::RenameAll(renaming) = &dialog.asking
        {
            if renaming.work().is_none() {
                return;
            }
        } else if choice == Choice::Yes
            && !matches!(dialog.asking, Asking::Passphrase(..))
            && let Some(name) = &typed
            && let Err(why) = check(name)
        {
            if let Some(&line) = dialog.lines.last()
                && let Some(label) = self.ui.widget_mut::<Label>(line)
            {
                label.set_role(Role::Error);
                label.set_text(why);
            }
            return;
        }
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.ui.pop_scene();
        self.focus_table();
        match (dialog.asking, choice) {
            (Asking::Taken(question), choice) => {
                let answer = match choice {
                    Choice::Answer(answer) => answer,
                    _ => Answer::Stop,
                };
                // Nobody there to hear is a job that was stopped meanwhile.
                let _ = question.answer.send((answer, for_all));
            }
            (_, Choice::No) => {}
            (Asking::NewFolder(dir), _) => {
                self.start(Work::NewFolder(dir.join(typed.unwrap_or_default())));
            }
            (Asking::Rename(from), _) => {
                let typed = typed.unwrap_or_default();
                // Untouched, a name that is not text would be made into what it
                // was shown as.
                if typed != name_of(&from) {
                    let to = from.with_file_name(typed);
                    self.start(Work::Rename(vec![(from, to)]));
                }
            }
            (Asking::RenameAll(renaming), _) => {
                if let Some(work) = renaming.work() {
                    self.start(work);
                }
            }
            (Asking::With(files, mut programs), _) => {
                let program = row.and_then(|row| *rows(&programs).get(row)?);
                if let Some(at) = program {
                    self.open_files(files, Some(programs.swap_remove(at)));
                }
            }
            (Asking::Delete(paths), _) => self.start(Work::Delete(paths)),
            (Asking::Discard(all) | Asking::Empty(all), _) => self.start(Work::Discard(all)),
            (Asking::Passphrase(id, _), _) => self.open_drive(id, typed),
            (Asking::Quit, _) => {
                self.stop_jobs();
                self.quit = true;
            }
        }
    }
}

/// What went wrong in a job, if anything did.
fn problem(report: &Report) -> Option<String> {
    let first = report.problem.as_ref()?;
    Some(match report.problems {
        0 | 1 => first.clone(),
        n => format!("{first}  (and {} more)", n - 1),
    })
}

/// The program on each row of the list; the headings have none.
fn rows(programs: &[Program]) -> Vec<Option<usize>> {
    let mut rows = Vec::new();
    for (at, program) in programs.iter().enumerate() {
        if at == 0 || program.fits != programs[at - 1].fits {
            rows.push(None);
        }
        rows.push(Some(at));
    }
    rows
}

/// The one there is by its name, or how many there are.
pub(super) fn these(paths: &[PathBuf]) -> String {
    match paths {
        [path] => short(&name_of(path)),
        paths => count(paths.len()),
    }
}

/// What a dialog says, and its buttons: the first is the one that does no harm.
fn said(asking: &Asking) -> (Vec<String>, Vec<(&'static str, Choice, Role)>) {
    let (no, yes) = (Role::Base300, Role::Primary);
    let cancel = ("Cancel", Choice::No, no);
    let delete = |what: String| {
        (
            vec![
                format!("Delete {what} for good?"),
                "This does not go to the trash, and cannot be undone.".into(),
            ],
            vec![cancel, ("Delete", Choice::Yes, Role::Error)],
        )
    };
    match asking {
        Asking::NewFolder(_) => (
            vec!["A new folder called".into(), String::new()],
            vec![cancel, ("Create", Choice::Yes, yes)],
        ),
        Asking::Rename(path) => (
            vec![
                format!("Rename “{}” to", short(&name_of(path))),
                String::new(),
            ],
            vec![cancel, ("Rename", Choice::Yes, yes)],
        ),
        Asking::RenameAll(renaming) => (
            vec![
                format!("Rename {}", count(renaming.len())),
                "Leave Find empty to make whole new names:".into(),
                "* is the old name, # counts 1, 2 and ## 01, 02".into(),
                "Nothing changes yet".into(),
            ],
            vec![cancel, ("Rename", Choice::Yes, yes)],
        ),
        Asking::Delete(paths) => delete(match &paths[..] {
            [path] => format!("“{}”", short(&name_of(path))),
            paths => count(paths.len()),
        }),
        Asking::Discard(all) => delete(match &all[..] {
            [one] => format!("“{}”", short(&one.label)),
            all => count(all.len()),
        }),
        Asking::Empty(all) => (
            vec![
                format!("Empty the trash, with {} in it?", count(all.len())),
                "That is deleted for good, and cannot be put back.".into(),
            ],
            vec![cancel, ("Empty", Choice::Yes, Role::Error)],
        ),
        Asking::With(paths, _) => (
            vec![match &paths[..] {
                [path] => format!("Open “{}” with", short(&name_of(path))),
                paths => format!("Open {} with", count(paths.len())),
            }],
            vec![cancel, ("Open", Choice::Yes, yes)],
        ),
        Asking::Passphrase(_, name) => (
            vec![format!("The passphrase for “{}”", short(name))],
            vec![cancel, ("Unlock", Choice::Yes, yes)],
        ),
        Asking::Quit => (
            vec![
                "Skuff is still working. Stop and quit?".into(),
                "What is finished stays. The file it is on now is left as it was.".into(),
            ],
            vec![cancel, ("Stop and quit", Choice::Yes, Role::Error)],
        ),
        Asking::Taken(question) => {
            let name = short(&name_of(&question.taken));
            let answer = |label, answer, role| (label, Choice::Answer(answer), role);
            let mut lines = vec![format!("There is already a “{name}” here")];
            if question.folders {
                lines.push("Merging puts what is in both into one folder.".into());
            } else {
                lines.push(format!("There now:  {}", question.there));
                lines.push(format!("Coming:  {}", question.coming));
                lines.push("What is replaced goes to the trash.".into());
            }
            let replace = if question.folders { "Merge" } else { "Replace" };
            (
                lines,
                vec![
                    answer("Skip", Answer::Skip, no),
                    answer("Keep both", Answer::KeepBoth, no),
                    answer(replace, Answer::Replace, yes),
                    answer("Stop", Answer::Stop, no),
                ],
            )
        }
    }
}

/// Why this cannot be a name, if it cannot.
pub(super) fn check(name: &str) -> Result<(), &'static str> {
    if name.trim().is_empty() {
        Err("It needs a name")
    } else if name == "." || name == ".." {
        Err("That name is taken: it means a folder")
    } else if name.contains(std::path::is_separator) || name.contains('\0') {
        Err("A name cannot have a slash in it")
    } else {
        Ok(())
    }
}

/// A name with its middle taken out if it is a long one: both its beginning
/// and its ending say what it is.
pub(super) fn short(name: &str) -> String {
    cut(name, 40)
}

pub(super) fn cut(name: &str, longest: usize) -> String {
    let count = name.chars().count();
    if count <= longest {
        return name.to_owned();
    }
    let start = name.chars().take(longest - 13);
    let end = name.chars().skip(count - 12);
    start.chain(['…']).chain(end).collect()
}

pub(super) fn count(n: usize) -> String {
    format!("{n} {}", if n == 1 { "item" } else { "items" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_name() {
        for good in ["a", "blåbær.txt", "..a", " a"] {
            assert_eq!(check(good), Ok(()), "{good}");
        }
        for bad in ["", "  ", ".", "..", "a/b", "/etc", "a\0"] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_long_name_keeps_both_its_ends() {
        assert_eq!(short("note.txt"), "note.txt");
        let long = short(&format!("{}å.tar.gz", "x".repeat(300)));
        assert_eq!(long.chars().count(), 40);
        assert!(long.ends_with("å.tar.gz"));
    }
}
