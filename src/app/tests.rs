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
        // Nor does a test touch what was copied by whoever runs it.
        hand.app.clipboard = Clipboard::private();
        // Nothing is opened by a test. What would be is said in the status bar.
        hand.app.opener = |paths, with, tell| {
            let names: Vec<_> = paths.iter().map(|p| folder::name_of(p)).collect();
            let with = with.map_or(String::new(), |p| format!(" with {}", p.name));
            tell.send(format!("opened {}{with}", names.join(" ")))
                .unwrap();
        };
        // Nor are the drives of whoever runs it.
        hand.app.plugged = channel().1;
        hand.app.drives.clear();
        hand.app.look_for_places();
        hand.app.drive_work = |task, tell| {
            let done = match task {
                plug::Task::Open(id, _) if id == "broken" => plug::Done::Failed("no".into()),
                plug::Task::Open(id, Some(word)) if word != "o/pen" => {
                    plug::Done::Failed(format!("{id}: wrong passphrase"))
                }
                plug::Task::Open(id, _) => {
                    let dir = PathBuf::from(&id).join("one");
                    plug::Done::Opened(id, dir)
                }
                plug::Task::Eject(_) => plug::Done::Out,
            };
            tell.send(done).unwrap();
        };
        hand.app.finder = |_| {
            let one = |(name, fits): (&str, _)| Program {
                name: name.into(),
                file: name.into(),
                fits,
            };
            let all = [("Editor", true), ("Vi", true), ("Ape", false)];
            let more = [("Paint", false), ("Player", false)];
            Ok(Some(all.into_iter().chain(more).map(one).collect()))
        };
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
    assert_eq!(hand.rows(), ["one", "two", "note.txt"]);
    hand.key(KeyCode::Enter, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0.join("one"));
    assert_eq!(hand.rows(), ["deep"]);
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
    assert_eq!(hand.rows(), ["two"]);
    // Backspace is the field's while it is being typed in.
    hand.key(KeyCode::Backspace, Modifiers::NONE);
    assert_eq!(hand.dir(), scratch.0);
    assert_eq!(hand.rows(), ["two", "note.txt"]);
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
    assert_eq!(hand.rows(), ["deep"]);
}

#[test]
fn a_pressed_title_sorts_and_a_double_click_opens() {
    let scratch = Scratch::new("mouse");
    let mut hand = Hand::at(&scratch);
    let table = hand.app.ui.bounds(hand.app.panes[0].nodes.table).unwrap();
    hand.click(Point::new(table.x + 20, table.y + 5));
    assert_eq!(hand.rows(), ["two", "one", "note.txt"]);
    let first = Point::new(table.x + 20, table.y + 32 + 5);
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

// — doing things to files —

impl Hand {
    /// Until every job is done, or one of them asks something.
    fn work(&mut self) {
        for _ in 0..1000 {
            self.app.update(&[], self.now);
            if !self.app.is_working() || self.app.dialog.is_some() {
                self.settle();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("a job was never done");
    }

    fn type_in(&mut self, text: &str) {
        let typed: Vec<_> = text.chars().map(|ch| InputEvent::Text { ch }).collect();
        self.give(&typed);
    }

    fn status(&self) -> &str {
        let label: &Label = self.app.ui.widget(self.app.status).unwrap();
        label.text()
    }

    fn marked(&mut self) -> Vec<String> {
        let active = self.app.active;
        let tab = self.app.panes[active].tab();
        let rows = tab.marked.iter().filter_map(|&r| tab.entry(r));
        rows.map(|e| e.label.clone()).collect()
    }
}

const NONE: Modifiers = Modifiers::NONE;

#[test]
fn a_new_folder_and_a_rename_are_typed_chosen_and_undone() {
    let scratch = Scratch::new("naming");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::N, Modifiers::CTRL.set(Modifiers::SHIFT, true));
    hand.type_in("a/b");
    hand.key(KeyCode::Enter, NONE);
    assert!(hand.app.dialog.is_some(), "that is no name");
    // The name offered was all selected, so typing took its place.
    for _ in 0..2 {
        hand.key(KeyCode::Backspace, NONE);
    }
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    assert_eq!(hand.rows(), ["a", "one", "two", "note.txt"]);
    assert_eq!(hand.marked(), ["a"]);

    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::F2, NONE);
    hand.type_in("letter");
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    assert_eq!(hand.marked(), ["letter.txt"], "the ending is kept");

    for _ in 0..2 {
        hand.key(KeyCode::Z, Modifiers::CTRL);
        hand.work();
    }
    assert_eq!(hand.rows(), ["one", "two", "note.txt"]);
    // And Escape is a way out of asking.
    hand.key(KeyCode::F2, NONE);
    hand.type_in("gone");
    hand.key(KeyCode::Escape, NONE);
    assert!(hand.app.dialog.is_none() && !hand.app.is_working());
}

#[test]
fn several_are_cut_pasted_and_asked_about_once() {
    let scratch = Scratch::new("paste");
    std::fs::write(scratch.0.join("two/note.txt"), "other").unwrap();
    std::fs::create_dir(scratch.0.join("two/one")).unwrap();
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::A, Modifiers::CTRL);
    // All but `two`, where they are going.
    hand.key(KeyCode::Home, Modifiers::CTRL);
    hand.key(KeyCode::ArrowDown, Modifiers::CTRL);
    hand.key(KeyCode::Space, Modifiers::CTRL);
    assert_eq!(hand.marked(), ["one", "note.txt"]);
    assert!(hand.status().contains("2 selected"), "{}", hand.status());
    hand.key(KeyCode::X, Modifiers::CTRL);
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.dir(), scratch.0.join("two"));
    hand.key(KeyCode::V, Modifiers::CTRL);
    hand.work();
    // First about the folder, whose third button puts them together.
    assert!(hand.app.dialog.is_some());
    hand.key(KeyCode::Tab, NONE);
    hand.key(KeyCode::Tab, NONE);
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    // Then about the file: with nothing moved to, Enter skips it.
    assert!(hand.app.dialog.is_some());
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    assert!(!hand.app.is_working());
    assert_eq!(hand.rows(), ["one", "note.txt"]);
    assert!(scratch.0.join("two/one/deep").is_dir());
    assert!(!scratch.0.join("one").exists());
    let text = |path: &str| std::fs::read_to_string(scratch.0.join(path)).unwrap();
    assert_eq!(
        (text("note.txt"), text("two/note.txt")),
        ("hello".into(), "other".into())
    );
}

