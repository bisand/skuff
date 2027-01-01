//! Taking hold of files with the pointer, and letting go of them where they are
//! to be.

use std::path::{Path, PathBuf};

use denise::{ElementState, InputEvent, KeyCode, Modifiers, Point, PointerButton, Rect};
use denise_ui::widgets::{Label, List, Panel, Table};
use denise_ui::{NodeId, Offer};

use super::files::{short, these};
use super::{App, Message, steps};
use crate::crumbs::Crumbs;
use crate::folder::name_of;
use crate::ops::Work;
use crate::places;

pub enum Hold {
    /// A row is pressed, which is a click until it has moved.
    Pressed {
        pane: usize,
        row: usize,
        at: Point,
        held: Modifiers,
    },
    Dragging(Drag),
}

pub struct Drag {
    /// The folder they are in, which moving them to would do nothing.
    from: PathBuf,
    paths: Vec<PathBuf>,
    at: Point,
    held: Modifiers,
}

/// What is held down to have a copy, and to have none left behind: what other
/// file browsers have for it.
const COPY: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::ALT
} else {
    Modifiers::CTRL
};
const MOVE: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::SUPER
} else {
    Modifiers::SHIFT
};

impl App {
    pub(super) fn is_dragging(&self) -> bool {
        matches!(self.hold, Some(Hold::Dragging(_)))
    }

    /// Whether a drag had the event.
    pub(super) fn drag_takes(&mut self, event: &InputEvent, now_ms: u64) -> bool {
        match *event {
            InputEvent::PointerButton {
                button: PointerButton::Left,
                state: ElementState::Down,
                position,
                modifiers,
            } => {
                // Another press means that the end of the last was never heard.
                self.let_go();
                self.hold = self.row_at(position).map(|(pane, row)| Hold::Pressed {
                    pane,
                    row,
                    at: position,
                    held: modifiers,
                });
                return false;
            }
            InputEvent::PointerMoved { position } => {
                if let Some(Hold::Pressed {
                    pane,
                    row,
                    at,
                    held,
                }) = self.hold
                {
                    // A hand that clicks is not quite still.
                    let still = i32::from(self.style().size_px) / 2;
                    if (position.x - at.x).abs().max((position.y - at.y).abs()) <= still {
                        return false;
                    }
                    self.take_hold(pane, row, held);
                }
            }
            InputEvent::PointerButton {
                button: PointerButton::Left,
                state: ElementState::Up,
                ..
            } if !self.is_dragging() => self.hold = None,
            _ => {}
        }
        let Some(Hold::Dragging(drag)) = &mut self.hold else {
            return false;
        };
        match *event {
            InputEvent::PointerMoved { position } => {
                drag.at = position;
                self.pass(event, now_ms);
            }
            // So that what is further down can be got to.
            InputEvent::PointerScroll { .. } => self.pass(event, now_ms),
            InputEvent::PointerButton {
                button: PointerButton::Left,
                state: ElementState::Up,
                position,
                modifiers,
            } => {
                (drag.at, drag.held) = (position, modifiers);
                let to = self.where_to();
                if let Some(Hold::Dragging(Drag { paths: from, .. })) = self.let_go()
                    && let Some((copy, to)) = to
                {
                    self.notice = None;
                    self.start(if copy {
                        Work::Copy { from, to }
                    } else {
                        Work::Move { from, to }
                    });
                }
                return true;
            }
            InputEvent::Key {
                code: KeyCode::Escape,
                state: ElementState::Down,
                ..
            } => {
                self.let_go();
                return true;
            }
            InputEvent::Key { code, state, .. } => {
                let key = match code {
                    KeyCode::ControlLeft | KeyCode::ControlRight => Modifiers::CTRL,
                    KeyCode::ShiftLeft | KeyCode::ShiftRight => Modifiers::SHIFT,
                    KeyCode::AltLeft | KeyCode::AltRight => Modifiers::ALT,
                    KeyCode::SuperLeft | KeyCode::SuperRight => Modifiers::SUPER,
                    _ => return true,
                };
                drag.held = drag.held.set(key, state == ElementState::Down);
            }
            // Nothing else until they are let go of.
            _ => return true,
        }
        self.show_drag();
        true
    }

    /// The row that is under `at`, and its pane.
    fn row_at(&self, at: Point) -> Option<(usize, usize)> {
        let pane = (0..self.panes.len()).find(|&pane| self.is_over(self.list(pane), at))?;
        let table = self.ui.widget::<Table<Message>>(self.list(pane))?;
        let bounds = self.ui.bounds(self.list(pane))?;
        Some((pane, table.row_at(self.ui.theme(), bounds, at)?))
    }

    fn list(&self, pane: usize) -> NodeId {
        self.panes[pane].nodes.table
    }

    fn is_over(&self, id: NodeId, at: Point) -> bool {
        self.ui.visible(id) && self.ui.bounds(id).is_some_and(|b| b.contains(at))
    }

    /// What is marked comes along if this row is, and only this one if not.
    fn take_hold(&mut self, pane: usize, row: usize, held: Modifiers) {
        self.hold = None;
        // The list is told that the button was let go of elsewhere, which is
        // no click: it has nothing to do with the rest.
        self.ui.handle(&[InputEvent::PointerButton {
            button: PointerButton::Left,
            state: ElementState::Up,
            position: Point::new(-1, -1),
            modifiers: Modifiers::NONE,
        }]);
        let tab = self.panes[pane].tab();
        if !tab.marked.contains(&row) {
            (tab.selected, tab.marked) = (Some(row), vec![row]);
            self.show(pane);
        }
        let tab = self.panes[pane].tab();
        let (from, paths) = (tab.dir.clone(), tab.chosen());
        if !paths.is_empty() {
            self.hold = Some(Hold::Dragging(Drag {
                from,
                paths,
                at: Point::new(-1, -1),
                held,
            }));
        }
        self.show_status();
    }

