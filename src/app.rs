//! The browser itself: what is on screen, and what a hand does to it.
//!
//! It never learns whether it is in a window or on a bare screen; `main.rs`
//! has the two ways of showing it.

mod drag;
mod drives;
mod files;
mod look;
mod rename;

use std::collections::VecDeque;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use denise::icon::Icon;
use denise::{
    ElementState, InputEvent, KeyCode, Modifiers, PointerButton, Rect, Role, Size, Theme,
};
use denise_text::{GlyphSource, TextStyle};
use denise_ui::widgets::{
    Align, Button, Column, Label, List, ListItem, MenuEvent, Panel, Progress, SortOrder, Table,
    TextInput,
};
use denise_ui::{NodeId, TabEvent, Tabs, Ui};

use crate::archive;
use crate::clipboard::{Clip, Clipboard};
use crate::crumbs::Crumbs;
use crate::drives::{self as plug, Drive};
use crate::folder::{self, Key};
use crate::icons;
use crate::opener;
use crate::ops::{Job, Question, Step};
use crate::places::{self, Place};
use crate::programs::{self, Program};
use crate::tab::Tab;
use crate::trash;
use drag::Hold;
use files::{Choice, Dialog};
use look::Look;

/// What the widgets say. The first number is the pane: 0 or 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Place(usize),
    Tab(usize, TabEvent),
    Select(usize, usize),
    Open(usize, usize),
    Header(usize, usize),
    Back(usize),
    Forward(usize),
    Up(usize),
    /// A step of the way here, or the space beside them.
    Step(usize, Option<usize>),
    Grid(usize),
    Main(usize),
    PathEntered(usize),
    FilterEntered(usize),
    Menu(MenuEvent),
    Choice(Choice),
    StopJobs,
    Look,
}

/// What a key does before any widget sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Path,
    Filter,
    /// In the folders below, by what is in files or by name; or by the other of
    /// the two than now.
    Search(Option<bool>),
    InFolder,
    Hidden,
    Grid,
    Panes,
    OtherPane,
    Again,
    Back,
    Forward,
    Up,
    Sort(Key),
    Leave,
    Quit,
    Open,
    OpenWith,
    Look,
    Copy,
    Cut,
    Paste,
    CopyOver,
    MoveOver,
    Rename,
    NewFolder,
    Trash,
    Delete,
    Empty,
    Undo,
    Eject,
}

/// The command for a key, if it is one. `in_text` is whether the key is being
/// typed into a field, which has uses of its own for some.
fn command(code: KeyCode, held: Modifiers, in_text: bool) -> Option<Command> {
    let shift = held.contains(Modifiers::SHIFT);
    let alt = held.contains(Modifiers::ALT);
    // AltGr is Ctrl and Alt together on some systems, and types characters.
    let ctrl = held.contains(Modifiers::CTRL) && !alt;
    // ⌘ on a Mac, where Ctrl does as well.
    let primary = ctrl || (cfg!(target_os = "macos") && held.contains(Modifiers::SUPER));
    Some(match code {
        KeyCode::Tab if ctrl && shift => Command::PreviousTab,
        KeyCode::Tab if ctrl => Command::NextTab,
        KeyCode::T if primary => Command::NewTab,
        KeyCode::W if primary => Command::CloseTab,
        KeyCode::L if primary => Command::Path,
        KeyCode::F if primary && shift => Command::Search(None),
        KeyCode::F if primary => Command::Filter,
        KeyCode::H if ctrl => Command::Hidden,
        KeyCode::G if primary => Command::Grid,
        KeyCode::R if primary => Command::Again,
        KeyCode::Q if primary => Command::Quit,
        KeyCode::Digit1 if primary => Command::Sort(Key::Name),
        KeyCode::Digit2 if primary => Command::Sort(Key::Size),
        KeyCode::Digit3 if primary => Command::Sort(Key::Modified),
        KeyCode::Enter | KeyCode::NumpadEnter if primary && !in_text => Command::OpenWith,
        KeyCode::Enter | KeyCode::NumpadEnter if shift && !in_text => Command::InFolder,
        KeyCode::Space if held == Modifiers::NONE && !in_text => Command::Look,
        // In a field these are about its text, or will be.
        KeyCode::C if primary && !in_text => Command::Copy,
        KeyCode::X if primary && !in_text => Command::Cut,
        KeyCode::V if primary && !in_text => Command::Paste,
        KeyCode::Z if primary && !shift && !in_text => Command::Undo,
        KeyCode::Delete if shift && !in_text => Command::Delete,
        KeyCode::Delete if !in_text => Command::Trash,
        // A Mac's keyboard has no other key for it.
        KeyCode::Backspace if primary && !in_text => Command::Trash,
        KeyCode::N if primary && shift => Command::NewFolder,
        KeyCode::F2 => Command::Rename,
        KeyCode::F3 => Command::Panes,
        KeyCode::F5 if shift => Command::CopyOver,
        KeyCode::F6 if shift => Command::MoveOver,
        KeyCode::F5 => Command::Again,
        KeyCode::F6 => Command::OtherPane,
        KeyCode::ArrowLeft if alt && !in_text => Command::Back,
        KeyCode::ArrowRight if alt && !in_text => Command::Forward,
        KeyCode::ArrowUp if alt => Command::Up,
        KeyCode::Backspace if !in_text => Command::Up,
        KeyCode::Escape => Command::Leave,
        _ => return None,
    })
}

/// Files, and the programs there are to open them with.
type Offer = (Vec<PathBuf>, io::Result<Option<Vec<Program>>>);

/// One pane's widgets.
#[derive(Clone, Copy)]
struct Nodes {
    tabs: NodeId,
    back: NodeId,
    forward: NodeId,
    up: NodeId,
    /// The way here, and the field that takes its place to type another.
    crumbs: NodeId,
    path: NodeId,
    filter: NodeId,
    grid: NodeId,
    menu: NodeId,
    table: NodeId,
    /// Said in the middle of a list with nothing in it.
    empty: NodeId,
}

impl Nodes {
    const fn all(&self) -> [NodeId; 11] {
        [
            self.tabs,
            self.back,
            self.forward,
            self.up,
            self.crumbs,
            self.path,
            self.filter,
            self.grid,
            self.menu,
            self.table,
            self.empty,
        ]
    }
}