#[test]
fn a_copy_is_pasted_again_and_a_cut_only_once() {
    let scratch = Scratch::new("again");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::V, Modifiers::CTRL);
    assert!(hand.status().contains("no files"), "{}", hand.status());
    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::C, Modifiers::CTRL);
    for _ in 0..2 {
        hand.key(KeyCode::V, Modifiers::CTRL);
        hand.work();
    }
    let all = ["one", "two", "note 2.txt", "note 3.txt", "note.txt"];
    assert_eq!(hand.rows(), all);
    hand.key(KeyCode::X, Modifiers::CTRL);
    for _ in 0..2 {
        hand.key(KeyCode::V, Modifiers::CTRL);
        hand.work();
    }
    assert!(hand.status().contains("no files"), "{}", hand.status());
    assert_eq!(hand.rows(), all);
}

#[test]
fn the_trash_gives_back_and_deleting_asks_first() {
    let scratch = Scratch::new("throw");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::ArrowDown, NONE);
    hand.key(KeyCode::Delete, NONE);
    hand.work();
    assert_eq!(hand.rows(), ["one", "note.txt"]);
    assert_eq!(hand.marked(), ["note.txt"], "where the hand was");
    hand.key(KeyCode::Z, Modifiers::CTRL);
    hand.work();
    assert_eq!(hand.marked(), ["two"]);

    // Enter alone does no harm.
    hand.key(KeyCode::Delete, Modifiers::SHIFT);
    hand.key(KeyCode::Enter, NONE);
    assert!(hand.app.dialog.is_none() && !hand.app.is_working());
    hand.key(KeyCode::Delete, Modifiers::SHIFT);
    hand.key(KeyCode::Tab, NONE);
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    assert_eq!(hand.rows(), ["one", "note.txt"]);
}

#[test]
fn in_a_field_the_keys_are_the_field_s() {
    let scratch = Scratch::new("field");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::F, Modifiers::CTRL);
    for (code, held) in [
        (KeyCode::Delete, NONE),
        (KeyCode::Delete, Modifiers::SHIFT),
        (KeyCode::X, Modifiers::CTRL),
        (KeyCode::Backspace, Modifiers::CTRL),
    ] {
        hand.key(code, held);
        assert!(hand.app.dialog.is_none() && !hand.app.is_working());
        assert_eq!(hand.app.clipboard.taking()().unwrap(), None);
    }
    assert_eq!(hand.rows().len(), 3);
}

#[test]
fn the_other_pane_and_the_menu_reach_the_same_things() {
    let scratch = Scratch::new("menu");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::F3, NONE);
    hand.key(KeyCode::Enter, NONE);
    hand.key(KeyCode::F6, NONE);
    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::F5, Modifiers::SHIFT);
    hand.work();
    assert!(scratch.0.join("one/note.txt").is_file());

    // The secondary button on the first row, and the menu's last but one.
    let table = hand.app.ui.bounds(hand.app.panes[0].nodes.table).unwrap();
    let secondary = |y| {
        [ElementState::Down, ElementState::Up].map(|state| InputEvent::PointerButton {
            button: PointerButton::Right,
            state,
            position: Point::new(table.x + 20, table.y + y),
            modifiers: NONE,
        })
    };
    hand.give(&secondary(32 + 5));
    assert_eq!(hand.marked(), ["one"]);
    assert!(hand.app.ui.popup_open());
    hand.key(KeyCode::ArrowUp, NONE);
    hand.key(KeyCode::ArrowUp, NONE);
    hand.key(KeyCode::Enter, NONE);
    assert!(!hand.app.ui.popup_open());
    let asked = hand.app.dialog.is_some();
    hand.key(KeyCode::Escape, NONE);
    assert!(asked, "for the name of a new folder");
    // Below the rows it is about the folder, and nothing is chosen.
    hand.give(&secondary(300));
    assert_eq!(hand.marked(), [""; 0]);
    hand.key(KeyCode::Escape, NONE);
    hand.key(KeyCode::Delete, NONE);
    assert!(!hand.app.is_working());
}

#[test]
fn quitting_in_the_middle_asks_and_leaves_nothing_half_done() {
    let scratch = Scratch::new("quit");
    let big = std::fs::File::create(scratch.0.join("note.txt")).unwrap();
    big.set_len(20 << 30).unwrap();
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::C, Modifiers::CTRL);
    hand.key(KeyCode::V, Modifiers::CTRL);
    assert!(!hand.app.may_quit());
    // Drawn small while a dialog is up, which is where arithmetic goes wrong.
    let size = Size::new(1, 1);
    hand.app.update(
        &[InputEvent::SurfaceResized {
            size,
            scale_factor: 2.0,
        }],
        hand.now,
    );
    hand.key(KeyCode::Escape, NONE);
    assert!(!hand.app.quit && hand.app.is_working());
    let size = Size::new(800, 600);
    hand.app.update(
        &[InputEvent::SurfaceResized {
            size,
            scale_factor: 1.0,
        }],
        hand.now,
    );
    hand.key(KeyCode::Q, Modifiers::CTRL);
    hand.key(KeyCode::Tab, NONE);
    hand.key(KeyCode::Enter, NONE);
    assert!(hand.app.quit);
    assert!(!scratch.0.join("note 2.txt").exists());
}
// — how it looks —

#[test]
fn a_step_of_the_path_goes_there_and_beside_them_it_is_typed() {
    let scratch = Scratch::new("crumbs");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::Enter, NONE);
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.dir(), scratch.0.join("one/deep"));
    let nodes = hand.app.panes[0].nodes;
    let steps = steps(&hand.dir(), places::home().as_deref()).len();
    hand.app.on(Message::Step(0, Some(steps - 2)));
    hand.settle();
    assert_eq!(hand.dir(), scratch.0.join("one"));

    // A short way, so that there is room beside it.
    hand.app.panes[0].tab().go("/".into());
    hand.settle();
    let bar = hand.app.ui.bounds(nodes.crumbs).unwrap();
    hand.click(Point::new(bar.right() - 4, bar.y + bar.height / 2));
    assert_eq!(hand.app.ui.focused(), Some(nodes.path));
    assert!(!hand.app.ui.visible(nodes.crumbs));
    hand.type_in("nonsense");
    hand.key(KeyCode::Escape, NONE);
    assert!(hand.app.ui.visible(nodes.crumbs) && !hand.app.ui.visible(nodes.path));

    hand.key(KeyCode::L, Modifiers::CTRL);
    hand.type_in(&scratch.0.to_string_lossy());
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.dir(), scratch.0, "typed over all that was there");
    assert!(hand.app.ui.visible(nodes.crumbs));
}

#[test]
fn the_steps_start_at_home_or_at_the_top() {
    let names = |dir: &str| {
        let steps = steps(Path::new(dir), Some(Path::new("/home/ola")));
        assert_eq!(steps.last().unwrap().1, Path::new(dir));
        steps.into_iter().map(|s| s.0).collect::<Vec<_>>()
    };
    assert_eq!(names("/home/ola/Bilder/2026"), ["Home", "Bilder", "2026"]);
    assert_eq!(names("/home/ola"), ["Home"]);
    assert_eq!(names("/home/olav"), ["/", "home", "olav"]);
    assert_eq!(names("/"), ["/"]);
}

