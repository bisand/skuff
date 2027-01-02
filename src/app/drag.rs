//! Taking hold of files with the pointer, and letting go of them where they are
//! to be.

use std::path::{Path, PathBuf};

#[cfg(feature = "window")]
use denise::{BufferAge, Frame, PixelFormat};
use denise::{ElementState, InputEvent, KeyCode, Modifiers, Point, PointerButton, Rect, Size};
use denise_ui::widgets::{Label, Panel, Table};
use denise_ui::{NodeId, Offer};

use super::files::{short, these};
use super::{App, Message, steps};
use crate::crumbs::Crumbs;
use crate::folder::{self, name_of};
use crate::ops::Work;
use crate::places;
use crate::trash;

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
    /// Whether the desktop says that they are copied, if it has a say.
    settled: Option<bool>,
    whose: Whose,
    /// When to scroll the list they are held at the edge of.
    scroll_ms: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "window"), expect(dead_code))]
enum Whose {
    Ours,
    /// And the desktop has been told, so that they can go to other programs.
    Known,
    /// They are from another program.
    Theirs,
}

/// Where nothing is.
const AWAY: Point = Point::new(-1, -1);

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
                self.drop_here();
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

    pub(super) fn is_over(&self, id: NodeId, at: Point) -> bool {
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
            position: AWAY,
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
                at: AWAY,
                held,
                settled: None,
                whose: Whose::Ours,
                scroll_ms: None,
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
        let Some(Hold::Dragging(Drag { settled, .. })) = self.hold else {
            return None;
        };
        let (copy, to) = self.wish()?;
        Some((settled.unwrap_or(copy), to))
    }

    /// The same, if it is for Skuff alone to say.
    fn wish(&self) -> Option<(bool, PathBuf)> {
        let Some(Hold::Dragging(drag)) = &self.hold else {
            return None;
        };
        let to = self.folder_at(drag.at, &drag.paths)?;
        // Nor in a folder that was thrown away, to go when the trash is emptied.
        if folder::is_fixed(&to) || to.ancestors().any(trash::is_files) {
            return None;
        }
        let copy = drag.held.contains(COPY)
            || folder::is_fixed(&drag.from)
            || !drag.held.contains(MOVE) && self.drive_of(&drag.from) != self.drive_of(&to);
        let inside_itself = drag.paths.iter().any(|path| to.starts_with(path));
        (!inside_itself && (copy || to != drag.from)).then_some((copy, to))
    }

    /// Does what is said beside the pointer.
    fn drop_here(&mut self) {
        let to = self.where_to();
        let Some(Hold::Dragging(drag)) = self.let_go() else {
            return;
        };
        if let Some((copy, to)) = to
            && (copy || to != drag.from)
        {
            self.notice = None;
            let from = drag.paths;
            self.start(if copy {
                Work::Copy { from, to }
            } else {
                Work::Move { from, to }
            });
        }
    }

    /// Scrolls the list at whose edge they are held: while they are, a desktop
    /// does not let the wheel be heard.
    pub(super) fn scroll_drag(&mut self, now_ms: u64) {
        let Some(Hold::Dragging(Drag { at, scroll_ms, .. })) = self.hold else {
            return;
        };
        let row = i32::from(self.style().size_px) * 2;
        let edge = (0..self.panes.len()).find_map(|pane| {
            let list = self.list(pane);
            let bounds = self.ui.bounds(list).filter(|_| self.is_over(list, at))?;
            // Above the first row are the headings.
            let up = at.y < bounds.y + row * 2;
            (up || at.y >= bounds.bottom() - row).then_some(if up { -1.0 } else { 1.0 })
        });
        let next_ms = match (edge, scroll_ms) {
            (None, _) => None,
            // Not at once, or nothing could be let go of there.
            (Some(_), None) => Some(now_ms + 500),
            (Some(_), Some(then)) if now_ms < then => Some(then),
            (Some(delta_y), Some(_)) => {
                self.ui.handle(&[InputEvent::PointerScroll {
                    delta_x: 0.0,
                    delta_y,
                    position: at,
                }]);
                self.keep_scroll();
                self.show_drag();
                Some(now_ms + 150)
            }
        };
        if let Some(Hold::Dragging(drag)) = &mut self.hold {
            drag.scroll_ms = next_ms;
        }
    }

    pub(super) fn drag_wake_ms(&self) -> Option<u64> {
        match &self.hold {
            Some(Hold::Dragging(drag)) => drag.scroll_ms,
            _ => None,
        }
    }

    /// The folder that is under `at`: one in a list, or else the one the list is
    /// of; a step of the way to it; or a place at the side.
    fn folder_at(&self, at: Point, held: &[PathBuf]) -> Option<PathBuf> {
        if self.is_over(self.side, at) {
            let dir = &self.places.get(self.place_at(at)?)?.dir;
            // Nothing can be put on a drive before it is open.
            return (!dir.as_os_str().is_empty()).then(|| dir.clone());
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
    pub(super) fn drive_of(&self, path: &Path) -> Option<&Path> {
        let drives = self.places.iter().filter(|place| place.drive);
        let open = drives.filter(|place| !place.dir.as_os_str().is_empty());
        let on = open.filter(|place| path.starts_with(&place.dir));
        on.map(|place| &*place.dir)
            .max_by_key(|dir| dir.components().count())
    }

    /// Says beside the pointer what is held, and what letting go would do.
    fn show_drag(&mut self) {
        let to = self.where_to();
        let Some(Hold::Dragging(drag)) = &self.hold else {
            return;
        };
        if drag.at == AWAY {
            return;
        }
        let (at, what) = (drag.at, these(&drag.paths));
        let theirs = drag.whose == Whose::Theirs;
        let said = match to {
            Some((copy, to)) if copy || to != drag.from => {
                let doing = if copy { "Copy" } else { "Move" };
                format!("{doing} {what} to {}", short(&name_of(&to)))
            }
            _ => what,
        };
        let Size { width, height } = self.write_card(said);
        let (em, width, height) = (height as i32 / 2, width as i32, height as i32);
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
        // Another program has a picture of its own, which hangs from the pointer.
        let above = at.y - em / 2 - height;
        let y = if theirs && above >= 0 {
            above
        } else {
            beside(at.y, height, self.size.height)
        };
        let card = self.held.0;
        self.ui.set_layout(card, Rect::new(x, y, width, height));
        self.ui.set_visible(card, true);
    }

    /// Writes on the card, and says how large it has to be.
    fn write_card(&mut self, said: String) -> Size {
        let (style, label) = (self.style(), self.held.1);
        let em = i32::from(style.size_px);
        if let Some(label) = self.ui.widget_mut::<Label>(label) {
            label.set_style(style);
            label.set_text(said);
        }
        let wide = self.ui.measure(label, Offer::NOTHING).width.unwrap_or(0);
        self.ui
            .set_layout(label, Rect::new(em / 2, 0, wide, em * 2));
        Size::new((wide + em) as u32, em as u32 * 2)
    }
}

/// Dragging that the desktop sees to, to and from other programs. It says the
/// same things that the pointer does when it is Skuff's own.
#[cfg(feature = "window")]
impl App {
    /// What the desktop is to drag, and a picture of it: once for each drag.
    pub fn hand_over(&mut self) -> Option<(Vec<PathBuf>, Vec<u32>, Size)> {
        let Some(Hold::Dragging(drag)) = &mut self.hold else {
            return None;
        };
        // Other programs know nothing of what is in an archive, nor of what the
        // trash says of what they would take out of it.
        if drag.whose != Whose::Ours || folder::is_fixed(&drag.from) {
            return None;
        }
        drag.whose = Whose::Known;
        let paths = drag.paths.clone();
        let (pixels, size) = self.picture(these(&paths));
        self.show_drag();
        Some((paths, pixels, size))
    }

    /// Whether what was handed over is still held.
    pub fn is_handed_over(&self) -> bool {
        matches!(&self.hold, Some(Hold::Dragging(drag)) if drag.whose == Whose::Known)
    }

    /// The card with this on it, beside where the pointer is.
    fn picture(&mut self, said: String) -> (Vec<u32>, Size) {
        let card = self.write_card(said);
        let (wide, tall) = (card.width as usize, card.height as usize);
        let at = Rect::new(0, 0, card.width as i32, card.height as i32);
        self.ui.set_layout(self.held.0, at);
        self.ui.set_visible(self.held.0, true);
        let mut drawn = vec![0; wide * tall];
        let (format, age) = (PixelFormat::Xrgb8888, BufferAge::Undefined);
        if let Ok(mut frame) = Frame::new(&mut drawn, card, card.width, format, age) {
            self.ui.paint(&mut frame);
        }
        let beside = tall / 2;
        let size = Size::new((wide + beside) as u32, (tall + beside) as u32);
        let mut pixels = vec![0; (wide + beside) * beside];
        for row in drawn.chunks_exact(wide) {
            pixels.resize(pixels.len() + beside, 0);
            pixels.extend(row.iter().map(|pixel| pixel | 0xff00_0000));
        }
        (pixels, size)
    }

    /// Files are held at `at`, and the desktop has settled on whether they are
    /// copied, or not yet. Whether they would be if it were not asked; `None`
    /// where nothing would come of it.
    pub fn held_over(
        &mut self,
        paths: &[PathBuf],
        at: Point,
        settled: Option<bool>,
        now_ms: u64,
    ) -> Option<bool> {
        if self.dialog.is_some() || self.look.is_some() || self.ui.popup_open() {
            return None;
        }
        if !self.is_dragging() {
            self.hold = Some(Hold::Dragging(Drag {
                from: paths.first()?.parent()?.to_path_buf(),
                paths: paths.to_vec(),
                at,
                held: Modifiers::NONE,
                settled,
                whose: Whose::Theirs,
                scroll_ms: None,
            }));
        }
        if let Some(Hold::Dragging(drag)) = &mut self.hold {
            (drag.at, drag.settled) = (at, settled);
        }
        self.pass(&InputEvent::PointerMoved { position: at }, now_ms);
        self.show_drag();
        self.wish().map(|(copy, _)| copy)
    }

    /// They are somewhere else now.
    pub fn held_elsewhere(&mut self, now_ms: u64) {
        if let Some(Hold::Dragging(drag)) = &mut self.hold {
            (drag.at, drag.settled) = (AWAY, None);
            if drag.whose == Whose::Theirs {
                self.let_go();
            }
            self.ui.set_visible(self.held.0, false);
            self.pass(&InputEvent::PointerLeft, now_ms);
        }
    }

    /// They were let go of here.
    pub fn dropped(&mut self, at: Point, copy: bool) {
        if let Some(Hold::Dragging(drag)) = &mut self.hold {
            (drag.at, drag.settled) = (at, Some(copy));
            self.drop_here();
        }
    }

    /// They were let go of in another program, or nowhere.
    pub fn dropped_elsewhere(&mut self, now_ms: u64) {
        self.let_go();
        // shortcut: if they are moved and it takes longer than this they are
        // shown until the folder is read again, unless folders come to be watched.
        self.look_again_ms = Some(now_ms + 500);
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