struct Pane {
    tabs: Vec<Tab>,
    current: usize,
    nodes: Nodes,
    /// What the widgets were last made for.
    made_for: Listing,
}

/// What is in a list, which decides its columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listing {
    Folder,
    /// What was found below, by name or by what is in files.
    Below,
    Inside,
    Trash,
}

impl Listing {
    fn of(tab: &Tab) -> Self {
        match (tab.deep, tab.inside) {
            _ if trash::is(&tab.dir) => Self::Trash,
            (false, _) => Self::Folder,
            (true, false) => Self::Below,
            (true, true) => Self::Inside,
        }
    }

    /// The columns there are if there is room, and what each sorts by.
    fn columns(self) -> Vec<(&'static str, Option<Key>)> {
        let mut columns = vec![("Name", Some(Key::Name))];
        columns.extend((self == Self::Inside).then_some(("Line", None)));
        columns.extend(match self {
            Self::Folder => None,
            Self::Below | Self::Inside => Some(("Folder", None)),
            Self::Trash => Some(("Was in", None)),
        });
        let when = if self == Self::Trash {
            "Thrown away"
        } else {
            "Modified"
        };
        columns.extend([("Size", Some(Key::Size)), (when, Some(Key::Modified))]);
        columns
    }
}

impl Pane {
    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.current]
    }
}

pub struct App {
    pub ui: Ui<Message>,
    panes: Vec<Pane>,
    /// The pane keys and places act on.
    active: usize,
    places: Vec<Place>,
    /// The place on each row of the side bar; the headings have none.
    rows: Vec<Option<usize>>,
    /// What the drives say of the room they have left.
    room: Receiver<(PathBuf, u64)>,
    /// The drives plugged in, and who says when that changes.
    drives: Vec<Drive>,
    plugged: Receiver<Vec<Drive>>,
    /// What opens and ejects them, what it says of it, and how many it is at.
    drive_work: fn(plug::Task, Sender<plug::Done>),
    drive_done: (Sender<plug::Done>, Receiver<plug::Done>),
    at_drives: usize,
    /// The drive being opened, and the pane and folder it was asked from.
    opening: Option<(String, usize, PathBuf)>,
    /// What `Eject` in the open menu is about.
    to_eject: Option<String>,
    /// What opens files, and what it says of those it could not.
    opener: fn(Vec<PathBuf>, Option<Program>, Sender<String>),
    unopened: (Sender<String>, Receiver<String>),
    /// What finds the programs to choose among, and what it is finding.
    finder: fn(&[PathBuf]) -> io::Result<Option<Vec<Program>>>,
    offer: Option<Receiver<Offer>>,
    side: NodeId,
    sidebar: NodeId,
    status: NodeId,
    /// How far a job has come, and the button that stops it.
    bar: NodeId,
    stop: NodeId,
    /// Said in the status bar until the next thing is done.
    notice: Option<(Role, String)>,
    jobs: Vec<Job>,
    /// What was taken out of archives to be opened, each in a folder that comes
    /// before it.
    taken_out: Vec<PathBuf>,
    /// When they were last looked at.
    looked_ms: u64,
    /// Questions they have, until there is room for one.
    asked: VecDeque<Question>,
    dialog: Option<Dialog>,
    look: Option<Look>,
    /// What the pointer has hold of, and the card and the words beside it.
    hold: Option<Hold>,
    held: (NodeId, NodeId),
    /// When to read the folders again, after another program was given files.
    look_again_ms: Option<u64>,
    /// What the rows of the open menu do.
    menu: Vec<Option<Command>>,
    clipboard: Clipboard,
    /// What is being fetched from it, and the folder it is to go in.
    pasting: Option<(PathBuf, Receiver<io::Result<Option<Clip>>>)>,
    /// What each job did, for taking back the last.
    undo: Vec<Vec<Step>>,
    size: Size,
    scale: f32,
    /// The text size in logical pixels, which everything else is measured in.
    font_size: u16,
    /// Unscaled, for when the window moves to another display.
    theme: Theme,
    title: String,
    pub quit: bool,
}

impl App {
    pub fn new(size: Size, scale: f32, start: &Path, theme: Theme, font_size: u16) -> Self {
        let mut ui = Ui::new(size, theme.scaled(scale));
        let root = ui.root();
        let nowhere = Rect::new(0, 0, 0, 0);
        const HERE: &str = "the root takes children";
        // More places than there is room for can be scrolled to.
        let side = Panel::filled(Role::Base200);
        let side = ui.add(root, side, nowhere).expect(HERE);
        ui.set_scrollable(side, true);
        let sidebar = List::inert([""; 0])
            .on_activate(Message::Place)
            .activate_on_click()
            .soft(Role::Base200);
        let sidebar = ui.add(side, sidebar, nowhere).expect(HERE);
        let mut add = |widget: Added| {
            let id = match widget {
                Added::Crumbs(w) => ui.add(root, w, nowhere),
                Added::Tabs(w) => ui.add(root, w, nowhere),
                Added::Button(w) => ui.add(root, w, nowhere),
                Added::Input(w) => ui.add(root, w, nowhere),
                Added::Table(w) => ui.add(root, w, nowhere),
                Added::Label(w) => ui.add(root, w, nowhere),
                Added::Progress(w) => ui.add(root, w, nowhere),
            };
            // `add` refuses only a parent that is gone, and the root never is.
            id.expect(HERE)
        };
        let panes = vec![
            Pane {
                tabs: vec![Tab::new(start.to_path_buf())],
                current: 0,
                nodes: pane::<0>(&mut add),
                made_for: Listing::Folder,
            },
            Pane {
                tabs: Vec::new(),
                current: 0,
                nodes: pane::<1>(&mut add),
                made_for: Listing::Folder,
            },
        ];
        let status = add(Added::Label(
            Label::new("").with_align(Align::Start, Align::Center),
        ));
        let bar = add(Added::Progress(Progress::new(0.0)));
        let stop = add(Added::Button(
            Button::new("Stop", Message::StopJobs).with_role(Role::Base300),
        ));
        for pane in &panes {
            for (id, tip) in [
                (pane.nodes.back, "Back (Alt+Left)"),
                (pane.nodes.forward, "Forward (Alt+Right)"),
                (pane.nodes.up, "Up (Backspace)"),
                (pane.nodes.grid, "Grid or list (Ctrl+G)"),
                (pane.nodes.menu, "Menu"),
            ] {
                ui.set_tooltip(id, tip);
            }
        }
        let held = drag::card(&mut ui);
        let mut app = Self {
            ui,
            panes,
            active: 0,
            places: Vec::new(),
            rows: Vec::new(),
            room: channel().1,
            drives: Vec::new(),
            plugged: plug::watch(),
            drive_work: plug::start,
            drive_done: channel(),
            at_drives: 0,
            opening: None,
            to_eject: None,
            opener: opener::open,
            unopened: channel(),
            finder: programs::find,
            offer: None,
            side,
            sidebar,
            status,
            bar,
            stop,
            notice: None,
            jobs: Vec::new(),
            taken_out: Vec::new(),
            looked_ms: 0,
            asked: VecDeque::new(),
            dialog: None,
            look: None,
            hold: None,
            held,
            look_again_ms: None,
            menu: Vec::new(),
            clipboard: Clipboard::new(),
            pasting: None,
            undo: Vec::new(),
            size,
            scale,
            font_size,
            theme,
            title: String::new(),
            quit: false,
        };
        app.look_for_places();
        app.lay_out();
        app.focus_table();
        app
    }