#[test]
fn a_grid_is_gone_about_in_four_directions_and_stays_a_grid() {
    let scratch = Scratch::new("grid");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::G, Modifiers::CTRL);
    hand.key(KeyCode::ArrowRight, NONE);
    assert_eq!(hand.marked(), ["two"]);
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.dir(), scratch.0.join("two"));
    hand.key(KeyCode::Backspace, NONE);
    let table = hand.app.ui.bounds(hand.app.panes[0].nodes.table).unwrap();
    hand.click(Point::new(table.x + 20, table.y + 32 + 40));
    assert_eq!(hand.marked(), ["one"]);
    // To the right of the last, on the same line as it.
    hand.click(Point::new(table.right() - 20, table.y + 32 + 40));
    assert_eq!(hand.marked(), [""; 0]);
    hand.key(KeyCode::T, Modifiers::CTRL);
    assert!(hand.app.panes[0].tab().view.grid, "in a new tab too");
}

#[test]
fn a_list_with_nothing_in_it_says_why() {
    let scratch = Scratch::new("empty");
    let mut hand = Hand::at(&scratch);
    let said = |hand: &Hand| {
        let label: &Label = hand.app.ui.widget(hand.app.panes[0].nodes.empty).unwrap();
        label.text().to_owned()
    };
    assert_eq!(said(&hand), "");
    hand.type_in("zzz");
    assert!(said(&hand).contains("name"), "{}", said(&hand));
    hand.key(KeyCode::Escape, NONE);
    hand.key(KeyCode::ArrowDown, NONE);
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(said(&hand), "This folder is empty");
}

#[test]
fn the_side_bar_s_headings_go_nowhere_and_its_places_do() {
    let scratch = Scratch::new("side");
    let mut hand = Hand::at(&scratch);
    let first = hand.app.rows.iter().position(Option::is_some).unwrap();
    assert_eq!(first, 1, "under a heading");
    let list = hand.app.ui.bounds(hand.app.sidebar).unwrap();
    let theme = *hand.app.ui.theme();
    let sidebar: &List<Message> = hand.app.ui.widget(hand.app.sidebar).unwrap();
    let row = sidebar.row_height(&theme);
    hand.click(Point::new(list.x + 40, list.y + row / 2));
    assert_eq!(hand.dir(), scratch.0);
    let system = hand.app.places.iter().position(|p| p.drive).unwrap();
    let system = hand.app.rows.iter().position(|&at| at == Some(system));
    let y = list.y + row * system.unwrap() as i32 + row / 2;
    hand.click(Point::new(list.x + 40, y));
    assert_eq!(hand.dir().parent(), None);
}

impl Hand {
    /// The middle of the row at the side with this name.
    fn place(&self, name: &str) -> Point {
        let at = self.app.places.iter().position(|p| p.label == name);
        let row = self
            .app
            .rows
            .iter()
            .position(|&row| row.is_some() && row == at);
        let list = self.app.ui.bounds(self.app.sidebar).unwrap();
        let sidebar: &List<Message> = self.app.ui.widget(self.app.sidebar).unwrap();
        let tall = sidebar.row_height(self.app.ui.theme());
        Point::new(list.x + 40, list.y + tall * row.unwrap() as i32 + tall / 2)
    }

    fn plug(&mut self, drives: &[(&str, &str, bool, Option<PathBuf>)]) {
        let (tell, plugged) = channel();
        self.app.plugged = plugged;
        let drives = drives.iter().map(|(id, name, locked, dir)| Drive {
            id: (*id).into(),
            name: (*name).into(),
            locked: *locked,
            dir: dir.clone(),
        });
        tell.send(drives.collect()).unwrap();
        self.give(&[]);
    }
}

#[test]
fn a_drive_is_opened_when_it_is_gone_to_and_left_when_it_goes() {
    let scratch = Scratch::new("drive");
    let mut hand = Hand::at(&scratch);
    let id = scratch.0.to_str().unwrap();
    let said = |hand: &Hand| hand.app.notice.clone().map(|(_, said)| said);
    hand.plug(&[(id, "STICK", false, None), ("broken", "BAD", false, None)]);
    assert_eq!(
        hand.dir(),
        scratch.0,
        "nothing is opened by being plugged in"
    );
    hand.click(hand.place("BAD"));
    assert_eq!(said(&hand).unwrap(), "The drive: no");
    assert_eq!(hand.dir(), scratch.0);
    hand.click(hand.place("STICK"));
    assert_eq!(hand.dir(), scratch.0.join("one"));
    assert_eq!(hand.rows(), ["deep"]);

    // Ejected by the secondary button, and by the menu when it is gone into.
    hand.plug(&[(id, "STICK", false, Some(scratch.0.join("one")))]);
    let at = hand.place("STICK");
    let press = |state| InputEvent::PointerButton {
        button: PointerButton::Right,
        state,
        position: at,
        modifiers: Modifiers::NONE,
    };
    hand.give(&[press(ElementState::Down), press(ElementState::Up)]);
    assert_eq!(hand.app.menu, [Some(Command::Eject)]);
    hand.app.on_menu(MenuEvent::Picked(0));
    hand.give(&[]);
    assert_eq!(said(&hand).unwrap(), "The drive can be taken out now");
    hand.app.open_main_menu(0);
    assert!(hand.app.menu.contains(&Some(Command::Eject)));
    hand.app.on_menu(MenuEvent::Dismissed);

    hand.plug(&[]);
    assert_eq!(Some(hand.dir()), places::home(), "not left in what is gone");
    hand.app.open_main_menu(0);
    assert!(!hand.app.menu.contains(&Some(Command::Eject)));
}

#[test]
fn a_locked_drive_asks_for_its_passphrase_and_does_not_show_it() {
    let scratch = Scratch::new("locked");
    let mut hand = Hand::at(&scratch);
    let id = scratch.0.to_str().unwrap();
    hand.plug(&[(id, "SAFE", true, None)]);
    for (word, opened) in [("wrong", false), ("o/pen", true)] {
        hand.click(hand.place("SAFE"));
        let input = hand.app.dialog.as_ref().unwrap().inputs[0];
        let typed: Vec<_> = word.chars().map(|ch| InputEvent::Text { ch }).collect();
        hand.give(&typed);
        let field: &TextInput<Message> = hand.app.ui.widget(input).unwrap();
        assert_eq!(field.text(), word);
        hand.key(KeyCode::Enter, Modifiers::NONE);
        assert!(hand.app.dialog.is_none());
        assert_eq!(hand.dir() == scratch.0.join("one"), opened);
    }
}

