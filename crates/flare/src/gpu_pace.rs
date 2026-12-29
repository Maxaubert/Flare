//! No more frames for a graphics card that does not answer (issue #495, rule 2034). Windows only.
//!
//! When a card hangs, wgpu waits one second for the swap chain and then goes on as if it had a buffer: its Direct3D 12
//! `acquire_texture` drops the answer "timed out" (wgpu-hal 30.0.1 and 30.0.2). So Slint draws and hands over a whole
//! frame that the card never works off, once a second. wgpu keeps what a frame uses until the card is done with it:
//! Flare grew by 1 GB a minute and its window stood still.
//!
//! [`Pace`] counts the frames the card has not finished. Behind by [`MOST_OUT`] for longer than [`PATIENCE`], the next
//! frame waits, off Slint's hands, until the card answers. The UI thread stays free meanwhile: shells are read, keys and
//! saves work, only the picture stands still. A card that works but whose screen does not take frames (the wait itself
//! ran into wgpu's second) gets them with a growing pause.
//!
//! A new size waits too ([`hold_resize`]): wgpu sizes a surface only once the card is done with everything, and it has no
//! time limit there, so one pull at the edge of a still window would hold the UI thread for good. Windows tells the size
//! again when the card answers.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

use i_slint_core::window::{WindowAdapter, WindowInner};
use slint::winit_030::WinitWindowAccessor;

/// Frames the card may be behind. Two are normal: one drawn, one shown.
const MOST_OUT: usize = 2;
/// How long the oldest of them may take. A game that takes the whole card makes frames slow, not this slow.
const PATIENCE: Duration = Duration::from_millis(250);
/// A wait for the swap chain this long is wgpu's own limit of one second.
const NO_BUFFER: Duration = Duration::from_millis(900);
/// The longest pause after such waits: after a screen that slept the picture is at most this late.
const PAUSE_MAX: Duration = Duration::from_secs(2);
/// How often a held window asks again.
const ASK_AGAIN: Duration = Duration::from_millis(50);

thread_local! {
    static PACE: RefCell<Pace> = RefCell::new(Pace::default());
    /// The OS windows (HWND) whose new size was held back.
    static UNSIZED: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    /// The held windows, while a timer runs that lets them ask again.
    static WAITING: RefCell<Vec<Weak<dyn WindowAdapter>>> = const { RefCell::new(Vec::new()) };
}

/// The frames of one device.
#[derive(Default)]
struct Pace {
    /// Which device ([`crate::gpu_recovery`]'s generation): what an older one still owes says nothing about this one.
    generation: u64,
    /// The newest frame the card finished.
    done: Arc<AtomicU64>,
    /// The frames it has not, with the time Flare noted each.
    out: VecDeque<(u64, Instant)>,
    newest: u64,
    /// A frame went to Slint and is not in `out` yet.
    drawn: bool,
    /// When that frame went, until it got its buffer.
    went: Option<Instant>,
    slow_waits: u32,
    pause_until: Option<Instant>,
    held_since: Option<Instant>,
}

impl Pace {
    fn on(generation: u64) -> Pace {
        Pace {
            generation,
            ..Pace::default()
        }
    }

    /// The frame that went to Slint is with the card now: its number, for the card's "done".
    fn note(&mut self, now: Instant) -> Option<u64> {
        if !std::mem::take(&mut self.drawn) {
            return None;
        }
        self.newest += 1;
        self.out.push_back((self.newest, now));
        Some(self.newest)
    }

    fn may_draw(&mut self, now: Instant) -> bool {
        let done = self.done.load(SeqCst);
        self.out.retain(|(n, _)| *n > done);
        let behind = self.out.len() >= MOST_OUT
            && self
                .out
                .front()
                .is_some_and(|(_, t)| now.duration_since(*t) > PATIENCE);
        if behind || self.pause_until.is_some_and(|t| now < t) {
            self.held_since.get_or_insert(now);
            return false;
        }
        self.drawn = true;
        self.went = Some(now);
        true
    }

    /// The frame that may be drawn is not: a new size comes first.
    fn not_drawn(&mut self) {
        self.drawn = false;
        self.went = None;
    }

    /// Slint has the frame's buffer.
    fn got_buffer(&mut self, now: Instant) {
        let Some(went) = self.went.take() else { return };
        if now.duration_since(went) < NO_BUFFER {
            self.slow_waits = 0;
            self.pause_until = None;
        } else {
            self.slow_waits = (self.slow_waits + 1).min(8);
            let pause = Duration::from_millis(250 << self.slow_waits).min(PAUSE_MAX);
            self.pause_until = Some(now + pause);
        }
    }
}