    pub fn set_font(&mut self, face: Box<dyn GlyphSource>) {
        let font = self.ui.add_font(face);
        self.ui.set_default_font(font);
        self.lay_out();
    }

    /// What the window's title should say: the folder being looked at.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether a folder or a file is still being read, programs looked for, the
    /// clipboard asked, or a drive opened or ejected.
    pub fn is_loading(&self) -> bool {
        let mut tabs = self.panes.iter().flat_map(|p| &p.tabs);
        self.is_looking()
            || self.offer.is_some()
            || self.pasting.is_some()
            || self.at_drives > 0
            || tabs.any(Tab::is_loading)
    }

    /// When to be updated again, if nothing happens.
    pub fn next_wake_ms(&self) -> Option<u64> {
        let own = [self.drag_wake_ms(), self.look_again_ms, self.look_wake_ms()];
        let all = own.into_iter().chain([self.ui.next_wake_ms()]);
        all.flatten().min()
    }

    fn is_split(&self) -> bool {
        !self.panes[1].tabs.is_empty()
    }

    fn style(&self) -> TextStyle {
        TextStyle {
            size_px: (f32::from(self.font_size) * self.scale).round() as u16,
            font: self.ui.default_font(),
        }
    }

    // ------------------------------------------------------------- the layout

    /// Puts everything where it goes at this size, and in this size of text.
    fn lay_out(&mut self) {
        let style = self.style();
        let em = i32::from(style.size_px);
        let row = em * 2;
        let gap = em / 2;
        let (width, height) = (self.size.width as i32, self.size.height as i32);

        // The places give way before the folder does.
        let side = if width >= em * 45 { em * 16 } else { 0 };
        let floor = (height - row).max(0);
        self.ui.set_visible(self.side, side > 0);
        let card = Rect::new(gap, gap, side - gap, (height - gap * 2).max(0));
        self.ui.set_layout(self.side, card);
        let theme = *self.ui.theme();
        let mut tall = 0;
        if let Some(list) = self.ui.widget_mut::<List<Message>>(self.sidebar) {
            list.set_style(style);
            tall = list.preferred_height(&theme);
        }
        self.ui.set_layout(
            self.sidebar,
            Rect::new(gap / 2, gap / 2, (side - gap * 2).max(0), tall),
        );
        if let Some(label) = self.ui.widget_mut::<Label>(self.status) {
            label.set_style(style);
        }
        self.ui.set_tooltip_size(style.size_px);

        let split = self.is_split();
        let count = if split { 2 } else { 1 };
        let pane_width = (width - side - gap * (count + 1)) / count;
        for index in 0..2 {
            let nodes = self.panes[index].nodes;
            for id in nodes.all() {
                self.ui.set_visible(id, index == 0 || split);
            }
            let x = side + gap + (pane_width + gap) * index as i32;
            let right = x + pane_width;
            // One tab is nothing to choose between. Both panes have them if
            // one does, so that their lists begin at the same height.
            let tabs = if self.panes.iter().any(|p| p.tabs.len() > 1) {
                row + gap
            } else {
                0
            };
            let bar = gap + tabs;
            let list = bar + row + gap;
            let step = row + gap / 2;
            // A narrow pane is for the path; the menu has the rest.
            let roomy = pane_width >= em * 28;
            let filter = (pane_width / 4).min(em * 12);
            let menu = right - row;
            let grid = if roomy { menu - step } else { menu };
            let filter_x = grid - gap - filter;
            let up = x + if roomy { step * 2 } else { step };
            let path = up + row + gap;
            let path = Rect::new(path, bar, filter_x - gap - path, row);
            let table = Rect::new(x, list, pane_width, floor - list);
            for (id, at) in [
                (nodes.tabs, Rect::new(x, gap, pane_width, row)),
                (nodes.back, Rect::new(x, bar, row, row)),
                (nodes.forward, Rect::new(x + step, bar, row, row)),
                (nodes.up, Rect::new(up, bar, row, row)),
                (nodes.crumbs, path),
                (nodes.path, path),
                (nodes.filter, Rect::new(filter_x, bar, filter, row)),
                (nodes.grid, Rect::new(grid, bar, row, row)),
                (nodes.menu, Rect::new(menu, bar, row, row)),
                (nodes.table, table),
                (nodes.empty, Rect::new(x, list + row * 3, pane_width, row)),
            ] {
                let (width, height) = (at.width.max(0), at.height.max(0));
                self.ui.set_layout(id, Rect::new(at.x, at.y, width, height));
            }
            let shown = index == 0 || split;
            self.ui.set_visible(nodes.tabs, shown && tabs > 0);
            self.ui.set_visible(nodes.forward, shown && roomy);
            self.ui.set_visible(nodes.grid, shown && roomy);
            self.ui.set_visible(nodes.path, false);
            if let Some(crumbs) = self.ui.widget_mut::<Crumbs<Message>>(nodes.crumbs) {
                crumbs.set_style(style);
            }
            if let Some(empty) = self.ui.widget_mut::<Label>(nodes.empty) {
                empty.set_style(style);
            }

            if let Some(tabs) = self.ui.widget_mut::<Tabs<Message>>(nodes.tabs) {
                tabs.set_style(style);
            }
            for id in [nodes.path, nodes.filter] {
                if let Some(input) = self.ui.widget_mut::<TextInput<Message>>(id) {
                    input.set_style(style);
                }
            }
            // A narrow pane is for names: the date goes first, then the size.
            let listing = self.panes[index].made_for;
            let inside = listing == Listing::Inside;
            let deep = listing != Listing::Folder;
            let more = em * (i32::from(deep) * 12 + i32::from(inside) * 24);
            let columns = listing.columns().into_iter().filter_map(|(name, key)| {
                let (room, column) = match (key, name) {
                    (Some(Key::Name), _) | (None, "Line") => (0, Column::flex(name)),
                    (None, _) => (i32::from(inside) * em * 34, Column::flex(name).muted()),
                    (Some(Key::Size), _) => {
                        let column = Column::new(name, em * 5).align_end().muted();
                        (em * 22 + more, column)
                    }
                    (Some(Key::Modified), _) => {
                        let column = Column::new(name, em * 10).align_end().muted();
                        (em * 34 + more, column)
                    }
                };
                (pane_width >= room).then_some(column)
            });
            let columns = columns.collect();
            if let Some(table) = self.ui.widget_mut::<Table<Message>>(nodes.table) {
                *table = table_of(index, columns)
                    .with_style(style)
                    .with_row_height(row);
            }
            if index == 0 || split {
                self.show(index);
            }
        }
        self.lay_out_status();
        self.lay_out_look();
        self.lay_out_dialog();
    }