// — opening —

#[test]
fn files_are_opened_all_that_are_marked_and_folders_gone_into() {
    let scratch = Scratch::new("open");
    std::fs::write(scratch.0.join("b.txt"), "").unwrap();
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.status(), "opened note.txt");
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.app.open(0, 3);
    hand.give(&[]);
    assert_eq!(hand.status(), "opened b.txt note.txt", "and no folders");
    // On a folder, it is the folder that is meant.
    hand.app.open(0, 0);
    hand.settle();
    assert_eq!(hand.dir(), scratch.0.join("one"));
}

#[test]
fn a_whole_folder_of_files_is_not_opened_by_a_slip() {
    let scratch = Scratch::new("many");
    for n in 0..20 {
        std::fs::write(scratch.0.join(format!("{n}.txt")), "").unwrap();
    }
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.app.open(0, 5);
    hand.app.show_status();
    assert!(hand.status().contains("21 items"), "{}", hand.status());
    assert!(hand.app.unopened.1.try_recv().is_err());
}

#[test]
fn a_program_is_chosen_by_arrows_by_letter_or_not_at_all() {
    let scratch = Scratch::new("with");
    let mut hand = Hand::at(&scratch);
    let mut ask = |then: &dyn Fn(&mut Hand)| {
        hand.key(KeyCode::End, NONE);
        hand.key(KeyCode::Enter, Modifiers::CTRL);
        assert!(hand.app.dialog.is_some());
        then(&mut hand);
        hand.give(&[]);
        assert!(hand.app.dialog.is_none());
        hand.status().to_owned()
    };
    let enter = |hand: &mut Hand| hand.key(KeyCode::Enter, NONE);
    assert_eq!(ask(&enter), "opened note.txt with Editor", "the usual one");
    let said = ask(&|hand| {
        for _ in 0..2 {
            hand.key(KeyCode::ArrowDown, NONE);
        }
        enter(hand);
    });
    assert_eq!(said, "opened note.txt with Ape", "past the heading");
    let said = ask(&|hand| {
        hand.type_in("pP");
        enter(hand);
    });
    assert_eq!(said, "opened note.txt with Player");
    let said = ask(&|hand| hand.key(KeyCode::Escape, NONE));
    assert!(!said.contains("open"), "{said}");
}

#[test]
fn where_there_is_no_program_that_is_said() {
    let scratch = Scratch::new("without");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::End, NONE);
    for (finder, said) in [
        (
            (|_: &[PathBuf]| Ok(Some(vec![]))) as fn(&[PathBuf]) -> _,
            "There is no program here to open it with",
        ),
        (|_| Err(io::Error::other("no")), "note.txt: no"),
    ] {
        hand.app.finder = finder;
        hand.key(KeyCode::Enter, Modifiers::CTRL);
        assert_eq!(hand.status(), said);
        assert!(hand.app.dialog.is_none());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_mac_s_programs_are_opened_and_not_gone_into() {
    let scratch = Scratch::new("app");
    std::fs::create_dir(scratch.0.join("Editor.app")).unwrap();
    let mut hand = Hand::at(&scratch);
    assert_eq!(hand.rows(), ["one", "two", "Editor.app", "note.txt"]);
    hand.app.open(0, 2);
    hand.give(&[]);
    assert_eq!(hand.status(), "opened Editor.app");
}

// — dragging —

impl Hand {
    /// The middle of a row of the first pane, or of the other one.
    fn row(&self, pane: usize, row: i32) -> Point {
        let table = self.app.ui.bounds(self.app.panes[pane].nodes.table);
        let table = table.unwrap();
        Point::new(table.x + 60, table.y + 32 * (row + 1) + 16)
    }

    fn left(&mut self, state: ElementState, position: Point, modifiers: Modifiers) {
        self.give(&[InputEvent::PointerButton {
            button: PointerButton::Left,
            state,
            position,
            modifiers,
        }]);
    }

    /// Takes hold at `from` and goes to `to`. What is said there.
    fn drag(&mut self, from: Point, to: Point) -> String {
        self.left(ElementState::Down, from, NONE);
        for position in [Point::new(from.x + 20, from.y), to] {
            self.give(&[InputEvent::PointerMoved { position }]);
        }
        self.beside()
    }

    /// What is said beside the pointer.
    fn beside(&self) -> String {
        let (card, label) = self.app.held;
        let label: &Label = self.app.ui.widget(label).unwrap();
        let shown = self.app.ui.visible(card);
        if shown { label.text() } else { "" }.into()
    }
}

#[test]
fn what_is_marked_is_dragged_into_a_folder_and_undone() {
    let scratch = Scratch::new("drag");
    let mut hand = Hand::at(&scratch);
    hand.click(hand.row(0, 0));
    hand.left(ElementState::Down, hand.row(0, 2), Modifiers::CTRL);
    hand.left(ElementState::Up, hand.row(0, 2), Modifiers::CTRL);
    assert_eq!(hand.marked(), ["one", "note.txt"]);
    let (note, two) = (hand.row(0, 2), hand.row(0, 1));
    assert_eq!(hand.drag(note, two), "Move 2 items to two");
    hand.left(ElementState::Up, two, NONE);
    hand.work();
    assert_eq!(hand.beside(), "");
    assert_eq!(hand.rows(), ["two"]);
    assert!(scratch.0.join("two/note.txt").is_file() && scratch.0.join("two/one/deep").is_dir());
    hand.key(KeyCode::Z, Modifiers::CTRL);
    hand.work();
    assert_eq!(hand.rows(), ["one", "two", "note.txt"]);
}

#[test]
fn a_drag_that_comes_to_nothing_does_nothing() {
    let scratch = Scratch::new("nowhere");
    let mut hand = Hand::at(&scratch);
    let (one, two, note) = (hand.row(0, 0), hand.row(0, 1), hand.row(0, 2));
    // Onto itself, onto a file and below them all: the folder it is in.
    for to in [one, note, hand.row(0, 6), Point::new(5000, 5000)] {
        assert_eq!(hand.drag(one, to), "one");
        hand.left(ElementState::Up, to, NONE);
        assert!(!hand.app.is_working());
    }
    // Escape, and the button let go of after it.
    assert_eq!(hand.drag(note, two), "Move note.txt to two");
    hand.key(KeyCode::Delete, NONE);
    hand.key(KeyCode::Escape, NONE);
    assert_eq!(hand.beside(), "");
    hand.left(ElementState::Up, two, NONE);
    // A hand that shakes has clicked.
    hand.left(ElementState::Down, one, NONE);
    let position = Point::new(one.x + 3, one.y - 2);
    hand.give(&[InputEvent::PointerMoved { position }]);
    assert_eq!(hand.beside(), "");
    hand.left(ElementState::Up, position, NONE);
    assert!(!hand.app.is_working());
    assert_eq!(hand.marked(), ["one"]);
    assert_eq!(hand.rows(), ["one", "two", "note.txt"]);
}

#[test]
fn the_keys_and_the_drive_say_whether_it_is_copied() {
    let scratch = Scratch::new("which");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::F3, NONE);
    hand.key(KeyCode::Enter, NONE);
    let (note, there) = (hand.row(0, 2), hand.row(1, 5));
    assert_eq!(hand.drag(note, there), "Move note.txt to one");
    let (code, copy) = if cfg!(target_os = "macos") {
        (KeyCode::AltLeft, Modifiers::ALT)
    } else {
        (KeyCode::ControlLeft, Modifiers::CTRL)
    };
    hand.key(code, NONE);
    assert_eq!(hand.beside(), "Copy note.txt to one");
    hand.left(ElementState::Up, there, copy);
    hand.work();
    assert!(scratch.0.join("note.txt").is_file() && scratch.0.join("one/note.txt").is_file());

    // A step of the way, and then a place that is another drive.
    let crumbs = hand.app.ui.bounds(hand.app.panes[0].nodes.crumbs).unwrap();
    let step = Point::new(crumbs.x + 20, crumbs.y + 16);
    let said = hand.drag(hand.row(1, 0), step);
    assert!(said.starts_with("Move deep to "), "{said}");
    hand.left(ElementState::Up, step, NONE);
    hand.work();
    assert!(scratch.0.join("deep").is_dir());
    hand.app.places.push(Place {
        label: "Stick".into(),
        dir: scratch.0.join("two"),
        icon: &icons::DRIVE,
        drive: true,
        plugged: None,
        locked: false,
        free: None,
    });
    hand.app.show_places();
    let side = hand.app.ui.bounds(hand.app.sidebar).unwrap();
    let last = Point::new(side.x + 40, side.bottom() - 16 + 32);
    hand.app.lay_out();
    let note = hand.row(0, 3);
    assert_eq!(hand.drag(note, last), "Copy note.txt to two");
}

