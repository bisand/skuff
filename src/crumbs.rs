//! The way to the folder being looked at, a step at a time, each one a button.

use denise::{ElementState, InputEvent, Pen, Point, Radius, Rect, Role};
use denise_ui::widget::{Event, EventCtx, Handled, PaintCtx, VisualState, Widget};
use denise_ui::{TextEngine, TextStyle};

use crate::icons;

pub struct Crumbs<M> {
    steps: Vec<String>,
    /// Said with the step pressed, or with `None` for the space beside them.
    message: fn(Option<usize>) -> M,
    hovered: Option<usize>,
    style: TextStyle,
}

impl<M> Crumbs<M> {
    pub fn new(message: fn(Option<usize>) -> M) -> Self {
        Self {
            steps: Vec::new(),
            message,
            hovered: None,
            style: TextStyle::built_in(16),
        }
    }

    /// The step that is under the pointer.
    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    pub fn set_style(&mut self, style: TextStyle) {
        self.style = style;
    }

    pub fn set_steps(&mut self, steps: Vec<String>) {
        self.steps = steps;
        self.hovered = None;
    }

    /// Where each step goes, the last first. Where there is not room for all
    /// of them it is the first that are left out, and the last is always there.
    fn places(&self, engine: &mut TextEngine, bounds: Rect) -> Vec<(usize, Rect)> {
        let em = i32::from(self.style.size_px);
        let (pad, between) = (em / 2, em);
        let room = bounds.width - pad;
        let mut kept = Vec::new();
        let mut taken = 0;
        for (i, step) in self.steps.iter().enumerate().rev() {
            let width = engine.measure_line(self.style, step) + pad * 2;
            let gap = if kept.is_empty() { 0 } else { between };
            if taken + gap + width > room && !kept.is_empty() {
                break;
            }
            taken += gap + width;
            kept.push((i, width.min(room.max(0))));
        }
        let mut x = bounds.x + pad / 2 + taken.min(room);
        let place = |(i, width): (usize, i32)| {
            x -= width;
            let at = Rect::new(x, bounds.y + pad / 4, width, bounds.height - pad / 2);
            x -= between;
            (i, at)
        };
        kept.into_iter().map(place).collect()
    }

    fn step_at(&self, engine: &mut TextEngine, bounds: Rect, at: Point) -> Option<usize> {
        let places = self.places(engine, bounds);
        places.iter().find(|(_, r)| r.contains(at)).map(|p| p.0)
    }
}

impl<M: 'static> Widget<M> for Crumbs<M> {
    fn paint(&self, ctx: &mut PaintCtx<'_>, canvas: &mut Pen<'_>) {
        let (surface, content) = ctx.theme.pair(Role::Base200);
        let radius = ctx.theme.radius(Radius::Field);
        canvas.fill_rounded_rect(ctx.bounds, radius, surface);
        let mut canvas = canvas.with_clip(ctx.bounds);
        let em = i32::from(self.style.size_px);
        let hovered = self
            .hovered
            .filter(|_| ctx.state.contains(VisualState::HOVERED));
        let line = ctx.text.measure(self.style, "Mg").height as i32;
        for (i, at) in self.places(ctx.text, ctx.bounds) {
            if hovered == Some(i) {
                canvas.fill_rounded_rect(at, radius, surface.mix(content, 32));
            }
            let start = Point::new(at.x + em / 2, at.y + (at.height - line) / 2);
            ctx.text.draw(
                &mut canvas.with_clip(at),
                self.style,
                start,
                &self.steps[i],
                content,
            );
            if i > 0 {
                let side = em * 5 / 8;
                let x = at.x - em + (em - side) / 2;
                let arrow = Rect::new(x, at.y + (at.height - side) / 2, side, side);
                canvas.draw_icon(&icons::FORWARD, arrow, content.mix(surface, 110), surface);
            }
        }
    }

    fn on_event(&mut self, event: &Event<'_>, ctx: &mut EventCtx<'_, M>) -> Handled {
        match event {
            Event::Input(InputEvent::PointerMoved { position }) => {
                let step = self.step_at(ctx.text, ctx.bounds, *position);
                if step == self.hovered {
                    return Handled::No;
                }
                self.hovered = step;
                Handled::Yes
            }
            Event::Input(
                InputEvent::PointerButton {
                    state: ElementState::Up,
                    position,
                    ..
                }
                | InputEvent::TouchUp {
                    position,
                    cancelled: false,
                    ..
                },
            ) if ctx.bounds.contains(*position) => {
                let step = self.step_at(ctx.text, ctx.bounds, *position);
                ctx.emit((self.message)(step));
                Handled::Yes
            }
            _ => Handled::No,
        }
    }

    fn accepts_pointer(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_step_is_always_there_and_the_first_go_when_it_is_narrow() {
        let mut crumbs = Crumbs::new(|_| ());
        crumbs.set_steps(["Home", "pictures", "summer"].map(Into::into).into());
        let mut engine = TextEngine::new();
        let mut shown = |width| {
            let bounds = Rect::new(10, 0, width, 32);
            let places = crumbs.places(&mut engine, bounds);
            for (_, at) in &places {
                assert!(at.x >= bounds.x && at.right() <= bounds.right(), "{at:?}");
            }
            let mut steps: Vec<usize> = places.iter().map(|p| p.0).collect();
            steps.reverse();
            steps
        };
        assert_eq!(shown(600), [0, 1, 2]);
        assert_eq!(shown(260), [1, 2]);
        assert_eq!(shown(100), [2]);
        assert_eq!(shown(20), [2]);
    }
}
