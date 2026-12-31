//! In a window, on any desktop.

use std::time::{Duration, Instant};

use denise::{DamageTracker, Frame, InputEvent, Rect, Size};
use denise_winit::{DeniseApp, Waker, WindowConfig, run_with};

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
        let wake = self.app.ui.next_wake_ms()?;
        Some(Duration::from_millis(wake.saturating_sub(self.now())))
    }

    fn set_waker(&mut self, waker: Waker) {
        // One window, so nothing has set it before.
        let _ = tab::WAKE.set(Box::new(move || waker.wake()));
    }
}