#[cfg(feature = "window")]
#[test]
fn files_from_another_program_are_dropped_as_the_desktop_says() {
    let (scratch, other) = (Scratch::new("here"), Scratch::new("there"));
    let mut hand = Hand::at(&scratch);
    let (theirs, two) = (vec![other.0.join("one")], hand.row(0, 1));
    let away = hand.row(0, 6);
    let app = &mut hand.app;
    assert_eq!(app.held_over(&theirs, two, None, 0), Some(false));
    assert!(app.hand_over().is_none() && !app.is_handed_over());
    assert_eq!(hand.beside(), "Move one to two");
    hand.app.held_elsewhere(0);
    assert_eq!(hand.beside(), "");
    assert!(!hand.app.is_dragging());

    // From the folder that is shown there is nothing to do, unless it is asked for.
    let mine = vec![scratch.0.join("one")];
    assert_eq!(hand.app.held_over(&mine, away, Some(false), 0), None);
    assert_eq!(hand.beside(), "one");
    hand.app.dropped(away, false);
    assert!(!hand.app.is_working());

    // What it would be is said all the same, and is not what is done.
    assert_eq!(hand.app.held_over(&theirs, two, Some(true), 0), Some(false));
    assert_eq!(hand.beside(), "Copy one to two");
    hand.app.dropped(two, true);
    hand.work();
    assert_eq!(hand.beside(), "");
    assert!(scratch.0.join("two/one/deep").is_dir() && other.0.join("one/deep").is_dir());
}

#[cfg(feature = "window")]
#[test]
fn a_drag_is_handed_over_once_and_may_end_elsewhere() {
    let scratch = Scratch::new("handed");
    let mut hand = Hand::at(&scratch);
    assert!(hand.app.hand_over().is_none());
    let (note, two) = (hand.row(0, 2), hand.row(0, 1));
    hand.drag(note, two);
    let (paths, pixels, size) = hand.app.hand_over().unwrap();
    assert_eq!(paths, [scratch.0.join("note.txt")]);
    assert_eq!(pixels.len(), (size.width * size.height) as usize);
    // Nothing where the pointer is, and something beside it.
    assert_eq!((pixels[0], pixels[pixels.len() - 1] >> 24), (0, 0xff));
    assert!(hand.app.hand_over().is_none() && hand.app.is_handed_over());
    assert_eq!(hand.beside(), "Move note.txt to two");
    hand.app.held_elsewhere(hand.now);
    hand.key(KeyCode::ControlLeft, NONE);
    assert_eq!(hand.beside(), "");
    assert!(hand.app.is_handed_over());

    std::fs::remove_file(scratch.0.join("note.txt")).unwrap();
    hand.app.dropped_elsewhere(hand.now);
    assert!(!hand.app.is_handed_over());
    assert_eq!(hand.app.next_wake_ms(), Some(hand.now + 500));
    hand.give(&[]);
    assert_eq!(hand.rows(), ["one", "two"]);
}

#[test]
fn a_list_scrolls_while_something_is_held_at_its_edge() {
    let scratch = Scratch::new("edge");
    for n in 0..40 {
        std::fs::write(scratch.0.join(format!("z{n}")), "").unwrap();
    }
    let mut hand = Hand::at(&scratch);
    let list = hand.app.panes[0].nodes.table;
    let bottom = hand.app.ui.bounds(list).unwrap().bottom() - 4;
    let (note, edge) = (hand.row(0, 2), Point::new(hand.row(0, 0).x, bottom));
    hand.drag(note, edge);
    let scroll = |hand: &Hand| {
        let table: &Table<Message> = hand.app.ui.widget(list).unwrap();
        table.scroll()
    };
    // A second goes by with each.
    assert_eq!(scroll(&hand), 0);
    hand.give(&[]);
    hand.give(&[]);
    assert_eq!(scroll(&hand), 2);
    let position = hand.row(0, 4);
    hand.give(&[InputEvent::PointerMoved { position }]);
    hand.give(&[]);
    assert_eq!((scroll(&hand), hand.app.drag_wake_ms()), (2, None));
}

