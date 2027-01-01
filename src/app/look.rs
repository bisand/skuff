//! A look at the file the list is at, over the list. It goes along to the next
//! one: the list keeps the keyboard, and this shows what it is at.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::SystemTime;

use denise::{ElementState, InputEvent, KeyCode, Point, Rect, Role, Size};
use denise_ui::NodeId;
use denise_ui::widgets::{Align, Button, Fit, Image, Label, Panel, TextArea};

use super::files::short;
use super::{App, Command, Message};
use crate::folder::name_of;
use crate::icons;
use crate::preview::{self, Preview, What};

/// A file as it was last written, and the room there is to show it in.
type Of = (PathBuf, Option<SystemTime>, Size);

pub struct Look {
    card: NodeId,
    name: NodeId,
    close: NodeId,
    details: NodeId,
    /// What there is to see is in one of these.
    picture: NodeId,
    text: NodeId,
    nothing: NodeId,
    /// What is shown, or being read.
    of: Option<Of>,
    reading: Option<Receiver<Preview>>,
    /// When to say that it is being read, if it still is.
    late_ms: Option<u64>,
}

impl App {
    /// Opens it, or closes it.
    pub(super) fn look(&mut self) {
        if self.close_look() || self.panes[self.active].tab().selected.is_none() {
            return;
        }
        let nowhere = Rect::new(0, 0, 0, 0);
        // `add` refuses only a parent that is gone, and the root never is.
        const HERE: &str = "the root takes children, and so does a card";
        let (ui, middle) = (&mut self.ui, Align::Center);
        let card = Panel::default().backdrop();
        let card = ui.add(ui.root(), card, nowhere).expect(HERE);
        let close = Button::new("", Message::Look)
            .with_icon(&icons::CLOSE)
            .with_role(Role::Base200)
            .no_focus();
        let picture = Image::new(Vec::new(), Size::new(0, 0)).with_fit(Fit::Center);
        let text = TextArea::from_text("")
            .with_read_only(true)
            .with_gutter(false);
        let text: TextArea<Message> = text;
        let (left, center) = (
            Label::new("").with_align(Align::Start, middle),
            Label::new("").with_align(middle, middle),
        );
        self.look = Some(Look {
            card,
            name: ui.add(card, left.clone(), nowhere).expect(HERE),
            close: ui.add(card, close, nowhere).expect(HERE),
            details: ui.add(card, left, nowhere).expect(HERE),
            picture: ui.add(card, picture, nowhere).expect(HERE),
            text: ui.add(card, text, nowhere).expect(HERE),
            nothing: ui.add(card, center, nowhere).expect(HERE),
            of: None,
            reading: None,
            late_ms: None,
        });
        self.show_look(String::new(), String::new(), What::Nothing(String::new()));
        self.lay_out_look();
    }

    /// Whether there was one to close.
    pub(super) fn close_look(&mut self) -> bool {
        self.look
            .take()
            .is_some_and(|look| self.ui.remove(look.card))
    }

    pub(super) fn is_looking(&self) -> bool {
        self.look
            .as_ref()
            .is_some_and(|look| look.reading.is_some())
    }

    pub(super) fn look_wake_ms(&self) -> Option<u64> {
        self.look.as_ref()?.late_ms
    }

    pub(super) fn lay_out_look(&mut self) {
        let Some(look) = &self.look else {
            return;
        };
        let style = self.style();
        let em = i32::from(style.size_px);
        let (row, gap) = (em * 2, em / 2);
        let (width, height) = (self.size.width as i32, self.size.height as i32);
        // What is behind is there to be seen, and pressed, if there is room.
        let margin = if width >= em * 45 { em * 3 } else { gap };
        let (width, height) = ((width - margin * 2).max(0), (height - margin * 2).max(0));
        let inner = (width - gap * 2).max(0);
        let middle = Rect::new(gap, gap + row, inner, (height - gap * 2 - row * 2).max(0));
        for (id, at) in [
            (look.card, Rect::new(margin, margin, width, height)),
            (
                look.name,
                Rect::new(em, gap, (inner - row - gap).max(0), row),
            ),
            (look.close, Rect::new(width - gap - row, gap, row, row)),
            (look.picture, middle),
            (look.text, middle),
            (look.nothing, middle),
            (look.details, Rect::new(em, middle.bottom(), inner, row)),
        ] {
            self.ui.set_layout(id, at);
        }
        for id in [look.name, look.details, look.nothing] {
            if let Some(label) = self.ui.widget_mut::<Label>(id) {
                label.set_style(style);
            }
        }
        if let Some(text) = self.ui.widget_mut::<TextArea<Message>>(look.text) {
            text.set_style(style);
        }
    }

