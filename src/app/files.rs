//! What a hand does to files: the jobs it starts, the questions they ask, and
//! the menu they are all in.

use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;

use denise::{InputEvent, KeyCode, Point, Rect, Role};
use denise_ui::NodeId;
use denise_ui::widgets::{
    Button, Checkbox, Label, MenuEvent, MenuItem, Panel, Progress, Table, TextInput, open_menu_at,
};

use super::{App, Command, Message};
use crate::folder::{self, Key, printable};
use crate::ops::{Answer, Job, News, Question, Report, Work};

/// What a button in a dialog says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Yes,
    No,
    Answer(Answer),
}

/// What a dialog is about.
enum Asking {
    NewFolder(PathBuf),
    Rename(PathBuf),
    Taken(Question),
    Delete(Vec<PathBuf>),
    Quit,
}

pub struct Dialog {
    asking: Asking,
    panel: NodeId,
    lines: Vec<NodeId>,
    input: Option<NodeId>,
    for_all: Option<NodeId>,
    buttons: Vec<NodeId>,
}

/// What is to be pasted.
pub struct Clip {
    cut: bool,
    paths: Vec<PathBuf>,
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

    /// Ends what is being done, leaving no file half-way.
    pub fn stop_jobs(&mut self) {
        // All told first, and then waited for.
        self.jobs.iter().for_each(Job::stop);
        self.jobs.clear();
    }

