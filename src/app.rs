//! The browser itself: what is on screen, and what a hand does to it.
//!
//! It never learns whether it is in a window or on a bare screen; `main.rs`
//! has the two ways of showing it.

use std::path::{Path, PathBuf};

use denise::icon::{Icon, Shape};
use denise::{ElementState, InputEvent, KeyCode, Modifiers, Rect, Role, Size, Theme};
use denise_text::{GlyphSource, TextStyle};
use denise_ui::widgets::{Align, Button, Column, Label, List, SortOrder, Table, TextInput};
use denise_ui::{NodeId, TabEvent, Tabs, Ui};

use crate::folder::{self, Key};
use crate::places::{self, Place};
use crate::tab::Tab;

static BACK: Icon = Icon::new(&[Shape::fore(&[(70, 15), (70, 85), (25, 50)])]);
static FORWARD: Icon = Icon::new(&[Shape::fore(&[(30, 15), (75, 50), (30, 85)])]);
static UP: Icon = Icon::new(&[Shape::fore(&[(15, 70), (50, 25), (85, 70)])]);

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
    PathEntered(usize),
    FilterEntered(usize),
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
    Hidden,
    Panes,
    OtherPane,
    Again,
    Back,
    Forward,
    Up,
    Sort(Key),
    Leave,
    Quit,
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
        KeyCode::F if primary => Command::Filter,
        KeyCode::H if ctrl => Command::Hidden,
        KeyCode::R if primary => Command::Again,
        KeyCode::Q if primary => Command::Quit,
        KeyCode::Digit1 if primary => Command::Sort(Key::Name),
        KeyCode::Digit2 if primary => Command::Sort(Key::Size),
        KeyCode::Digit3 if primary => Command::Sort(Key::Modified),
        KeyCode::F3 => Command::Panes,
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

/// One pane's widgets.
#[derive(Clone, Copy)]
struct Nodes {
    tabs: NodeId,
    back: NodeId,
    forward: NodeId,
    up: NodeId,
    path: NodeId,
    filter: NodeId,
    table: NodeId,
}

impl Nodes {
    const fn all(&self) -> [NodeId; 7] {
        [
            self.tabs,
            self.back,
            self.forward,
            self.up,
            self.path,
            self.filter,
            self.table,
        ]
    }
}

struct Pane {
    tabs: Vec<Tab>,
    current: usize,
    nodes: Nodes,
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
    sidebar: NodeId,
    status: NodeId,
    /// Said in the status bar until the next thing is done.
    notice: Option<String>,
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
        let places = places::all();
        let sidebar = List::inert(places.iter().map(|p| p.label.clone()))
            .on_activate(Message::Place)
            .activate_on_click();
        let mut add = |widget: Added| {
            let id = match widget {
                Added::List(w) => ui.add(root, w, nowhere),
                Added::Tabs(w) => ui.add(root, w, nowhere),
                Added::Button(w) => ui.add(root, w, nowhere),
                Added::Input(w) => ui.add(root, w, nowhere),
                Added::Table(w) => ui.add(root, w, nowhere),
                Added::Label(w) => ui.add(root, w, nowhere),
            };
            // `add` refuses only a parent that is gone, and the root never is.
            id.expect("the root takes children")
        };
        let sidebar = add(Added::List(sidebar));
        let panes = vec![
            Pane {
                tabs: vec![Tab::new(start.to_path_buf())],
                current: 0,
                nodes: pane::<0>(&mut add),
            },
            Pane {
                tabs: Vec::new(),
                current: 0,
                nodes: pane::<1>(&mut add),
            },
        ];
        let status = add(Added::Label(
            Label::new("").with_align(Align::Start, Align::Center),
        ));
        for pane in &panes {
            for (id, tip) in [
                (pane.nodes.back, "Back (Alt+Left)"),
                (pane.nodes.forward, "Forward (Alt+Right)"),
                (pane.nodes.up, "Up (Backspace)"),
            ] {
                ui.set_tooltip(id, tip);
            }
        }
        let mut app = Self {
            ui,
            panes,
            active: 0,
            places,
            sidebar,
            status,
            notice: None,
            size,
            scale,
            font_size,
            theme,
            title: String::new(),
            quit: false,
        };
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