/// Before a frame of `window` on the device of `generation`: true when Slint must not draw it now. The window asks again
/// by itself.
pub fn hold(
    window: &slint::Window,
    generation: u64,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> bool {
    let now = Instant::now();
    let (draw, turned) = PACE.with(|p| {
        let mut p = p.borrow_mut();
        if p.generation != generation {
            *p = Pace::on(generation);
        }
        let was = p.held_since;
        let draw = look(&mut p, now, device, queue);
        if draw {
            p.held_since = None;
        }
        (draw, (was.is_some() == draw).then_some(was))
    });
    match turned {
        Some(Some(since)) => {
            let ms = now.duration_since(since).as_millis() as u64;
            log::info!("the graphics card answers again after {ms} ms");
            crate::diag_ctl::crumb("gpu-stall-end", &[("ms", ms.into())]);
        }
        Some(None) => {
            log::warn!("the graphics card does not answer: no new frame until it does");
            crate::diag_ctl::crumb("gpu-stall", &[]);
        }
        None => {}
    }
    // The size first: Slint would draw at the old one. The frame comes after it.
    let waits = UNSIZED.with(|u| !u.borrow().is_empty());
    let sized = draw && (!waits || (idle(device, Duration::ZERO) && !tell_size(window)));
    if !sized {
        PACE.with(|p| p.borrow_mut().not_drawn());
        ask_again(window);
    }
    !sized
}

/// A new size of `window`, before Slint sees it: true when the card still has work it does not finish, so that Slint must
/// not size the surface now. Windows tells the size again before the window's next frame.
pub fn hold_resize(window: &slint::Window, device: &wgpu::Device) -> bool {
    let held = PACE.with(|p| p.borrow().held_since.is_some());
    // wgpu waits for the same thing a moment later, so on a card that works this costs nothing.
    if idle(device, if held { Duration::ZERO } else { PATIENCE }) {
        return false;
    }
    let Some(hwnd) = crate::gpu_recovery::handle_of(window) else {
        return false;
    };
    log::info!("the graphics card does not answer: a window's new size waits");
    UNSIZED.with(|u| {
        let mut u = u.borrow_mut();
        if !u.contains(&hwnd) {
            u.push(hwnd);
        }
    });
    ask_again(window);
    true
}

/// Whether the card is done with everything it was given, within `limit`.
fn idle(device: &wgpu::Device, limit: Duration) -> bool {
    let all = wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(limit),
    };
    // Any other error is a device that is gone: `gpu_recovery` has that.
    !matches!(device.poll(all), Err(wgpu::PollError::Timeout))
}

/// Has Windows tell a window the size that was held back. False when there was none.
fn tell_size(window: &slint::Window) -> bool {
    let Some(hwnd) = crate::gpu_recovery::handle_of(window) else {
        return false;
    };
    let mine = UNSIZED.with(|u| {
        let mut u = u.borrow_mut();
        let n = u.len();
        u.retain(|h| *h != hwnd);
        u.len() < n
    });
    mine && flare_win::size_again::post(hwnd)
}

/// [`BeforeRendering`](slint::RenderingState::BeforeRendering) of a window [`hold`] let through.
pub fn before_frame() {
    PACE.with(|p| p.borrow_mut().got_buffer(Instant::now()));
}

/// For the `gpu.state` probe: whether frames are held back, and how many the card has not finished.
pub fn state() -> (bool, usize) {
    PACE.with(|p| {
        let p = p.borrow();
        (p.held_since.is_some(), p.out.len())
    })
}

/// Straight from the OS window: Slint still waits for the frame that was held back, so its own request does nothing.
fn ask_again(window: &slint::Window) {
    let window = Rc::downgrade(&WindowInner::from_pub(window).window_adapter());
    let first = WAITING.with(|w| {
        let mut w = w.borrow_mut();
        let first = w.is_empty();
        if !w.iter().any(|x| Weak::ptr_eq(x, &window)) {
            w.push(window);
        }
        first
    });
    if first {
        slint::Timer::single_shot(ASK_AGAIN, || {
            for a in WAITING.with(|w| std::mem::take(&mut *w.borrow_mut())) {
                if let Some(a) = a.upgrade() {
                    a.window().with_winit_window(|w| w.request_redraw());
                }
            }
        });
    }
}