    fn start(&mut self, work: Work) {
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
                        done.push((job.undoing, report));
                        return false;
                    }
                    Err(TryRecvError::Empty) => return true,
                    // It fell over, which its thread has said on stderr.
                    Err(TryRecvError::Disconnected) => {
                        let problem = Some("something went wrong in Skuff".to_owned());
                        done.push((
                            job.undoing,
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
        for (undoing, report) in done {
            self.done(undoing, report);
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
            && let Some(question) = self.asked.pop_front()
        {
            self.ask(Asking::Taken(question));
        }
    }

    fn done(&mut self, undoing: bool, report: Report) {
        if !undoing && !report.steps.is_empty() {
            self.undo.push(report.steps);
        }
        self.notice = match report.problem {
            Some(first) => {
                let more = match report.problems {
                    0 | 1 => String::new(),
                    n => format!("  (and {} more)", n - 1),
                };
                Some((Role::Error, format!("{first}{more}")))
            }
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
            let made = report.made.iter();
            let here = made.filter(|path| path.parent() == Some(&tab.dir));
            tab.refresh(here.filter_map(|p| p.file_name()).map(Into::into).collect());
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
        let needs_some = !matches!(command, Command::Paste | Command::NewFolder | Command::Undo);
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
                self.clip = Some(Clip { cut, paths: chosen });
            }
            Command::Paste => match self.clip.take() {
                Some(Clip { cut: true, paths }) => {
                    self.start(Work::Move {
                        from: paths,
                        to: dir,
                    });
                }
                Some(clip) => {
                    self.start(Work::Copy {
                        from: clip.paths.clone(),
                        to: dir,
                    });
                    // A copy can be pasted again.
                    self.clip = Some(clip);
                }
                None => {}
            },
            Command::CopyOver | Command::MoveOver => {
                let Some(to) = other else {
                    return;
                };
                self.start(if command == Command::CopyOver {
                    Work::Copy { from: chosen, to }
                } else {
                    Work::Move { from: chosen, to }
                });
            }
            Command::Trash => self.start(Work::Trash(chosen)),
            Command::Delete => self.ask(Asking::Delete(chosen)),
            Command::NewFolder => self.ask(Asking::NewFolder(dir)),
            Command::Rename => match one {
                Some(path) if chosen.len() == 1 => self.ask(Asking::Rename(path)),
                _ => {
                    let said = "One at a time: Skuff does not rename several at once yet";
                    self.notice = Some((Role::BaseContent, said.into()));
                }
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
        let one = self.panes[index].tab().marked.len() == 1;
        let mut rows = vec![
            Some(("Open", "Enter", one, Command::Open)),
            None,
            Some(("Cut", "Cmd+X", some, Command::Cut)),
            Some(("Copy", "Cmd+C", some, Command::Copy)),
            Some(("Paste", "Cmd+V", self.clip.is_some(), Command::Paste)),
            None,
        ];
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
                    some,
                    Command::MoveOver,
                )),
                None,
            ]);
        }
        rows.extend([
            Some(("Rename…", "F2", one, Command::Rename)),
            Some(("Move to the trash", "Delete", some, Command::Trash)),
            None,
            Some(("New folder…", "Cmd+Shift+N", true, Command::NewFolder)),
            Some(("Undo", "Cmd+Z", !self.undo.is_empty(), Command::Undo)),
        ]);
        let anchor = self.panes[index].nodes.table;
        self.show_menu(anchor, Rect::new(at.x, at.y, 1, 1), &rows, |item, _| item);
    }

    /// The menu behind the button: what is about the window, not about a file.
    pub(super) fn open_main_menu(&mut self, index: usize) {
        let split = self.is_split();
        let (paste, undo) = (self.clip.is_some(), !self.undo.is_empty());
        let view = self.panes[index].tab().view.clone();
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
        let rows = [
            Some(("New folder…", "Cmd+Shift+N", true, Command::NewFolder)),
            Some(("New tab", "Cmd+T", true, Command::NewTab)),
            None,
            Some(("Paste", "Cmd+V", paste, Command::Paste)),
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

    fn show_menu(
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

    fn ask(&mut self, asking: Asking) {
        let (lines, buttons) = said(&asking);
        let name = match &asking {
            Asking::NewFolder(_) => Some("New folder".to_owned()),
            Asking::Rename(path) => Some(name_of(path)),
            _ => None,
        };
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
        let mut typed = None;
        let input = name.map(|text| {
            let input = TextInput::new().with_submit(Message::Choice(Choice::Yes));
            let id = ui.add(scene, input, nowhere).expect(HERE);
            typed = Some((id, text));
            id
        });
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
        let first = input.or(buttons.first().copied());
        self.dialog = Some(Dialog {
            asking,
            panel,
            lines,
            input,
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
        let rows = i32::from(dialog.input.is_some()) + i32::from(dialog.for_all.is_some()) + 1;
        let height = em * 2 + line * dialog.lines.len() as i32 + (row + gap) * rows;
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
        if let Some(id) = dialog.input {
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
            _ => self.pass(event, now_ms),
        }
        true
    }

    pub(super) fn choose(&mut self, choice: Choice) {
        let Some(dialog) = &self.dialog else {
            return;
        };
        let text = |id| self.ui.widget::<TextInput<Message>>(id);
        let typed = dialog.input.and_then(text).map(|i| i.text().to_owned());
        let all = |id| self.ui.widget::<Checkbox<Message>>(id);
        let for_all = dialog.for_all.and_then(all).is_some_and(Checkbox::checked);

        // A name that cannot be one leaves the dialog where it is.
        if choice == Choice::Yes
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
                    self.start(Work::Rename { from, to });
                }
            }
            (Asking::Delete(paths), _) => self.start(Work::Delete(paths)),
            (Asking::Quit, _) => {
                self.stop_jobs();
                self.quit = true;
            }
        }
    }
}

/// What a dialog says, and its buttons: the first is the one that does no harm.
fn said(asking: &Asking) -> (Vec<String>, Vec<(&'static str, Choice, Role)>) {
    let (no, yes) = (Role::Base300, Role::Primary);
    let cancel = ("Cancel", Choice::No, no);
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
        Asking::Delete(paths) => {
            let what = match &paths[..] {
                [path] => format!("“{}”", short(&name_of(path))),
                paths => count(paths.len()),
            };
            (
                vec![
                    format!("Delete {what} for good?"),
                    "This does not go to the trash, and cannot be undone.".into(),
                ],
                vec![cancel, ("Delete", Choice::Yes, Role::Error)],
            )
        }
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
fn check(name: &str) -> Result<(), &'static str> {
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

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    printable(&name.to_string_lossy())
}

/// A name with its middle taken out if it is a long one: both its beginning
/// and its ending say what it is.
fn short(name: &str) -> String {
    const LONGEST: usize = 40;
    let count = name.chars().count();
    if count <= LONGEST {
        return name.to_owned();
    }
    let start = name.chars().take(LONGEST - 13);
    let end = name.chars().skip(count - 12);
    start.chain(['…']).chain(end).collect()
}

fn count(n: usize) -> String {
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