    /// Shows a pane's tab as it stands.
    fn show(&mut self, index: usize) {
        let pane = &self.panes[index];
        let nodes = pane.nodes;
        let em = u32::from(self.style().size_px);
        let labels: Vec<String> = pane.tabs.iter().map(Tab::title).collect();
        let current = pane.current;
        let tab = &pane.tabs[current];
        // What was found is in many folders, and there is a column for which.
        let listing = Listing::of(tab);
        if pane.made_for != listing {
            if let Some(input) = self.ui.widget_mut::<TextInput<Message>>(nodes.filter) {
                *input = filter_of(index, listing);
            }
            self.panes[index].made_for = listing;
            self.lay_out();
            return;
        }
        if let Some(tabs) = self.ui.widget_mut::<Tabs<Message>>(nodes.tabs) {
            tabs.set_close_buttons(labels.len() > 1);
            tabs.set_labels(labels);
            tabs.set_selected(current);
        }
        self.ui.set_enabled(nodes.back, tab.can_go_back());
        self.ui.set_enabled(nodes.forward, tab.can_go_forward());
        self.ui.set_enabled(nodes.up, tab.above().is_some());
        let steps = steps(&tab.dir, places::home().as_deref());
        if let Some(crumbs) = self.ui.widget_mut::<Crumbs<Message>>(nodes.crumbs) {
            crumbs.set_steps(steps.into_iter().map(|(name, _)| name).collect());
        }
        if let Some(button) = self.ui.widget_mut::<Button<Message>>(nodes.grid) {
            // What pressing it gives.
            button.set_icon(Some(if tab.view.grid {
                &icons::LIST
            } else {
                &icons::GRID
            }));
        }
        let hidden = tab.entries.iter().filter(|e| e.hidden).count();
        let nothing = if !tab.shown.is_empty() || tab.is_loading() {
            String::new()
        } else if !tab.view.filter.is_empty() {
            let said = if listing == Listing::Trash {
                "No such name in the trash"
            } else if !tab.deep {
                "No such name here (Ctrl+Shift+F looks below)"
            } else if tab.inside {
                "No file here or below has that in it"
            } else {
                "No such name here or below"
            };
            let hint = if tab.deep && !tab.view.hidden {
                " (Ctrl+H for hidden ones)"
            } else {
                ""
            };
            format!("{said}{hint}")
        } else if hidden > 0 {
            format!("Nothing but {hidden} hidden here (Ctrl+H shows them)")
        } else if listing == Listing::Trash {
            "The trash is empty".into()
        } else {
            "This folder is empty".into()
        };
        if let Some(empty) = self.ui.widget_mut::<Label>(nodes.empty) {
            empty.set_text(nothing);
        }
        let path = tab.dir.to_string_lossy();
        for (id, text) in [
            (nodes.path, path.as_ref()),
            (nodes.filter, &tab.view.filter),
        ] {
            // Setting it puts the caret at the end, so only where it differs.
            if self
                .ui
                .widget::<TextInput<Message>>(id)
                .is_some_and(|i| i.text() != text)
                && let Some(input) = self.ui.widget_mut::<TextInput<Message>>(id)
            {
                input.set_text(text);
            }
        }
        if let Some(table) = self.ui.widget_mut::<Table<Message>>(nodes.table) {
            let shown = || tab.shown.iter().map(|&i| &tab.entries[i]);
            table.set_rows(shown().map(|entry| cells(entry, listing)));
            table.set_icons(shown().map(icons::of));
            table.set_tiles(tab.view.grid.then(|| Size::new(em * 7, em * 7)));
            let mut columns = listing.columns().into_iter();
            let column = columns.position(|(_, key)| key == Some(tab.view.key));
            let order = if tab.view.descending {
                SortOrder::Descending
            } else {
                SortOrder::Ascending
            };
            table.set_sorted(column.map(|c| (c, order)));
            table.set_selected(tab.selected);
            table.set_marked(tab.marked.iter().copied());
            table.set_scroll(tab.scroll);
        }
    }

