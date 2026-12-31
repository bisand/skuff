use super::*;
use crate::tab::tests::Scratch;
use denise::{Point, PointerButton};

struct Hand {
    app: App,
    now: u64,
}

impl Hand {
    fn at(scratch: &Scratch) -> Self {
        let app = App::new(
            Size::new(1100, 600),
            1.0,
            &scratch.0,
            denise::theme::DARK,
            16,
        );
        let mut hand = Self { app, now: 0 };
        hand.settle();
        hand
    }

    fn give(&mut self, events: &[InputEvent]) {
        self.now += 1000;
        self.app.update(events, self.now);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..500 {
            if !self.app.is_loading() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.app.update(&[], self.now);
        }
        panic!("a folder was never read");
    }

    fn key(&mut self, code: KeyCode, modifiers: Modifiers) {
        self.give(&[InputEvent::Key {
            code,
            state: ElementState::Down,
            repeat: false,
            modifiers,
        }]);
    }

    fn click(&mut self, position: Point) {
        self.give(
            &[ElementState::Down, ElementState::Up].map(|state| InputEvent::PointerButton {
                button: PointerButton::Left,
                state,
                position,
                modifiers: Modifiers::NONE,
            }),
        );
    }

    fn dir(&mut self) -> PathBuf {
        let active = self.app.active;
        self.app.panes[active].tab().dir.clone()
    }

    fn rows(&self) -> Vec<String> {
        let table: &Table<Message> = self
            .app
            .ui
            .widget(self.app.panes[self.app.active].nodes.table)
            .unwrap();
        (0..table.row_count())
            .map(|r| table.cell(r, 0).to_owned())
            .collect()
    }
}

#[test]
fn the_keyboard_alone_gets_there_and_back() {
    let scratch = Scratch::new("keys");
    let mut hand = Hand::at(&scratch);
    assert_eq!(hand.rows(), ["one/", "two/", "note.txt"]);
    hand.key(KeyCode::Enter, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0.join("one"));
    assert_eq!(hand.rows(), ["deep/"]);
    hand.key(KeyCode::Backspace, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0);
    hand.key(KeyCode::ArrowDown, Modifiers::NONE);
    hand.key(KeyCode::Enter, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0.join("two"));
    // An empty folder, which has no list to be at, can still be left.
    assert!(hand.rows().is_empty());
    hand.key(KeyCode::ArrowLeft, Modifiers::ALT);
    assert_eq!(hand.dir(), scratch.0);
    hand.key(KeyCode::H, Modifiers::CTRL);
    assert!(hand.rows().contains(&".hidden".to_owned()));
    hand.key(KeyCode::Q, Modifiers::CTRL);
    assert!(hand.app.quit);
}

#[test]
fn typing_at_the_list_filters_it_and_escape_brings_it_back() {
    let scratch = Scratch::new("filter");
    let mut hand = Hand::at(&scratch);
    hand.give(&[InputEvent::Text { ch: 't' }, InputEvent::Text { ch: 'w' }]);
    assert_eq!(hand.rows(), ["two/"]);
    // Backspace is the field's while it is being typed in.
    hand.key(KeyCode::Backspace, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0);
    assert_eq!(hand.rows(), ["two/", "note.txt"]);
    hand.key(KeyCode::Escape, Modifiers::NONE);
    assert_eq!(hand.rows().len(), 3);
    hand.give(&[InputEvent::Text { ch: 'w' }]);
    hand.key(KeyCode::Enter, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0.join("two"));
}

#[test]
fn a_command_s_letter_is_not_typed_as_well() {
    let scratch = Scratch::new("letter");
    let mut hand = Hand::at(&scratch);
    let down = InputEvent::Key {
        code: KeyCode::T,
        state: ElementState::Down,
        repeat: false,
        modifiers: Modifiers::CTRL,
    };
    hand.give(&[down, InputEvent::Text { ch: 't' }]);
    assert_eq!(hand.app.panes[0].tabs.len(), 2);
    assert_eq!(hand.rows().len(), 3, "nothing was filtered");
    // AltGr, as some systems report it, types.
    assert_eq!(
        command(KeyCode::Q, Modifiers::CTRL.set(Modifiers::ALT, true), false),
        None
    );
}

