//! On the screen itself, on a Linux machine with no desktop running.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use denise::{BufferAge, Frame, InputEvent, InputSource, Rect, Surface};
use denise_drm::{DrmSurface, SurfaceConfig};
use denise_evdev::{Console, InputBackend};
use denise_fbdev::FbdevSurface;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::Start;
use crate::app::App;

type Error = Box<dyn std::error::Error>;

/// How long to wait for a folder before looking whether it has been read.
const READING: Duration = Duration::from_millis(20);
/// How long to wait otherwise. A signal ends a wait early, but one that lands
/// just before it would be missed until the next key.
const IDLE: Duration = Duration::from_secs(1);

pub fn run(start: Start) -> Result<(), Error> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGINT, SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }

    let mut screen = open()?;
    let size = screen.size();
    let mut input = InputBackend::open_all(size)
        .map_err(|e| format!("no keyboard or mouse can be read: {e}\n{WHO}"))?;
    input.set_layout_from_system();
    // Last, once nothing else can fail for want of permission: while it is held
    // the console types nothing and draws nothing, and dropping it gives both
    // back.
    let mut console = Console::open_if_present();
    if let Some(console) = console.as_mut() {
        console.graphics_mode()?;
        console.mute_keyboard()?;
    }

    let mut app = start.build(size, scale(screen.scale_factor(), size.height));
    let mut shadow = vec![0u32; size.width as usize * size.height as usize];
    let mut age = BufferAge::Undefined;
    let mut events: Vec<InputEvent> = Vec::new();
    let started = Instant::now();
    let now = || started.elapsed().as_millis() as u64;
    while !app.quit && !stop.load(Ordering::Relaxed) {
        events.clear();
        input.poll(&mut events);
        app.update(&events, now());
        if app.ui.needs_paint() {
            paint(&mut app, screen.as_mut(), &mut shadow, age)?;
            age = BufferAge::Frames(1);
        }
        let mut wait = if app.is_loading() || app.is_working() {
            READING
        } else {
            IDLE
        };
        if let Some(wake) = app.ui.next_wake_ms() {
            wait = wait.min(Duration::from_millis(wake.saturating_sub(now())));
        }
        input.wait(Some(wait))?;
    }
    app.stop_jobs();
    Ok(())
}

const WHO: &str = "Run it from a text console, as root or in the video and input groups.";

/// The display through DRM/KMS, or the framebuffer where there is none.
fn open() -> Result<Box<dyn Surface>, Error> {
    let drm = match DrmSurface::open(SurfaceConfig::default()) {
        Ok(screen) => return Ok(Box::new(screen)),
        Err(e) => e,
    };
    match FbdevSurface::open_first() {
        Ok(screen) => Ok(Box::new(screen)),
        Err(fb) => Err(format!("the display cannot be opened: {drm}; {fb}\n{WHO}").into()),
    }
}

/// A screen of very many pixels is a small one seen close, whatever it says.
fn scale(told: f32, height: u32) -> f32 {
    if height >= 1800 { told.max(2.0) } else { told }
}

/// Paints what changed into ordinary memory, then copies the picture over.
///
/// Painting reads back what it blends with, and a display's own memory is very
/// slow to read: 165 ms a frame against 39 on the Atom Alpymist measured.
fn paint(
    app: &mut App,
    screen: &mut dyn Surface,
    shadow: &mut [u32],
    age: BufferAge,
) -> Result<(), Error> {
    let size = screen.size();
    let format = screen.format();
    let mut frame = Frame::new(shadow, size, size.width, format, age).map_err(|e| e.to_string())?;
    app.ui.paint(&mut frame);
    let mut shown = screen.acquire().map_err(|e| e.to_string())?;
    for y in 0..size.height {
        if let (Some(from), Some(to)) = (frame.row(y), shown.row_mut(y)) {
            let width = size.width as usize;
            to[..width].copy_from_slice(&from[..width]);
        }
    }
    drop(shown);
    // All of it, since all of it was copied: the buffer may be an old one.
    screen
        .present(&[Rect::from_size(size)])
        .map_err(|e| e.to_string())?;
    app.ui.presented();
    Ok(())
}
