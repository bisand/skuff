//! In a window, on any desktop.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use denise::{DamageTracker, Frame, InputEvent, Pen, Point, Rect, Size};
use denise_winit::{
    DeniseApp, Drag, DropAction, FilesOver, Picture, Waker, WindowConfig, run_with,
};

use crate::app::App;
use crate::{Start, tab};

pub fn run(start: Start) -> Result<(), Box<dyn std::error::Error>> {
    run_with(
        WindowConfig {
            title: "Skuff".into(),
            size: Size::new(1100, 640),
            app_id: Some("skuff".into()),
            ..WindowConfig::default()
        },
        move |size, scale| {
            let mut app = start.build(size, scale);
            // The window system draws the pointer.
            app.ui.show_cursor(false);
            Window {
                app,
                started: Instant::now(),
            }
        },
    )?;
    Ok(())
}

struct Window {
    app: App,
    started: Instant,
}

impl Window {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}

impl DeniseApp for Window {
    fn update(&mut self, events: &[InputEvent], damage: &mut DamageTracker) {
        self.app.update(events, self.now());
        if self.app.ui.needs_paint() {
            let pending = self.app.ui.pending_damage();
            // Something to paint and no word of where is everywhere.
            if pending.is_empty() {
                damage.add_full();
            }
            for rect in pending {
                damage.add(*rect);
            }
        }
    }

    fn render(&mut self, frame: &mut Frame<'_>, _damage: &[Rect]) {
        self.app.ui.paint(frame);
        self.app.ui.presented();
    }

    fn exit_requested(&self) -> bool {
        self.app.quit
    }

    fn close_requested(&mut self) -> bool {
        self.app.may_quit()
    }

    fn exiting(&mut self) {
        self.app.stop_jobs();
    }

    fn title(&self) -> Option<&str> {
        Some(self.app.title())
    }

    fn next_frame_in(&self) -> Option<Duration> {
        let wake = self.app.next_wake_ms()?;
        Some(Duration::from_millis(wake.saturating_sub(self.now())))
    }

    fn set_room(&mut self, room: Option<Rect>) {
        self.app.ui.set_room(room);
    }

    fn outside(&self) -> Vec<Rect> {
        self.app.ui.outside()
    }

    fn paint_outside(&mut self, rect: Rect, pen: &mut Pen<'_>) {
        self.app.ui.paint_outside(rect, pen);
    }

    fn set_waker(&mut self, waker: Waker) {
        // One window, so nothing has set it before.
        let _ = tab::WAKE.set(Box::new(move || waker.wake()));
    }

    fn drags_files(&self) -> bool {
        true
    }

    fn take_drag(&mut self) -> Option<Drag> {
        let (files, pixels, size) = self.app.hand_over()?;
        let picture = Some(Picture { pixels, size });
        Some(Drag { files, picture })
    }

    fn still_dragging(&self) -> bool {
        self.app.is_handed_over()
    }

    fn drag_ended(&mut self) {
        self.app.dropped_elsewhere(self.now());
    }

    fn files_over(&mut self, over: &FilesOver<'_>) -> Option<DropAction> {
        let settled = over.settled.map(|action| action == DropAction::Copy);
        let copy = self
            .app
            .held_over(over.files, over.at, settled, self.now())?;
        Some(if copy {
            DropAction::Copy
        } else {
            DropAction::Move
        })
    }

    fn files_left(&mut self) {
        self.app.held_elsewhere(self.now());
    }

    fn files_dropped(&mut self, _: Vec<PathBuf>, at: Point, action: DropAction) {
        self.app.dropped(at, action == DropAction::Copy);
    }
}