    /// Brings the row chosen onto the screen, where it is not.
    fn reveal(&mut self, index: usize) {
        let pane = &mut self.panes[index];
        let id = pane.nodes.table;
        let Some(row) = pane.tab().selected else {
            return;
        };
        let Some(bounds) = self.ui.layout(id) else {
            return;
        };
        let theme = *self.ui.theme();
        if let Some(table) = self.ui.widget_mut::<Table<Message>>(id) {
            table.reveal(row, &theme, bounds);
            pane.tab().scroll = table.scroll();
        }
    }

    /// Reads the places anew, and asks the drives how full they are.
    fn look_for_places(&mut self) {
        self.places = places::all(&self.drives);
        self.room = places::measure(&self.places);
        self.show_places();
    }

    fn show_places(&mut self) {
        let mut items = Vec::new();
        self.rows.clear();
        for (heading, drive) in [("Places", false), ("Drives", true)] {
            let places = self.places.iter().enumerate();
            for (n, (at, place)) in places.filter(|(_, p)| p.drive == drive).enumerate() {
                if n == 0 {
                    items.push(ListItem::new(heading).disabled());
                    self.rows.push(None);
                }
                let free = match place.free {
                    Some(n) => Some(format!("{} free", folder::size(n))),
                    None if place.locked => Some("Locked".into()),
                    None => None,
                };
                let item = ListItem::new(place.label.clone()).with_leading_icon(place.icon);
                items.push(item.with_trailing(free.unwrap_or_default()));
                self.rows.push(Some(at));
            }
        }
        if let Some(list) = self.ui.widget_mut::<List<Message>>(self.sidebar) {
            list.set_items(items);
        }
    }

    /// The path is a field only while it is being typed in.
    fn show_crumbs(&mut self) {
        for index in 0..self.panes.len() {
            let Nodes { path, crumbs, .. } = self.panes[index].nodes;
            if self.panes[index].tabs.is_empty()
                || self.ui.visible(crumbs)
                || self.ui.focused() == Some(path)
            {
                continue;
            }
            self.ui.set_visible(path, false);
            self.ui.set_visible(crumbs, true);
            // Whatever was typed and not gone to is forgotten.
            self.show(index);
        }
    }

    fn show_status(&mut self) {
        // The pane keys go to has its row in the accent, the other in grey.
        for (index, pane) in self.panes.iter().enumerate() {
            let role = if index == self.active {
                Role::Primary
            } else {
                Role::Base300
            };
            if let Some(table) = self.ui.widget_mut::<Table<Message>>(pane.nodes.table) {
                table.set_role(role);
            }
        }
        let notice = self.notice.clone();
        let tab = self.panes[self.active].tab();
        let count = tab.shown.len();
        let mut said = format!("{count} {}", if count == 1 { "item" } else { "items" });
        if tab.deep && !tab.view.filter.is_empty() {
            said = match (tab.is_searching(), tab.more) {
                (true, _) => format!("Searching…  {count} found"),
                (_, true) => format!("The first {count} found"),
                _ => format!("{count} found"),
            };
            if tab.unread > 0 {
                said += &format!(", {} could not be read", tab.unread);
            }
        } else if tab.unread > 0 {
            let disks = if tab.unread == 1 { "disk" } else { "disks" };
            said += &format!(", and {} {disks} did not answer", tab.unread);
        }
        let hidden = tab.entries.iter().filter(|e| e.hidden).count();
        if hidden > 0 && !tab.view.hidden {
            said += &format!(", {hidden} hidden");
        }
        let marked: Vec<_> = tab.marked_entries().collect();
        match marked[..] {
            [] => {}
            // For what was found, the way to it; in the trash, where it was.
            [one] => {
                let way = one.was.as_deref().unwrap_or(Path::new(&one.name));
                let name = folder::printable(&way.to_string_lossy());
                said += &format!("  ·  {name}");
            }
            _ => said += &format!("  ·  {} selected", marked.len()),
        }
        // Folders have none, and are not counted as nothing.
        let sizes: Vec<u64> = marked.iter().filter_map(|e| e.size).collect();
        if !sizes.is_empty() {
            let sum = sizes.iter().fold(0, |sum: u64, &n| sum.saturating_add(n));
            said += &format!("  ·  {}", folder::size(sum));
        }
        if tab.is_loading() && !tab.is_searching() {
            said = "Reading…".into();
        }
        let error = tab.error.clone().map(|e| (Role::Error, e));
        let (role, mut said) = error.or(notice).unwrap_or((Role::BaseContent, said));
        self.title = format!("{} — Skuff", tab.title());
        let at_work = self.at_work();
        if let Some((doing, part)) = at_work {
            // Something gone wrong is not hidden by the next thing.
            if role != Role::Error {
                said = doing;
            }
            self.show_work(part);
        }
        let tab = self.panes[self.active].tab();
        let here = self.places.iter().position(|p| p.dir == tab.dir);
        let here = self.rows.iter().position(|&at| at.is_some() && at == here);
        if let Some(list) = self.ui.widget_mut::<List<Message>>(self.sidebar) {
            list.set_selected(here);
        }
        if let Some(label) = self.ui.widget_mut::<Label>(self.status) {
            label.set_role(role);
            label.set_text(said);
        }
    }

    // -------------------------------------------------------------- the hands