    /// Ends it, with nothing done.
    pub(super) fn let_go(&mut self) -> Option<Hold> {
        self.ui.set_visible(self.held.0, false);
        self.hold.take()
    }

    /// Whether letting go now copies, and the folder it is to. `None` where
    /// nothing would come of it.
    fn where_to(&self) -> Option<(bool, PathBuf)> {
        let Some(Hold::Dragging(drag)) = &self.hold else {
            return None;
        };
        let to = self.folder_at(drag.at, &drag.paths)?;
        let copy = drag.held.contains(COPY)
            || !drag.held.contains(MOVE) && self.drive_of(&drag.from) != self.drive_of(&to);
        let inside_itself = drag.paths.iter().any(|path| to.starts_with(path));
        (!inside_itself && (copy || to != drag.from)).then_some((copy, to))
    }

    /// The folder that is under `at`: one in a list, or else the one the list is
    /// of; a step of the way to it; or a place at the side.
    fn folder_at(&self, at: Point, held: &[PathBuf]) -> Option<PathBuf> {
        if self.is_over(self.side, at) {
            let list = self.ui.widget::<List<Message>>(self.sidebar)?;
            let down = at.y - self.ui.bounds(self.sidebar)?.y;
            let row = usize::try_from(down / list.row_height(self.ui.theme())).ok()?;
            let place = self.rows.get(row).copied().flatten()?;
            return Some(self.places.get(place)?.dir.clone());
        }
        let pane = (0..self.panes.len()).find(|&pane| {
            let nodes = self.panes[pane].nodes;
            self.is_over(nodes.table, at) || self.is_over(nodes.crumbs, at)
        })?;
        let tab = self.panes[pane].tabs.get(self.panes[pane].current)?;
        if self.is_over(self.panes[pane].nodes.crumbs, at) {
            let crumbs = self.panes[pane].nodes.crumbs;
            let step = self.ui.widget::<Crumbs<Message>>(crumbs)?.hovered()?;
            let mut steps = steps(&tab.dir, places::home().as_deref());
            return (step < steps.len()).then(|| steps.swap_remove(step).1);
        }
        let row = self.row_at(at).and_then(|(_, row)| tab.entry(row));
        let folder = row.filter(|entry| entry.folder);
        let folder = folder.map(|entry| tab.dir.join(&entry.name));
        // On one of those held it is in the folder they are in.
        let folder = folder.filter(|dir| !held.contains(dir));
        Some(folder.unwrap_or_else(|| tab.dir.clone()))
    }

    /// The drive at the side that `path` is on, so that nothing that may not
    /// answer has to be asked. One that is not there is taken for the system's:
    /// then it is moved, which works as well and only takes longer.
    fn drive_of(&self, path: &Path) -> Option<&Path> {
        let drives = self.places.iter().filter(|place| place.drive);
        let on = drives.filter(|place| path.starts_with(&place.dir));
        on.map(|place| &*place.dir)
            .max_by_key(|dir| dir.components().count())
    }

    /// Says beside the pointer what is held, and what letting go would do.
    fn show_drag(&mut self) {
        let to = self.where_to();
        let Some(Hold::Dragging(drag)) = &self.hold else {
            return;
        };
        let (at, what) = (drag.at, these(&drag.paths));
        let said = match to {
            Some((copy, to)) => {
                let doing = if copy { "Copy" } else { "Move" };
                format!("{doing} {what} to {}", short(&name_of(&to)))
            }
            None => what,
        };
        let (style, (card, label)) = (self.style(), self.held);
        let em = i32::from(style.size_px);
        if let Some(label) = self.ui.widget_mut::<Label>(label) {
            label.set_style(style);
            label.set_text(said);
        }
        let wide = self.ui.measure(label, Offer::NOTHING).width.unwrap_or(0);
        let (width, height) = (wide + em, em * 2);
        // Never under the pointer, where it would hide what is pointed at.
        let beside = |at: i32, size: i32, room: u32| {
            let after = at + em;
            if after + size <= room as i32 {
                after
            } else {
                at - em / 2 - size
            }
        };
        let x = beside(at.x, width, self.size.width).max(0);
        let y = beside(at.y, height, self.size.height);
        self.ui.set_layout(card, Rect::new(x, y, width, height));
        self.ui
            .set_layout(label, Rect::new(em / 2, 0, wide, height));
        self.ui.set_visible(card, true);
    }
}

/// What is shown beside the pointer, with nothing in it yet.
pub fn card(ui: &mut denise_ui::Ui<Message>) -> (NodeId, NodeId) {
    use denise_ui::widgets::Align;
    let nowhere = Rect::new(0, 0, 0, 0);
    let card = ui.add(ui.root(), Panel::default(), nowhere);
    let card = card.expect("the root takes children");
    let label = Label::new("").with_align(Align::Start, Align::Center);
    let label = ui.add(card, label, nowhere);
    ui.set_visible(card, false);
    (card, label.expect("a card that was just made takes one"))
}