    /// Looks at what the list is at now, if that is something else. One is read
    /// at a time, however fast the list is gone through.
    pub(super) fn follow(&mut self, now_ms: u64) {
        let Some(look) = &self.look else {
            return;
        };
        let room = self.ui.layout(look.picture);
        let room = room.map_or(Size::new(0, 0), |r| {
            Size::new(r.width as u32, r.height as u32)
        });
        let tab = self.panes[self.active].tab();
        let at = tab.selected_entry();
        let at = at.map(|e| (tab.dir.join(&e.name), e.modified, room));
        // In another folder there is something to look at once it is read.
        let over = at.is_none() && !tab.is_loading();
        if over || self.in_text() {
            self.close_look();
            return;
        }
        let Some(look) = &mut self.look else {
            return;
        };
        let heard = look.reading.as_ref().map(Receiver::try_recv);
        let late = look.late_ms.is_some_and(|then| now_ms >= then);
        match heard {
            Some(Err(TryRecvError::Empty)) => {
                if late {
                    look.late_ms = None;
                    let name = look.of.as_ref().map_or(String::new(), |of| name_of(&of.0));
                    self.show_look(name, String::new(), What::Nothing("Reading…".into()));
                }
                return;
            }
            Some(heard) => {
                (look.reading, look.late_ms) = (None, None);
                if look.of == at {
                    let seen = heard.unwrap_or_else(|_| Preview {
                        name: at.map_or(String::new(), |of| name_of(&of.0)),
                        details: String::new(),
                        // It fell over, which its thread has said on stderr.
                        what: What::Nothing("This file cannot be shown".into()),
                    });
                    self.show_look(seen.name, seen.details, seen.what);
                    return;
                }
            }
            None => {}
        }
        if at.is_none() || look.of == at {
            return;
        }
        look.of.clone_from(&at);
        let (tell, seen) = channel();
        (look.reading, look.late_ms) = (Some(seen), Some(now_ms + 150));
        std::thread::spawn(move || {
            let Some((path, _, room)) = at else {
                return;
            };
            let sent = tell.send(preview::look(&path, room));
            if sent.is_ok()
                && let Some(wake) = crate::tab::WAKE.get()
            {
                wake();
            }
        });
    }

    fn show_look(&mut self, name: String, details: String, what: What) {
        let Some(look) = &self.look else {
            return;
        };
        let (picture, text, nothing) = (look.picture, look.text, look.nothing);
        let ui = &mut self.ui;
        ui.set_visible(picture, matches!(what, What::Picture(..)));
        ui.set_visible(text, matches!(what, What::Text(_)));
        ui.set_visible(nothing, matches!(what, What::Nothing(_)));
        for (id, said) in [(look.name, short(&name)), (look.details, details)] {
            if let Some(label) = ui.widget_mut::<Label>(id) {
                label.set_text(said);
            }
        }
        match what {
            What::Picture(pixels, size) => {
                if let Some(image) = ui.widget_mut::<Image>(picture) {
                    image.set_pixels(pixels, size);
                }
            }
            What::Text(said) => {
                if let Some(area) = ui.widget_mut::<TextArea<Message>>(text) {
                    area.set_text(&said);
                }
            }
            What::Nothing(said) => {
                if let Some(label) = ui.widget_mut::<Label>(nothing) {
                    label.set_text(said);
                }
            }
        }
    }

    /// Whether it had the event. The rest is for the list, which it follows.
    pub(super) fn look_takes(&mut self, event: &InputEvent, now_ms: u64) -> bool {
        let Some(look) = &self.look else {
            return false;
        };
        let (card, text) = (self.ui.bounds(look.card), look.text);
        let on_it = |at| card.is_some_and(|card| card.contains(at));
        match *event {
            InputEvent::Key {
                code: KeyCode::Escape,
                state: ElementState::Down,
                ..
            } => self.run(Command::Look),
            InputEvent::Key {
                code: code @ (KeyCode::PageUp | KeyCode::PageDown),
                state: ElementState::Down,
                ..
            } if self.ui.visible(text) => {
                let Some(at) = self.ui.bounds(text) else {
                    return true;
                };
                // All but a line or two of what is seen, to go on reading from.
                let by = (at.height - i32::from(self.style().size_px) * 2).max(1) as f32;
                let down = code == KeyCode::PageDown;
                let scroll = InputEvent::PointerScroll {
                    delta_x: 0.0,
                    delta_y: if down { by } else { -by },
                    position: Point::new(at.x, at.y),
                };
                self.pass(&scroll, now_ms);
            }
            // A press beside it is for what is there, which is then to be seen.
            InputEvent::PointerButton {
                state: ElementState::Down,
                position,
                ..
            } if !on_it(position) => {
                self.close_look();
                return false;
            }
            InputEvent::PointerScroll { position, .. } if !on_it(position) => {}
            InputEvent::PointerButton { .. }
            | InputEvent::PointerMoved { .. }
            | InputEvent::PointerScroll { .. } => {
                self.pass(event, now_ms);
                // Text is pressed to be marked, and has no use for the keyboard.
                if self.ui.focused() == Some(text) {
                    self.focus_table();
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
impl App {
    /// The name on it and what is in it, if there is one.
    pub(super) fn seen(&self) -> Option<(String, String)> {
        let look = self.look.as_ref()?;
        let label = |id| self.ui.widget::<Label>(id).map(|l| l.text().to_owned());
        let inside = if self.ui.visible(look.text) {
            self.ui.widget::<TextArea<Message>>(look.text)?.text()
        } else {
            label(look.nothing)?
        };
        Some((label(look.name)?, inside))
    }

    /// The first line of its text that is on the screen.
    pub(super) fn seen_from(&self) -> usize {
        let text = self.look.as_ref().unwrap().text;
        let text: &TextArea<Message> = self.ui.widget(text).unwrap();
        text.top()
    }
}