fn look(p: &mut Pace, now: Instant, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
    if let Some(n) = p.note(now) {
        let done = Arc::clone(&p.done);
        // untimed: it only stores a number
        queue.on_submitted_work_done(move || {
            done.fetch_max(n, SeqCst);
        });
    }
    // Runs the "done" of what the card finished. It never waits.
    if let Err(e) = device.poll(wgpu::PollType::Poll) {
        log::debug!("the GPU device could not be asked: {e}");
    }
    p.may_draw(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Fence,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn frames_go_on_while_the_card_keeps_up() {
        let mut p = Pace::on(1);
        let mut now = Instant::now();
        for _ in 0..100 {
            assert!(p.may_draw(now));
            p.got_buffer(now + ms(5));
            now += ms(16);
            let n = p.note(now).unwrap();
            // Always one frame behind.
            p.done.store(n - 1, SeqCst);
        }
        assert!(p.out.len() <= 2);
    }

    #[test]
    fn a_card_that_falls_behind_gets_nothing_until_it_answers() {
        let mut p = Pace::on(1);
        let t = Instant::now();
        let mut went = 0;
        for i in 0..2_000u64 {
            let now = t + ms(16 * i);
            p.note(now);
            went += u32::from(p.may_draw(now));
        }
        // Those of the first quarter of a second, and no more in half a minute.
        assert!(went <= 18, "{went} frames");
        let out = p.out.len();
        assert!(!p.may_draw(t + ms(40_000)));
        assert_eq!(p.out.len(), out);
        // One of them done is not enough while the rest is as old; all of them is.
        p.done.store(1, SeqCst);
        assert!(!p.may_draw(t + ms(40_100)));
        p.done.store(p.newest, SeqCst);
        assert!(p.may_draw(t + ms(40_200)));
    }

    /// The card is done with every frame, but the screen takes none: each wait for a buffer runs into wgpu's second.
    #[test]
    fn a_screen_that_takes_no_frame_is_asked_with_a_growing_pause() {
        let mut p = Pace::on(1);
        let mut now = Instant::now();
        let mut pauses = Vec::new();
        for _ in 0..5 {
            assert!(p.may_draw(now));
            now += ms(1_000);
            p.got_buffer(now);
            let from = now;
            while !p.may_draw(now) {
                now += ms(50);
            }
            pauses.push(now.duration_since(from).as_millis());
            p.done.store(u64::MAX, SeqCst);
        }
        assert_eq!(pauses, [500, 1000, 2000, 2000, 2000]);
        // One buffer in time ends it.
        p.got_buffer(now + ms(8));
        assert!(p.may_draw(now + ms(16)));
    }

    /// A real device whose queue stands still, as behind a hung card: a fence nobody signals. The frames each upload a
    /// picture, which wgpu keeps until the card is done with it.
    #[test]
    fn a_real_queue_that_stands_still_gets_no_more_frames() {
        let plan = crate::backend::AlphaPlan::NONE;
        let Ok(gpu) = crate::backend::build_prepared_on(plan, false) else {
            eprintln!("skipping: no adapter");
            return;
        };
        let raw: ID3D12CommandQueue = {
            // SAFETY: only the raw queue is copied (a COM reference) while the guard lives.
            let hal = unsafe { gpu.queue.as_hal::<wgpu::hal::api::Dx12>() }.unwrap();
            hal.as_raw().clone()
        };
        // SAFETY: plain calls on a live device and queue of this test.
        let fence: ID3D12Fence = unsafe {
            let hal = gpu.device.as_hal::<wgpu::hal::api::Dx12>().unwrap();
            hal.raw_device().CreateFence(0, D3D12_FENCE_FLAG_NONE)
        }
        .unwrap();
        let picture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 1024,
                height: 1024,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bytes = vec![7u8; 1024 * 1024 * 4];
        let frame = || {
            gpu.queue.write_texture(
                picture.as_image_copy(),
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(1024 * 4),
                    rows_per_image: None,
                },
                picture.size(),
            );
            gpu.queue.submit([]);
        };
        let mut p = Pace::on(1);
        let run = |p: &mut Pace, length: Duration| {
            let (t, mut went) = (Instant::now(), 0);
            while t.elapsed() < length {
                if look(p, Instant::now(), &gpu.device, &gpu.queue) {
                    frame();
                    went += 1;
                }
                std::thread::sleep(ms(16)); // sync-ok: a test at a screen's pace
            }
            went
        };
        assert!(run(&mut p, ms(1_000)) > 3, "a card that works gets frames");
        // SAFETY: as above.
        unsafe { raw.Wait(&fence, 1) }.unwrap();
        // Frames from before the wait may still finish, slowly on a PC that draws on its processor.
        let t = Instant::now();
        // They can also pause for most of a second there, so it stands still only after two seconds with no frame.
        let mut last = run(&mut p, ms(2_000));
        while last > 0 && t.elapsed() < ms(30_000) {
            last = run(&mut p, ms(2_000));
        }
        assert_eq!(last, 0, "the queue stands still");
        // A new size would wait for this queue without end; the look at it has one.
        let t = Instant::now();
        assert!(!idle(&gpu.device, ms(100)));
        assert!(t.elapsed() < ms(2_000));
        // SAFETY: as above.
        unsafe { fence.Signal(1) }.unwrap();
        // A PC with no graphics card draws on its processor and may need some time for what waited.
        let t = Instant::now();
        let mut went = 0;
        while went <= 10 && t.elapsed() < ms(30_000) {
            went += run(&mut p, ms(200));
        }
        assert!(went > 10, "and it goes on by itself: {went}");
        assert!(idle(&gpu.device, ms(5_000)));
    }
}