    /// Takes a batch of input, and whatever folders have been read since.
    pub fn update(&mut self, events: &[InputEvent], now_ms: u64) {
        // What a command's own key types is not typed as well.
        let mut taken = false;
        for event in events {
            if !matches!(event, InputEvent::SurfaceResized { .. }) {
                if self.dialog_takes(event, now_ms) {
                    taken = false;
                    continue;
                }
                if self.ui.popup_open() {
                    self.pass(event, now_ms);
                    continue;
                }
                if self.look_takes(event, now_ms) || self.drag_takes(event, now_ms) {
                    continue;
                }
            }
            match *event {
                InputEvent::SurfaceResized { size, scale_factor } => {
                    self.ui.close_popup();
                    self.ui.handle(std::slice::from_ref(event));
                    self.size = size;
                    if scale_factor != self.scale {
                        self.scale = scale_factor;
                        self.ui.set_theme(self.theme.scaled(scale_factor));
                    }
                    self.keep_scroll();
                    self.lay_out();
                }
                // Held down, it would open and close a preview over and over.
                InputEvent::Key {
                    code: KeyCode::Space,
                    repeat: true,
                    ..
                } if !self.in_text() => {}
                InputEvent::Key {
                    code,
                    state: ElementState::Down,
                    modifiers,
                    ..
                } => {
                    let doing = command(code, modifiers, self.in_text());
                    // A button that has the keyboard is pressed with it.
                    let list = Some(self.panes[self.active].nodes.table);
                    let on_list = self.ui.focused() == list;
                    let doing = doing.filter(|&c| c != Command::Look || on_list);
                    taken = doing.is_some();
                    match doing {
                        Some(doing) => self.run(doing),
                        None => self.pass(event, now_ms),
                    }
                }
                InputEvent::Text { .. } if taken => {}
                InputEvent::Text { ch } => {
                    // Typing at the list looks for a name in it. Space is kept
                    // for what it does in other file browsers: a preview.
                    let nodes = self.panes[self.active].nodes;
                    if !self.in_text() && !ch.is_whitespace() && !ch.is_control() {
                        self.ui.focus(Some(nodes.filter));
                    }
                    self.pass(event, now_ms);
                }
                InputEvent::PointerButton {
                    state: ElementState::Up,
                    button,
                    position,
                    ..
                } => {
                    self.pass(event, now_ms);
                    let secondary = button == PointerButton::Right;
                    self.clicked_list(position, secondary);
                    if secondary && self.is_over(self.side, position) {
                        self.open_drive_menu(position);
                    }
                }
                _ => self.pass(event, now_ms),
            }
        }
        self.ui.tick(now_ms);
        self.scroll_drag(now_ms);
        if self.look_again_ms.take_if(|then| now_ms >= *then).is_some() {
            for tab in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
                tab.refresh(Vec::new());
            }
        }
        self.settle();
        self.show_crumbs();