#[test]
fn space_shows_what_is_in_a_file_and_the_arrows_what_is_in_the_next() {
    let scratch = Scratch::new("space");
    let mut hand = Hand::at(&scratch);
    let seen = |name: &str, inside: &str| Some((name.to_owned(), inside.to_owned()));
    let none = Modifiers::NONE;
    hand.key(KeyCode::Space, none);
    assert_eq!(hand.app.seen(), seen("one", "deep/"));
    hand.key(KeyCode::ArrowDown, none);
    assert_eq!(
        hand.app.seen(),
        seen("two", "There is nothing to see in it")
    );
    hand.key(KeyCode::End, none);
    assert_eq!(hand.app.seen(), seen("note.txt", "hello"));
    // More than there is room for is paged through.
    let long: String = (0..200).map(|n| format!("{n}\n")).collect();
    std::fs::write(scratch.0.join("zoo.txt"), long).unwrap();
    hand.key(KeyCode::F5, none);
    hand.key(KeyCode::ArrowDown, none);
    hand.key(KeyCode::PageDown, none);
    let paged = hand.app.seen_from();
    assert!((10..100).contains(&paged), "{paged}");
    hand.key(KeyCode::PageUp, none);
    assert_eq!(hand.app.seen_from(), 0);
    hand.key(KeyCode::ArrowUp, none);
    // Written anew, it is read anew.
    std::fs::write(scratch.0.join("note.txt"), "hello again").unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(9);
    let note = std::fs::File::options()
        .append(true)
        .open(scratch.0.join("note.txt"));
    note.unwrap().set_modified(later).unwrap();
    hand.key(KeyCode::F5, none);
    hand.give(&[]);
    assert_eq!(hand.app.seen(), seen("note.txt", "hello again"));
    // It closes, and the list is where it was gone to.
    hand.key(KeyCode::Space, none);
    assert_eq!(hand.app.seen(), None);
    hand.key(KeyCode::Space, none);
    assert_eq!(hand.app.seen(), seen("note.txt", "hello again"));
    hand.key(KeyCode::Escape, none);
    assert_eq!(hand.app.seen(), None);
    // Typed in a field it is a space.
    hand.give(&[InputEvent::Text { ch: 'n' }]);
    hand.key(KeyCode::Space, none);
    assert_eq!(hand.app.seen(), None);
}

#[test]
fn what_is_done_while_looking_is_done_to_what_is_looked_at() {
    let scratch = Scratch::new("look-on");
    let mut hand = Hand::at(&scratch);
    let none = Modifiers::NONE;
    hand.key(KeyCode::Space, none);
    // A press on it goes no further, and the keyboard stays with the list.
    hand.click(Point::new(500, 300));
    hand.key(KeyCode::End, none);
    hand.click(Point::new(500, 300));
    assert_eq!(hand.app.seen().unwrap().0, "note.txt");
    // Into a folder, which closes it; and a letter, which filters.
    hand.key(KeyCode::Home, none);
    hand.key(KeyCode::Enter, none);
    assert_eq!(hand.dir(), scratch.0.join("one"));
    assert_eq!(hand.app.seen(), None);
    hand.key(KeyCode::Backspace, none);
    hand.key(KeyCode::Space, none);
    hand.give(&[InputEvent::Text { ch: 't' }, InputEvent::Text { ch: 'w' }]);
    assert_eq!(
        (hand.app.seen(), hand.rows()),
        (None, vec!["two".to_owned()])
    );
    // A press beside it closes it, and is a press there.
    hand.key(KeyCode::Escape, none);
    hand.key(KeyCode::Space, none);
    assert!(hand.app.seen().is_some());
    let table = hand.app.panes[0].nodes.table;
    let bounds = hand.app.ui.bounds(table).unwrap();
    hand.click(Point::new(bounds.right() - 5, bounds.y + 32 * 3 + 16));
    assert_eq!(hand.app.seen(), None);
    let tab = hand.app.panes[0].tab();
    assert_eq!(tab.selected_entry().unwrap().label, "note.txt");
    // An empty folder has nothing to look at.
    hand.app.panes[0].tab().go(scratch.0.join("two"));
    hand.settle();
    hand.key(KeyCode::Space, none);
    assert_eq!(hand.app.seen(), None);
}

#[test]
fn an_archive_is_gone_into_looked_in_and_copied_from_and_never_changed() {
    let scratch = Scratch::new("in-tar");
    let (none, ctrl) = (Modifiers::NONE, Modifiers::CTRL);
    let tar = archive::tests::tar();
    std::fs::write(scratch.0.join("a.tar"), &tar).unwrap();
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::End, none);
    hand.key(KeyCode::ArrowUp, none);
    hand.key(KeyCode::Space, none);
    assert!(hand.app.seen().unwrap().1.starts_with("deep/\ndocs/\n"));
    hand.key(KeyCode::Enter, none);
    assert_eq!(hand.dir(), scratch.0.join("a.tar"));
    assert_eq!(hand.rows(), ["deep", "docs", "trap", "abs.txt", "top.txt"]);
    hand.key(KeyCode::ArrowDown, none);
    hand.key(KeyCode::Enter, none);
    assert_eq!(hand.rows(), ["a.txt", "again.txt", "link"]);
    hand.key(KeyCode::Space, none);
    assert_eq!(hand.app.seen().unwrap().1, "from the archive");
    hand.key(KeyCode::End, none);
    assert_eq!(hand.app.seen().unwrap().1, "This is a link to /etc/passwd");
    hand.key(KeyCode::Escape, none);
    // Nothing that would change it does anything, and it says so.
    for (code, held) in [
        (KeyCode::Delete, none),
        (KeyCode::Delete, Modifiers::SHIFT),
        (KeyCode::F2, none),
        (KeyCode::X, ctrl),
        (KeyCode::V, ctrl),
        (KeyCode::N, ctrl.set(Modifiers::SHIFT, true)),
    ] {
        hand.key(code, held);
        assert!(hand.app.jobs.is_empty() && hand.app.dialog.is_none());
        let (_, said) = hand.app.notice.clone().unwrap();
        assert!(said.starts_with("Nothing in an archive"), "{said}");
    }
    // A link is not followed out of it; a file is opened as a copy.
    hand.key(KeyCode::Enter, none);
    hand.work();
    let refused = if cfg!(unix) {
        "That is a link"
    } else {
        "link: links cannot"
    };
    assert!(hand.status().starts_with(refused), "{}", hand.status());
    hand.key(KeyCode::Home, none);
    hand.key(KeyCode::Enter, none);
    hand.work();
    hand.give(&[]);
    assert_eq!(hand.status(), "opened a.txt");
    let copy = hand.app.taken_out.last().unwrap().clone();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "from the archive");
    assert!(std::fs::metadata(&copy).unwrap().permissions().readonly());
    // Copied, and pasted outside. Going up is out of it, to where it is.
    hand.key(KeyCode::C, ctrl);
    hand.key(KeyCode::Backspace, none);
    hand.key(KeyCode::Backspace, none);
    assert_eq!(hand.dir(), scratch.0);
    hand.key(KeyCode::V, ctrl);
    hand.work();
    let out = scratch.0.join("a.txt");
    assert_eq!(std::fs::read_to_string(out).unwrap(), "from the archive");
    assert!(hand.rows().contains(&"a.txt".to_owned()));
    // What was only for opening goes with the program.
    let beside = copy.with_file_name("saved by someone");
    std::fs::write(&beside, "work").unwrap();
    hand.app.stop_jobs();
    assert!(!copy.exists() && beside.exists());
    std::fs::remove_dir_all(beside.parent().unwrap()).unwrap();
    assert_eq!(std::fs::read(scratch.0.join("a.tar")).unwrap(), tar);
}