#[test]
fn two_panes_go_their_own_ways_and_closing_keeps_the_one_in_use() {
    let scratch = Scratch::new("panes");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::F3, Modifiers::NONE);
    hand.key(KeyCode::Enter, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0.join("one"));
    hand.key(KeyCode::F6, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0);
    hand.key(KeyCode::F6, Modifiers::NONE);
    hand.key(KeyCode::F3, Modifiers::NONE);
    assert!(!hand.app.is_split());
    assert_eq!(hand.dir(), scratch.0.join("one"));
    assert_eq!(hand.rows(), ["deep/"]);
}

#[test]
fn a_pressed_title_sorts_and_a_double_click_opens() {
    let scratch = Scratch::new("mouse");
    let mut hand = Hand::at(&scratch);
    let table = hand.app.ui.bounds(hand.app.panes[0].nodes.table).unwrap();
    hand.click(Point::new(table.x + 20, table.y + 5));
    assert_eq!(hand.rows(), ["two/", "one/", "note.txt"]);
    let first = Point::new(table.x + 20, table.y + 28 + 5);
    let [down, up] =
        [ElementState::Down, ElementState::Up].map(|state| InputEvent::PointerButton {
            button: PointerButton::Left,
            state,
            position: first,
            modifiers: Modifiers::NONE,
        });
    hand.give(&[down.clone(), up.clone(), down, up]);
    assert_eq!(hand.dir(), scratch.0.join("two"));
}

#[test]
fn tabs_close_down_to_the_last_one_and_no_further() {
    let scratch = Scratch::new("tabs");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::T, Modifiers::CTRL);
    hand.key(KeyCode::Enter, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0.join("one"));
    hand.key(KeyCode::Tab, Modifiers::CTRL);
    assert_eq!(hand.dir(), scratch.0);
    hand.key(KeyCode::W, Modifiers::CTRL);
    assert_eq!(hand.dir(), scratch.0.join("one"));
    hand.key(KeyCode::W, Modifiers::CTRL);
    assert_eq!(hand.app.panes[0].tabs.len(), 1);
}

#[test]
fn it_holds_together_at_any_size() {
    let scratch = Scratch::new("sizes");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::F3, Modifiers::NONE);
    for (width, height, scale_factor) in [(1, 1, 1.0), (300, 200, 2.0), (4000, 2000, 1.5)] {
        hand.give(&[InputEvent::SurfaceResized {
            size: Size::new(width, height),
            scale_factor,
        }]);
        hand.key(KeyCode::ArrowDown, Modifiers::NONE);
        assert_eq!(hand.rows().len(), 3);
    }
}

#[test]
fn a_typed_path_starts_at_home_here_or_the_root() {
    let to = |typed| entered(typed, Path::new("/srv"), Some("/home/ola".into()));
    assert_eq!(to("~"), Path::new("/home/ola"));
    assert_eq!(to(" ~/Bilder "), Path::new("/home/ola/Bilder"));
    assert_eq!(to("~kari"), Path::new("/srv/~kari"));
    assert_eq!(to("music"), Path::new("/srv/music"));
    assert_eq!(to("/etc"), Path::new("/etc"));
}

#[test]
fn the_number_keys_sort_and_the_title_shows_it() {
    let scratch = Scratch::new("numbers");
    let mut hand = Hand::at(&scratch);
    let sorted = |hand: &Hand| {
        let table: &Table<Message> = hand.app.ui.widget(hand.app.panes[0].nodes.table).unwrap();
        table.sorted()
    };
    hand.key(KeyCode::Digit2, Modifiers::CTRL);
    assert_eq!(sorted(&hand), Some((1, SortOrder::Ascending)));
    hand.key(KeyCode::Digit2, Modifiers::CTRL);
    assert_eq!(sorted(&hand), Some((1, SortOrder::Descending)));
}