        for index in 0..self.panes.len() {
            let current = self.panes[index].current;
            for at in 0..self.panes[index].tabs.len() {
                if !self.panes[index].tabs[at].poll() {
                    continue;
                }
                self.show(index);
                // What is found keeps its place in the list by itself.
                if at == current && !self.panes[index].tab().deep {
                    self.reveal(index);
                }
                self.show_status();
            }
        }
        for problem in self.unopened.1.try_iter().collect::<Vec<_>>() {
            self.notice = Some((Role::Error, problem));
            self.show_status();
        }
        self.follow(now_ms);
        self.hear_offer();
        self.hear_clipboard();
        self.hear_drives();
        let mut told = false;
        for (dir, free) in self.room.try_iter() {
            for place in self.places.iter_mut().filter(|p| p.dir == dir) {
                place.free = Some(free);
                told = true;
            }
        }
        if told {
            self.show_places();
            self.show_status();
        }
        self.hear(now_ms);
        // A list that was empty may have rows now, and can be typed at.
        if self.ui.focused().is_none() {
            self.focus_table();
        }
    }

    /// Lets the widgets have an event, then does what they say of it at once,
    /// so that the next event finds things as this one left them.
    fn pass(&mut self, event: &InputEvent, now_ms: u64) {
        self.ui.handle(std::slice::from_ref(event));
        // The clock a double-click is timed by.
        self.ui.tick(now_ms);
        self.settle();
    }

    fn settle(&mut self) {
        self.keep_scroll();
        let focused = self.ui.focused();
        if let Some(index) = self
            .panes
            .iter()
            .position(|p| p.nodes.all().iter().any(|&n| Some(n) == focused))
            && index != self.active
        {
            self.active = index;
            self.show_status();
        }
        for message in self.ui.drain_messages().collect::<Vec<_>>() {
            self.on(message);
        }
        self.show_names();
        // A field says nothing as it is typed in, so the filter is looked at.
        let pane = &mut self.panes[self.active];
        let typed = self
            .ui
            .widget::<TextInput<Message>>(pane.nodes.filter)
            .map(|i| i.text().to_owned());
        if let Some(typed) = typed
            && typed != pane.tab().view.filter
        {
            pane.tab().review(|view| view.filter = typed);
            self.changed();
        }
    }

    /// The table scrolls itself; the tab remembers where to.
    fn keep_scroll(&mut self) {
        for pane in self.panes.iter_mut().filter(|p| !p.tabs.is_empty()) {
            if let Some(table) = self.ui.widget::<Table<Message>>(pane.nodes.table) {
                pane.tab().scroll = table.scroll();
            }
        }
    }

    /// The active tab's rows are not what they were.
    fn changed(&mut self) {
        self.notice = None;
        self.show(self.active);
        self.reveal(self.active);
        self.show_status();
    }

    fn in_text(&self) -> bool {
        self.panes.iter().any(|p| {
            [p.nodes.path, p.nodes.filter]
                .iter()
                .any(|&n| self.ui.focused() == Some(n))
        })
    }

    /// The keyboard to the active pane's list. An empty one does not take it,
    /// and then nothing has it, least of all the other pane.
    fn focus_table(&mut self) {
        if self.dialog.is_some() || self.ui.popup_open() {
            return;
        }
        self.ui.focus(None);
        self.ui.focus(Some(self.panes[self.active].nodes.table));
    }

    fn on(&mut self, message: Message) {
        self.notice = None;
        match message {
            Message::Place(at) => {
                let place = self.rows.get(at).copied().flatten();
                if let Some(place) = place {
                    self.go_to_place(place);
                }
            }
            Message::Tab(index, event) => self.on_tab(index, event),
            Message::Select(index, row) => {
                let pane = &mut self.panes[index];
                let table = self.ui.widget::<Table<Message>>(pane.nodes.table);
                let marked = table.map_or(Vec::new(), |t| t.marked().collect());
                let tab = pane.tab();
                tab.selected = Some(row);
                tab.marked = marked;
            }
            Message::Open(index, row) => self.open(index, row),
            Message::Header(index, column) => {
                self.active = index;
                let columns = self.panes[index].made_for.columns();
                if let Some(&(_, Some(key))) = columns.get(column) {
                    self.run(Command::Sort(key));
                }
            }
            Message::Back(index) => self.panes[index].tab().back(),
            Message::Forward(index) => self.panes[index].tab().forward(),
            Message::Up(index) => self.panes[index].tab().up(),
            Message::Step(index, step) => {
                self.active = index;
                let tab = self.panes[index].tab();
                let mut steps = steps(&tab.dir, places::home().as_deref());
                match step {
                    Some(at) if at < steps.len() => {
                        tab.go(steps.swap_remove(at).1);
                        self.focus_table();
                    }
                    _ => self.run(Command::Path),
                }
            }
            Message::Grid(index) => {
                self.active = index;
                self.run(Command::Grid);
            }
            Message::Main(index) => {
                self.active = index;
                self.open_main_menu(index);
            }
            Message::PathEntered(index) => {
                let typed = self
                    .ui
                    .widget::<TextInput<Message>>(self.panes[index].nodes.path);
                let typed = typed.map_or(String::new(), |i| i.text().to_owned());
                let tab = self.panes[index].tab();
                // Shown lossily, a name that is not text must not be gone to
                // by what it was shown as.
                if typed != tab.dir.to_string_lossy() {
                    let dir = entered(&typed, &tab.dir, places::home());
                    tab.go(dir);
                }
                self.focus_table();
            }
            Message::FilterEntered(index) => {
                self.focus_table();
                let tab = self.panes[index].tab();
                if tab.deep {
                    // Pressed to have it searched for, it opens nothing.
                    if tab.selected.is_none() && !tab.shown.is_empty() {
                        (tab.selected, tab.marked) = (Some(0), vec![0]);
                        self.show(index);
                    }
                } else if let Some(row) = tab.selected {
                    self.open(index, row);
                }
            }
            Message::Menu(event) => self.on_menu(event),
            Message::Choice(choice) => self.choose(choice),
            Message::StopJobs => self.jobs.iter().for_each(Job::stop),
            Message::Look => self.run(Command::Look),
        }
        self.show_status();
    }

    /// Goes into the folder or the archive on this row, or opens the file on it
    /// and any other files marked with it.
    fn open(&mut self, index: usize, row: usize) {
        self.close_look();
        let tab = self.panes[index].tab();
        let Some(entry) = tab.entry(row) else {
            return;
        };
        let path = tab.dir.join(&entry.name);
        // An archive in another is a file there.
        let archive = || archive::split(&path).is_some_and(|(at, _)| at == path);
        if entry.folder || archive() {
            tab.go(path);
            return;
        }
        let rows = if tab.marked.contains(&row) {
            &tab.marked[..]
        } else {
            &[row]
        };
        let files = rows.iter().filter_map(|&row| tab.entry(row));
        let files: Vec<PathBuf> = files
            .filter(|e| !e.folder)
            .map(|e| tab.dir.join(&e.name))
            .collect();
        if self.few_enough(&files) {
            if archive::split(&self.panes[index].tab().dir).is_some() {
                self.take_out_to_open(files);
            } else {
                self.open_files(files, None);
            }
        }
    }

    fn on_tab(&mut self, index: usize, event: TabEvent) {
        let pane = &mut self.panes[index];
        match event {
            TabEvent::Selected(at) if at < pane.tabs.len() => pane.current = at,
            TabEvent::Close(at) if at < pane.tabs.len() && pane.tabs.len() > 1 => {
                pane.tabs.remove(at);
                if pane.current > at || pane.current == pane.tabs.len() {
                    pane.current -= 1;
                }
                if pane.tabs.len() == 1 {
                    self.lay_out();
                }
            }
            TabEvent::Moved { from, to } if from.max(to) < pane.tabs.len() => {
                let tab = pane.tabs.remove(from);
                pane.tabs.insert(to, tab);
                // The strip has the one dragged selected.
                pane.current = self
                    .ui
                    .widget::<Tabs<Message>>(pane.nodes.tabs)
                    .map_or(to, Tabs::selected)
                    .min(pane.tabs.len() - 1);
            }
            _ => return,
        }
        self.show(index);
    }

    fn run(&mut self, command: Command) {
        self.notice = None;
        let split = self.is_split();
        let pane = &mut self.panes[self.active];
        let (count, current, nodes) = (pane.tabs.len(), pane.current, pane.nodes);
        match command {
            Command::NewTab => {
                let tab = pane.tab().beside();
                pane.tabs.insert(current + 1, tab);
                pane.current += 1;
                self.lay_out();
                self.changed();
                self.focus_table();
            }
            Command::CloseTab => self.on_tab(self.active, TabEvent::Close(current)),
            Command::NextTab => {
                self.on_tab(self.active, TabEvent::Selected((current + 1) % count));
            }
            Command::PreviousTab => {
                self.on_tab(
                    self.active,
                    TabEvent::Selected((current + count - 1) % count),
                );
            }
            Command::Search(inside) => {
                // Pressed in the field again, it is for the other kind.
                let again = self.ui.focused() == Some(nodes.filter);
                let tab = pane.tab();
                let now = tab.deep && tab.inside;
                tab.search_below(inside.unwrap_or(now != (tab.deep && again)));
                self.show(self.active);
                self.run(Command::Filter);
            }
            Command::InFolder if !trash::is(&pane.tab().dir) => pane.tab().show_in_folder(),
            Command::Path | Command::Filter => {
                let id = if command == Command::Path {
                    nodes.path
                } else {
                    nodes.filter
                };
                if command == Command::Path {
                    self.ui.set_visible(nodes.crumbs, false);
                    self.ui.set_visible(nodes.path, true);
                }
                self.ui.focus(Some(id));
                if let Some(input) = self.ui.widget_mut::<TextInput<Message>>(id) {
                    input.select_all();
                }
            }
            Command::Hidden => {
                pane.tab().review(|view| view.hidden = !view.hidden);
                self.changed();
            }
            Command::Grid => {
                pane.tab().review(|view| view.grid = !view.grid);
                self.changed();
            }
            Command::Sort(key) => {
                pane.tab().review(|view| view.sort_by(key));
                self.changed();
            }
            Command::Panes => {
                if split {
                    // What is kept is the pane being used.
                    if self.active == 1 {
                        let (first, second) = self.panes.split_at_mut(1);
                        std::mem::swap(&mut first[0].tabs, &mut second[0].tabs);
                        first[0].current = second[0].current;
                    }
                    self.panes[1].tabs.clear();
                    self.panes[1].current = 0;
                    self.active = 0;
                } else {
                    let tab = pane.tab().beside();
                    self.panes[1].tabs.push(tab);
                    self.active = 1;
                }
                self.lay_out();
                self.focus_table();
            }
            Command::OtherPane => {
                if split {
                    self.active = 1 - self.active;
                }
                self.focus_table();
            }
            Command::Again => {
                pane.tab().again();
                // A drive may have come or gone as well.
                self.look_for_places();
                self.lay_out();
            }
            Command::Back => pane.tab().back(),
            Command::Forward => pane.tab().forward(),
            Command::Up => pane.tab().up(),
            // Out of the path as it was, out of the search, or out of the filter.
            // Never out of the program: too easily pressed once too often.
            Command::Leave => {
                let tab = pane.tab();
                let typing = self.ui.focused() == Some(nodes.path);
                if tab.deep && !typing {
                    tab.go(tab.dir.clone());
                } else if !typing {
                    tab.review(|view| view.filter.clear());
                }
                self.changed();
                self.focus_table();
            }
            Command::Quit => self.quit = self.may_quit(),
            Command::Open => {
                if let Some(row) = pane.tab().selected {
                    self.open(self.active, row);
                }
            }
            Command::Look => self.look(),
            Command::Eject => self.eject(),
            command => self.run_on_files(command),
        }
        self.show_status();
    }
}