#[test]
fn several_are_renamed_at_once_as_they_are_shown() {
    let scratch = Scratch::new("rename-all");
    for n in 1..=3 {
        std::fs::write(scratch.0.join(format!("IMG_{n}.jpeg")), n.to_string()).unwrap();
    }
    let mut hand = Hand::at(&scratch);
    hand.type_in("img");
    hand.key(KeyCode::Enter, NONE);
    hand.key(KeyCode::A, Modifiers::CTRL);
    assert_eq!(hand.marked().len(), 3);
    hand.key(KeyCode::F2, NONE);
    let shown = |hand: &Hand| {
        let dialog = hand.app.dialog.as_ref().unwrap();
        let ui = &hand.app.ui;
        let line = ui.widget::<Label>(*dialog.lines.last().unwrap()).unwrap();
        let list = ui.widget::<List<Message>>(dialog.list.unwrap().1).unwrap();
        let rows = list.items().iter();
        let rows: Vec<_> = rows
            .map(|i| format!("{} {}", i.text(), i.trailing()))
            .collect();
        (
            line.text().to_owned(),
            rows.join("\n").trim_end().to_owned(),
        )
    };
    assert_eq!(shown(&hand).0, "Nothing changes yet");
    hand.key(KeyCode::Enter, NONE);
    hand.type_in("IMG_");
    hand.key(KeyCode::Tab, NONE);
    hand.type_in("note.txt");
    let (said, rows) = shown(&hand);
    assert_eq!(said, "3 of 3 change");
    assert!(rows.starts_with("IMG_1.jpeg  →  note.txt1.jpeg"), "{rows}");
    // Anew, with a name that cannot be: nothing happens before it can.
    hand.key(KeyCode::Tab, Modifiers::SHIFT);
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.key(KeyCode::Backspace, NONE);
    let (said, rows) = shown(&hand);
    assert_eq!(said, "“note.txt.jpeg”: used twice  (and 2 more)");
    assert!(rows.ends_with("used twice"), "{rows}");
    hand.key(KeyCode::Enter, NONE);
    assert!(hand.app.dialog.is_some() && !hand.app.is_working());
    hand.key(KeyCode::Tab, NONE);
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.type_in("Trip ##");
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    for n in 1..=3 {
        let now = scratch.0.join(format!("Trip 0{n}.jpeg"));
        assert_eq!(std::fs::read_to_string(now).unwrap(), n.to_string());
    }
    hand.key(KeyCode::Z, Modifiers::CTRL);
    hand.work();
    assert!(scratch.0.join("IMG_3.jpeg").exists());
    assert!(!scratch.0.join("Trip 01.jpeg").exists());
}

#[test]
fn a_search_finds_what_is_below_and_back_leads_into_it_again() {
    let scratch = Scratch::new("search");
    std::fs::write(scratch.0.join("one/deep/notes.md"), "x").unwrap();
    let mut hand = Hand::at(&scratch);
    hand.type_in("note");
    assert_eq!(hand.rows(), ["note.txt"]);
    // What is typed already is what is searched for.
    hand.key(KeyCode::F, Modifiers::CTRL | Modifiers::SHIFT);
    assert_eq!(hand.rows(), ["note.txt", "notes.md"]);
    assert_eq!(hand.status(), "2 found");
    assert!(hand.marked().is_empty(), "nobody chose anything");
    // Enter goes to the list and opens nothing; the next one does.
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.marked(), ["note.txt"]);
    hand.key(KeyCode::ArrowDown, NONE);
    let way = Path::new("one").join("deep").join("notes.md");
    let said = format!("2 found  ·  {}  ·  1 B", way.display());
    assert_eq!(hand.status(), said);
    hand.key(KeyCode::Enter, NONE);
    hand.give(&[]);
    assert_eq!(hand.status(), "opened notes.md");

    hand.key(KeyCode::Enter, Modifiers::SHIFT);
    assert_eq!(hand.dir(), scratch.0.join("one/deep"));
    assert_eq!(hand.marked(), ["notes.md"]);
    hand.key(KeyCode::ArrowLeft, Modifiers::ALT);
    assert_eq!(hand.dir(), scratch.0);
    assert_eq!(hand.rows(), ["note.txt", "notes.md"]);
    // Out of it is the folder as it was, and Back is into it once more.
    hand.key(KeyCode::Escape, NONE);
    assert_eq!(hand.rows(), ["one", "two", "note.txt"]);
    hand.key(KeyCode::ArrowLeft, Modifiers::ALT);
    assert_eq!(hand.rows().len(), 2);
    hand.key(KeyCode::ArrowRight, Modifiers::ALT);
    assert_eq!(hand.rows().len(), 3);
    // Cleared by hand, it is the folder too.
    hand.key(KeyCode::F, Modifiers::CTRL | Modifiers::SHIFT);
    hand.type_in("deep");
    assert_eq!(hand.rows(), ["deep"]);
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.key(KeyCode::Backspace, NONE);
    assert_eq!(hand.rows().len(), 3);
}

#[test]
fn what_a_search_found_is_done_things_to_where_it_is() {
    let scratch = Scratch::new("search-work");
    for way in ["one/x1", "one/deep/x2", "two/x3"] {
        std::fs::write(scratch.0.join(way), way).unwrap();
    }
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::F, Modifiers::CTRL | Modifiers::SHIFT);
    hand.type_in("x");
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.rows(), ["note.txt", "x1", "x2", "x3"]);
    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::F2, NONE);
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.type_in("x0");
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    assert!(scratch.0.join("two/x0").exists());
    assert_eq!(hand.rows(), ["note.txt", "x0", "x1", "x2"]);
    assert_eq!(hand.marked(), ["x0"]);
    // Every one has names of its own about it.
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.key(KeyCode::F2, NONE);
    assert!(hand.app.dialog.is_none());
    assert!(hand.status().contains("one at a time"));

    // A folder and what is in it are one thing to take away.
    hand.key(KeyCode::F, Modifiers::CTRL | Modifiers::SHIFT);
    hand.key(KeyCode::A, Modifiers::CTRL);
    hand.type_in("e");
    hand.key(KeyCode::Enter, NONE);
    assert_eq!(hand.rows(), ["deep", "one", "note.txt"]);
    hand.key(KeyCode::A, Modifiers::CTRL);
    let tab = hand.app.panes[0].tab();
    assert_eq!(
        tab.chosen(),
        [scratch.0.join("one"), scratch.0.join("note.txt")]
    );
    hand.key(KeyCode::Home, NONE);
    hand.key(KeyCode::Delete, Modifiers::SHIFT);
    hand.key(KeyCode::Tab, NONE);
    let dialog = hand.app.dialog.as_ref().unwrap();
    assert!(matches!(&dialog.asking, files::Asking::Delete(paths)
        if *paths == [scratch.0.join("one/deep")]));
    hand.app.choose(Choice::Yes);
    hand.work();
    assert!(!scratch.0.join("one/deep").exists() && scratch.0.join("one/x1").exists());
    assert_eq!(hand.rows(), ["one", "note.txt"]);
}