    /// Whether a folder is still being read.
    pub fn is_loading(&self) -> bool {
        self.panes.iter().flat_map(|p| &p.tabs).any(Tab::is_loading)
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
        let side = if width >= em * 45 { em * 11 } else { 0 };
        let floor = (height - row).max(0);
        self.ui.set_visible(self.sidebar, side > 0);
        self.ui.set_layout(
            self.sidebar,
            Rect::new(gap, gap, (side - gap).max(0), (floor - gap).max(0)),
        );
        if let Some(list) = self.ui.widget_mut::<List<Message>>(self.sidebar) {
            list.set_style(style);
        }
        self.ui.set_layout(
            self.status,
            Rect::new(gap, floor, (width - 2 * gap).max(0), row),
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
            let filter = (pane_width / 4).min(em * 12);
            let bar = gap + row + gap;
            let list = bar + row + gap;
            let button = |n: i32| x + (row + gap / 2) * n;
            for (id, x, y, width, height) in [
                (nodes.tabs, x, gap, pane_width, row),
                (nodes.back, button(0), bar, row, row),
                (nodes.forward, button(1), bar, row, row),
                (nodes.up, button(2), bar, row, row),
                (
                    nodes.path,
                    button(3),
                    bar,
                    right - filter - gap - button(3),
                    row,
                ),
                (nodes.filter, right - filter, bar, filter, row),
                (nodes.table, x, list, pane_width, floor - list),
            ] {
                self.ui
                    .set_layout(id, Rect::new(x, y, width.max(0), height.max(0)));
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
            let mut columns = vec![Column::flex("Name")];
            if pane_width >= em * 22 {
                columns.push(Column::new("Size", em * 5).align_end());
            }
            if pane_width >= em * 34 {
                columns.push(Column::new("Modified", em * 10));
            }
            if let Some(table) = self.ui.widget_mut::<Table<Message>>(nodes.table) {
                *table = table_of(index, columns)
                    .with_style(style)
                    .with_row_height(em * 7 / 4);
            }
            if index == 0 || split {
                self.show(index);
            }
        }
        self.show_status();
    }

    /// Shows a pane's tab as it stands.
    fn show(&mut self, index: usize) {
        let pane = &self.panes[index];
        let nodes = pane.nodes;
        let labels: Vec<String> = pane.tabs.iter().map(Tab::title).collect();
        let current = pane.current;
        let tab = &pane.tabs[current];
        if let Some(tabs) = self.ui.widget_mut::<Tabs<Message>>(nodes.tabs) {
            tabs.set_close_buttons(labels.len() > 1);
            tabs.set_labels(labels);
            tabs.set_selected(current);
        }
        self.ui.set_enabled(nodes.back, tab.can_go_back());
        self.ui.set_enabled(nodes.forward, tab.can_go_forward());
        self.ui.set_enabled(nodes.up, tab.dir.parent().is_some());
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
            table.set_rows(tab.shown.iter().map(|&i| cells(&tab.entries[i])));
            let column = Key::ALL.iter().position(|&k| k == tab.view.key);
            let order = if tab.view.descending {
                SortOrder::Descending
            } else {
                SortOrder::Ascending
            };
            table.set_sorted(column.map(|c| (c, order)));
            table.set_selected(tab.selected);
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
        let height = self.ui.layout(id).map_or(0, |r| r.height);
        let theme = *self.ui.theme();
        if let Some(table) = self.ui.widget_mut::<Table<Message>>(id) {
            let fits = table.visible_rows(&theme, height).max(1);
            let first = table.scroll().clamp((row + 1).saturating_sub(fits), row);
            table.set_scroll(first);
            pane.tab().scroll = first;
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
        let hidden = tab.entries.iter().filter(|e| e.hidden).count();
        if hidden > 0 && !tab.view.hidden {
            said += &format!(", {hidden} hidden");
        }
        if let Some(entry) = tab.selected_entry() {
            said += &format!("  ·  {}", entry.label);
            if let Some(size) = entry.size {
                said += &format!("  ·  {}", folder::size(size));
            }
        }
        if tab.is_loading() {
            said = "Reading…".into();
        }
        let wrong = tab.error.is_some();
        let said = tab.error.clone().or(notice).unwrap_or(said);
        self.title = format!("{} — Skuff", tab.title());
        let here = self.places.iter().position(|p| p.dir == tab.dir);
        if let Some(list) = self.ui.widget_mut::<List<Message>>(self.sidebar) {
            list.set_selected(here);
        }
        if let Some(label) = self.ui.widget_mut::<Label>(self.status) {
            label.set_role(if wrong {
                Role::Error
            } else {
                Role::BaseContent
            });
            label.set_text(said);
        }
    }

    // -------------------------------------------------------------- the hands

    /// Takes a batch of input, and whatever folders have been read since.
    pub fn update(&mut self, events: &[InputEvent], now_ms: u64) {
        // What a command's own key types is not typed as well.
        let mut taken = false;
        for event in events {
            match *event {
                InputEvent::SurfaceResized { size, scale_factor } => {
                    self.ui.handle(std::slice::from_ref(event));
                    self.size = size;
                    if scale_factor != self.scale {
                        self.scale = scale_factor;
                        self.ui.set_theme(self.theme.scaled(scale_factor));
                    }
                    self.keep_scroll();
                    self.lay_out();
                }
                InputEvent::Key {
                    code,
                    state: ElementState::Down,
                    modifiers,
                    ..
                } => {
                    let doing = command(code, modifiers, self.in_text());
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
                _ => self.pass(event, now_ms),
            }
        }
        self.ui.tick(now_ms);
        self.settle();

        for index in 0..self.panes.len() {
            let current = self.panes[index].current;
            for at in 0..self.panes[index].tabs.len() {
                if !self.panes[index].tabs[at].poll() {
                    continue;
                }
                self.show(index);
                if at == current {
                    self.reveal(index);
                }
                self.show_status();
            }
        }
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
        self.ui.focus(None);
        self.ui.focus(Some(self.panes[self.active].nodes.table));
    }

    fn on(&mut self, message: Message) {
        self.notice = None;
        match message {
            Message::Place(at) => {
                if let Some(place) = self.places.get(at) {
                    let dir = place.dir.clone();
                    self.panes[self.active].tab().go(dir);
                    self.focus_table();
                }
            }
            Message::Tab(index, event) => self.on_tab(index, event),
            Message::Select(index, row) => self.panes[index].tab().selected = Some(row),
            Message::Open(index, row) => self.open(index, row),
            Message::Header(index, column) => {
                self.active = index;
                if let Some(&key) = Key::ALL.get(column) {
                    self.run(Command::Sort(key));
                }
            }
            Message::Back(index) => self.panes[index].tab().back(),
            Message::Forward(index) => self.panes[index].tab().forward(),
            Message::Up(index) => self.panes[index].tab().up(),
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
                if let Some(row) = self.panes[index].tab().selected {
                    self.open(index, row);
                }
            }
        }
        self.show_status();
    }

    fn open(&mut self, index: usize, row: usize) {
        let tab = self.panes[index].tab();
        let Some(entry) = tab.entry(row) else {
            return;
        };
        if entry.folder {
            let dir = tab.dir.join(&entry.name);
            tab.go(dir);
        } else {
            self.notice = Some("Skuff only looks for now: it does not open files yet".into());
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
                let tab = Tab::new(pane.tab().dir.clone());
                pane.tabs.insert(current + 1, tab);
                pane.current += 1;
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
            Command::Path | Command::Filter => {
                let id = if command == Command::Path {
                    nodes.path
                } else {
                    nodes.filter
                };
                self.ui.focus(Some(id));
                if let Some(input) = self.ui.widget_mut::<TextInput<Message>>(id) {
                    input.select_all();
                }
            }
            Command::Hidden => {
                pane.tab().review(|view| view.hidden = !view.hidden);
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
                    let dir = pane.tab().dir.clone();
                    self.panes[1].tabs.push(Tab::new(dir));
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
                self.places = places::all();
                let labels: Vec<String> = self.places.iter().map(|p| p.label.clone()).collect();
                if let Some(list) = self.ui.widget_mut::<List<Message>>(self.sidebar) {
                    list.set_items(labels);
                }
            }
            Command::Back => pane.tab().back(),
            Command::Forward => pane.tab().forward(),
            Command::Up => pane.tab().up(),
            // Out of the path as it was, or out of the filter. Never out of the
            // program: too easily pressed once too often.
            Command::Leave => {
                if self.ui.focused() != Some(nodes.path) {
                    pane.tab().review(|view| view.filter.clear());
                }
                self.changed();
                self.focus_table();
            }
            Command::Quit => self.quit = true,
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

fn cells(entry: &folder::Entry) -> [String; 3] {
    let name = if entry.folder {
        format!("{}/", entry.label)
    } else {
        entry.label.clone()
    };
    [
        name,
        entry.size.map(folder::size).unwrap_or_default(),
        entry.modified.map(folder::when).unwrap_or_default(),
    ]
}

/// Any widget the tree is built of, so that one closure can add them all.
enum Added {
    List(List<Message>),
    Tabs(Tabs<Message>),
    Button(Button<Message>),
    Input(TextInput<Message>),
    Table(Table<Message>),
    Label(Label),
}

/// One pane's widgets, saying which pane they are.
fn pane<const P: usize>(add: &mut impl FnMut(Added) -> NodeId) -> Nodes {
    let button = |icon, message| {
        Added::Button(
            Button::new("", message)
                .with_icon(icon)
                .with_role(Role::Base200)
                .no_focus(),
        )
    };
    Nodes {
        tabs: add(Added::Tabs(Tabs::with_events([""], |e| Message::Tab(P, e)))),
        back: add(button(&BACK, Message::Back(P))),
        forward: add(button(&FORWARD, Message::Forward(P))),
        up: add(button(&UP, Message::Up(P))),
        path: add(Added::Input(
            TextInput::new().with_submit(Message::PathEntered(P)),
        )),
        filter: add(Added::Input(
            TextInput::new()
                .with_placeholder("Filter")
                .with_submit(Message::FilterEntered(P)),
        )),
        table: add(Added::Table(table_of(P, Vec::new()))),
    }
}

fn table_of(pane: usize, columns: Vec<Column>) -> Table<Message> {
    // A message is made by a plain function, which cannot carry the pane.
    if pane == 0 {
        Table::new(columns, |r| Message::Select(0, r))
            .on_activate(|r| Message::Open(0, r))
            .on_header(|c| Message::Header(0, c))
    } else {
        Table::new(columns, |r| Message::Select(1, r))
            .on_activate(|r| Message::Open(1, r))
            .on_header(|c| Message::Header(1, c))
    }
}

#[cfg(test)]
mod tests;