/// Where a path typed in the path field leads: from the home folder for `~`,
/// and from the folder being looked at for one that does not start anywhere.
fn entered(typed: &str, here: &Path, home: Option<PathBuf>) -> PathBuf {
    let typed = typed.trim();
    match (typed.strip_prefix('~'), home) {
        (Some(rest), Some(home))
            if rest.is_empty() || rest.starts_with(std::path::is_separator) =>
        {
            home.join(rest.trim_start_matches(std::path::is_separator))
        }
        _ => here.join(typed),
    }
}

/// The way to `dir`, a step at a time, with what each is called: from the home
/// folder where that is on the way, and otherwise from the top.
fn steps(dir: &Path, home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let from_home = home.filter(|home| dir.starts_with(home));
    let mut steps = Vec::new();
    for at in dir.ancestors() {
        let name = match at.components().next_back() {
            _ if Some(at) == from_home => "Home".into(),
            _ if trash::is(at) => "Trash".into(),
            // `C:\\` has two parts, and is one place.
            Some(Component::Prefix(_)) | None => continue,
            Some(Component::RootDir) => at.to_string_lossy().into_owned(),
            Some(part) => part.as_os_str().to_string_lossy().into_owned(),
        };
        steps.push((folder::printable(&name), at.to_path_buf()));
        if Some(at) == from_home {
            break;
        }
    }
    steps.reverse();
    steps
}

/// What is in each column. A narrow pane has only the first of them.
fn cells(entry: &folder::Entry, listing: Listing) -> Vec<String> {
    let mut cells = vec![entry.label.clone()];
    if listing == Listing::Inside {
        cells.push(entry.line.clone().unwrap_or_default());
    }
    if listing != Listing::Folder {
        let way = match listing {
            Listing::Trash => entry.was.as_deref(),
            _ => Some(Path::new(&entry.name)),
        };
        let way = way.and_then(Path::parent).unwrap_or(Path::new(""));
        cells.push(folder::printable(&way.to_string_lossy()));
    }
    cells.push(entry.size.map(folder::size).unwrap_or_default());
    cells.push(entry.modified.map(folder::when).unwrap_or_default());
    cells
}

/// The field for a name, or for what to search for.
fn filter_of(pane: usize, listing: Listing) -> TextInput<Message> {
    let what = match listing {
        Listing::Inside => "Search in files",
        Listing::Below => "Search below",
        Listing::Folder | Listing::Trash => "Filter",
    };
    TextInput::new()
        .with_placeholder(what)
        .with_submit(Message::FilterEntered(pane))
}

/// Any widget the tree is built of, so that one closure can add them all.
enum Added {
    Crumbs(Crumbs<Message>),
    Tabs(Tabs<Message>),
    Button(Button<Message>),
    Input(TextInput<Message>),
    Table(Table<Message>),
    Label(Label),
    Progress(Progress),
}

/// One pane's widgets, saying which pane they are.
fn pane<const P: usize>(add: &mut impl FnMut(Added) -> NodeId) -> Nodes {
    let button = |icon: &'static Icon, message| {
        Added::Button(
            Button::new("", message)
                .with_icon(icon)
                .with_role(Role::Base200)
                .no_focus(),
        )
    };
    Nodes {
        tabs: add(Added::Tabs(Tabs::with_events([""], |e| Message::Tab(P, e)))),
        back: add(button(&icons::BACK, Message::Back(P))),
        forward: add(button(&icons::FORWARD, Message::Forward(P))),
        up: add(button(&icons::UP, Message::Up(P))),
        crumbs: add(Added::Crumbs(Crumbs::new(|step| Message::Step(P, step)))),
        path: add(Added::Input(
            TextInput::new().with_submit(Message::PathEntered(P)),
        )),
        filter: add(Added::Input(filter_of(P, Listing::Folder))),
        grid: add(button(&icons::GRID, Message::Grid(P))),
        menu: add(button(&icons::MENU, Message::Main(P))),
        table: add(Added::Table(table_of(P, Vec::new()))),
        empty: add(Added::Label(
            Label::new("").with_align(Align::Center, Align::Center),
        )),
    }
}

fn table_of(pane: usize, columns: Vec<Column>) -> Table<Message> {
    // A message is made by a plain function, which cannot carry the pane.
    let table = if pane == 0 {
        Table::new(columns, |r| Message::Select(0, r))
            .on_activate(|r| Message::Open(0, r))
            .on_header(|c| Message::Header(0, c))
    } else {
        Table::new(columns, |r| Message::Select(1, r))
            .on_activate(|r| Message::Open(1, r))
            .on_header(|c| Message::Header(1, c))
    };
    table.multi_select().soft(Role::Base100)
}

#[cfg(test)]
mod tests;