#[test]
fn what_is_in_files_is_searched_for_with_the_same_key_again() {
    let scratch = Scratch::new("search-files");
    std::fs::write(scratch.0.join("one/deep/letter"), "dear\nnote this\n").unwrap();
    let mut hand = Hand::at(&scratch);
    let below = Modifiers::CTRL | Modifiers::SHIFT;
    hand.key(KeyCode::F, below);
    hand.type_in("note");
    assert_eq!(hand.rows(), ["note.txt"]);
    hand.key(KeyCode::F, below);
    assert_eq!(hand.rows(), ["letter"]);
    hand.key(KeyCode::Enter, NONE);
    let cell = |hand: &Hand, column| {
        let table = hand.app.panes[0].nodes.table;
        let table: &Table<Message> = hand.app.ui.widget(table).unwrap();
        table.cell(0, column).to_owned()
    };
    assert_eq!(cell(&hand, 1), "2: note this");
    assert_eq!(Path::new(&cell(&hand, 2)), Path::new("one/deep"));
    // From the list the key is for the field, and for the same kind.
    hand.key(KeyCode::F, below);
    assert_eq!(hand.rows(), ["letter"]);
    // A new name changes nothing of what is in it.
    hand.key(KeyCode::Enter, NONE);
    hand.key(KeyCode::F2, NONE);
    hand.type_in("x");
    hand.key(KeyCode::Enter, NONE);
    hand.work();
    assert_eq!(hand.rows().len(), 1);
    assert_eq!(cell(&hand, 1), "2: note this");
    hand.key(KeyCode::Enter, Modifiers::SHIFT);
    assert_eq!(hand.dir(), scratch.0.join("one/deep"));
    hand.key(KeyCode::ArrowLeft, Modifiers::ALT);
    assert_eq!(cell(&hand, 1), "2: note this");
    hand.key(KeyCode::F, below);
    hand.key(KeyCode::F, below);
    assert_eq!(hand.rows(), ["note.txt"], "by name once more");
}

#[cfg(target_os = "linux")]
#[test]
fn what_was_thrown_away_is_found_in_the_trash_and_put_back() {
    let scratch = Scratch::new("in-trash");
    let mut hand = Hand::at(&scratch);
    hand.key(KeyCode::End, NONE);
    hand.key(KeyCode::Delete, NONE);
    hand.work();
    assert_eq!(hand.rows(), ["one", "two"]);

    let places = &hand.app.places;
    let trash = places.iter().position(|p| p.label == "Trash").unwrap();
    hand.app.go_to_place(trash);
    hand.settle();
    // The other tests throw things away too.
    let was = Some(scratch.0.join("note.txt"));
    let tab = hand.app.panes[0].tab();
    let mine = |row: &usize| tab.entry(*row).unwrap().was == was;
    let row = (0..tab.shown.len()).find(mine).unwrap();
    (tab.selected, tab.marked) = (Some(row), vec![row]);
    let at = tab.chosen();
    assert_eq!(hand.rows()[row], "note.txt");
    assert!(hand.app.title().starts_with("Trash"));

    // There is nowhere above it, and nothing comes in or is renamed there.
    hand.key(KeyCode::Backspace, NONE);
    hand.key(KeyCode::F2, NONE);
    hand.key(KeyCode::X, Modifiers::CTRL);
    assert!(hand.app.dialog.is_none() && trash::is(&hand.dir()));
    assert_eq!(hand.app.clipboard.taking()().unwrap(), None);
    // Deleting there is for good, and asked about; so is emptying it.
    hand.key(KeyCode::Delete, NONE);
    assert!(
        matches!(&hand.app.dialog, Some(d) if matches!(&d.asking, files::Asking::Discard(e) if e.len() == 1 && at[0] == Path::new(&e[0].name)))
    );
    hand.key(KeyCode::Escape, NONE);
    hand.app.run(Command::Empty);
    assert!(
        matches!(&hand.app.dialog, Some(d) if matches!(&d.asking, files::Asking::Empty(all) if all.iter().any(|e| at[0] == Path::new(&e.name))))
    );
    hand.key(KeyCode::Escape, NONE);
    assert!(!hand.app.is_working() && at[0].exists());

    hand.key(KeyCode::Enter, Modifiers::SHIFT);
    hand.work();
    assert!(scratch.0.join("note.txt").is_file() && !at[0].exists());
    hand.key(KeyCode::ArrowLeft, Modifiers::ALT);
    assert_eq!(hand.rows(), ["one", "two", "note.txt"]);
}

#[cfg(target_os = "linux")]
#[test]
fn nothing_is_dropped_in_a_folder_that_was_thrown_away() {
    let scratch = Scratch::new("in-thrown");
    let at = crate::trash::shown::tests::thrown_away(&scratch.0, "t", "t");
    let mut hand = Hand::at(&scratch);
    std::fs::remove_file(&at).unwrap();
    std::fs::create_dir_all(at.join("below")).unwrap();
    hand.key(KeyCode::F3, NONE);
    hand.app.panes[1].tab().go(at);
    hand.settle();
    let note = hand.row(0, 2);
    let below = hand.row(1, 0);
    assert_eq!(hand.drag(note, below), "note.txt");
    hand.key(KeyCode::Escape, NONE);
    // Nor pasted, or moved there from the other pane.
    hand.click(note);
    hand.left(ElementState::Up, note, NONE);
    hand.app.run(Command::Cut);
    hand.app.run(Command::MoveOver);
    hand.click(below);
    hand.left(ElementState::Up, below, NONE);
    hand.app.run(Command::Paste);
    assert!(hand.status().starts_with("This folder is in the trash"));
    hand.app.run(Command::NewFolder);
    assert!(hand.app.dialog.is_none());
    hand.work();
    assert!(scratch.0.join("note.txt").is_file());
}
