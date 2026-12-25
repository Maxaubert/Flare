//! The second shell's grid on the screen: a grid host of its own, made when the first drawer opens and dropped once no
//! tab has a second shell. Before each frame it takes over the tab grid's look, face, zoom, caret setting, focus, painter
//! and GPU device (`GridHost::wear`), so the two always draw alike and a change has one owner. While no drawer shows it
//! paints nothing and runs no timer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use flare_render::glyph::GlyphSource;
use flare_render::stats::{FrameTrace, TracePhase};
use flare_term::handle::TermHandle;
use slint::ComponentHandle;

use crate::AppWindow;
use crate::host::{GridHost, GridPainter, SampleSource};
use crate::ime::CaretFollower;
use crate::live::LiveSource;
use crate::shell_drawer::DrawerView;
use crate::window::{arm_blink, caret_hollow, place_drawer_ime, second_shell_seen};

/// Makes the face the second grid draws with.
pub type MakeGlyphs = Box<dyn Fn() -> Box<dyn GlyphSource>>;

pub struct DrawerPaint {
    view: Rc<DrawerView>,
    /// The tab's own grid, only ever read.
    main: Rc<RefCell<GridHost>>,
    make_glyphs: MakeGlyphs,
    host: RefCell<Option<Rc<RefCell<GridHost>>>>,
    /// The shell the grid shows now; None while no drawer is on the screen.
    shown: RefCell<Option<Arc<TermHandle>>>,
    /// Its corner in the window (css px) and its columns and rows, as the input method was told last.
    placed: Cell<((f32, f32), (usize, usize))>,
    /// The caret's tick (rule 1233).
    blink: Rc<slint::Timer>,
}

impl DrawerPaint {
    pub fn new(view: Rc<DrawerView>, main: Rc<RefCell<GridHost>>, make_glyphs: MakeGlyphs) -> Self {
        Self {
            view,
            main,
            make_glyphs,
            host: RefCell::default(),
            shown: RefCell::default(),
            placed: Cell::default(),
            blink: Rc::default(),
        }
    }

    /// Whether the drawer on the screen needs a frame. The software path asks: it has no rendering notifier.
    pub fn is_due(&self, app: &AppWindow) -> bool {
        self.ready(app).is_some_and(|h| h.borrow().is_dirty())
    }

    /// Paints the drawer when something in it changed. True when the window has a new picture.
    pub fn draw(&self, app: &AppWindow) -> bool {
        self.draw_with(app, GridHost::render)
    }

    /// `draw` with the picture made by `render`: a headless scene takes plain pixels, as for the tab's own grid.
    pub fn draw_with(
        &self,
        app: &AppWindow,
        render: impl FnOnce(&mut GridHost) -> Option<slint::Image>,
    ) -> bool {
        let Some(host) = self.ready(app) else {
            return false;
        };
        if !host.borrow().is_dirty() {
            // The window grew or its edge moves: the same picture at another place.
            if self.placed.get().0 != corner(app) {
                self.place(app, &host.borrow());
            }
            return false;
        }
        let image = render(&mut host.borrow_mut());
        arm_blink(&host, &self.blink, &app.as_weak());
        let Some(image) = image else { return false };
        FrameTrace::global().time(TracePhase::SetImage, || app.set_drawer_image(image));
        self.place(app, &host.borrow());
        true
    }

    /// After a drawn grid, as the tab's own: its scrollbar, and the input method while it has the keyboard.
    fn place(&self, app: &AppWindow, host: &GridHost) {
        let Some(shell) = self.shown.borrow().clone() else {
            return;
        };
        crate::scrollbar::place_drawer(app, Some(&shell));
        let now = (corner(app), host.dims());
        let resized = self.placed.replace(now).1 != now.1;
        if self.view.keys.get() {
            place_drawer_ime(app, &shell, &self.view.caret, host, resized);
        }
    }

    /// The GPU device goes away: nothing here may hold on to it. The next frame takes the tab grid's new one.
    pub fn detach(&self) {
        if let Some(host) = &*self.host.borrow() {
            let mut h = host.borrow_mut();
            h.detach_gpu();
            // The window lets go of the picture too, so it needs one again.
            h.mark_dirty();
        }
    }

    /// Adds what the second grid holds to a memory breakdown.
    pub fn fill_breakdown(&self, b: &mut crate::memory::Breakdown) {
        if let Some(host) = &*self.host.borrow()
            && let Ok(h) = host.try_borrow()
        {
            h.fill_breakdown(b);
        }
    }

    /// The second grid, ready for a frame of the drawer on the screen: its shell, its size and all it takes over from the
    /// tab's grid. None while no drawer shows; then the last picture and the shell are let go of, once.
    fn ready(&self, app: &AppWindow) -> Option<Rc<RefCell<GridHost>>> {
        let size = (
            u32::try_from(app.get_drawer_phys_width()).unwrap_or(0),
            u32::try_from(app.get_drawer_phys_height()).unwrap_or(0),
        );
        let front = self.view.front.borrow().clone();
        let Some(front) = front.filter(|_| second_shell_seen(app)) else {
            self.put_away(app);
            return None;
        };
        let host = Rc::clone(self.host.borrow_mut().get_or_insert_with(|| {
            let glyphs = (self.make_glyphs)();
            Rc::new(RefCell::new(GridHost::new(glyphs, GridPainter::Cpu)))
        }));
        {
            let mut h = host.borrow_mut();
            h.wear(&self.main.borrow());
            h.set_hollow_cursor(caret_hollow(app, true));
            h.resize(size.0, size.1, app.get_scale());
            let mut shown = self.shown.borrow_mut();
            if shown.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &front)) {
                let shell = Arc::clone(&front);
                let source = match &*self.view.inputs.borrow() {
                    Some(inputs) => LiveSource::with_inputs(shell, Rc::clone(inputs)),
                    None => LiveSource::new(shell),
                };
                h.set_source(Box::new(source.fitted()));
                *shown = Some(front);
                *self.view.caret.borrow_mut() = CaretFollower::new();
            }
            if self.view.dirty.take() {
                h.mark_dirty();
            }
            // A key lights the caret at once, even when nothing echoes (rule 1233).
            if self.view.lit.take() {
                h.caret_activity(Instant::now());
            }
        }
        Some(host)
    }

    fn put_away(&self, app: &AppWindow) {
        if self.shown.take().is_some() {
            self.blink.stop();
            app.set_drawer_image(slint::Image::default());
            crate::scrollbar::place_drawer(app, None);
            if let Some(host) = &*self.host.borrow() {
                host.borrow_mut().set_source(Box::new(SampleSource::new()));
            }
        }
        if !self.view.any.get() {
            self.host.take();
        }
    }
}

/// The drawer's grid in the window, css px.
fn corner(app: &AppWindow) -> (f32, f32) {
    (app.get_drawer_left(), app.get_drawer_top())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appctl::AppCtl;
    use crate::shell_drawer::MAIN_MIN;
    use crate::ui_harness::{Frame, Harness};
    use crate::window::sync_caret_shape;
    use flare_render::color::{Palette, Rgba};
    use flare_render::glyph::FakeGlyphs;
    use flare_render::gpu::headless_device;
    use flare_render::grid::CaretShape;
    use flare_render::metrics::grid_dims;
    use flare_term::fake::{FakeShells, FakeSpawner};
    use flare_term::session::{SessionManager, SessionOptions};
    use std::time::Duration;

    /// The caret's ink in the default palette.
    const CARET: [u8; 3] = [0xbb, 0xbb, 0xbb];

    struct Rig {
        h: Harness<AppWindow>,
        main: Rc<RefCell<GridHost>>,
        /// The tab's own terminal.
        tab: Arc<TermHandle>,
        view: Rc<DrawerView>,
        paint: DrawerPaint,
        /// How many second grids were made.
        made: Rc<Cell<u32>>,
    }

    fn terminal(id: &str) -> Arc<TermHandle> {
        let mgr = SessionManager::new(
            FakeSpawner::new(),
            FakeShells::new(),
            SessionOptions::default(),
        );
        TermHandle::new(id, mgr, 80, 24)
    }

    fn says(t: &TermHandle, text: &str) {
        t.with_emu(|e| {
            e.feed(text.as_bytes());
        });
    }

    /// A window with a tab's terminal in front, painted once, and no drawer.
    fn rig(scale: f32, painter: GridPainter) -> Rig {
        let h = Harness::new(scale, 1000, 640, || {
            AppWindow::new().expect("the window builds")
        });
        AppCtl::push_panel_limits(&h.comp);
        AppCtl::push_drawer_limits(&h.comp);
        h.comp.set_has_tabs(true);
        h.comp.set_layout_vertical(true);
        h.comp.set_front_kind(0);
        h.advance(0);
        let main = Rc::new(RefCell::new(GridHost::new(
            Box::new(FakeGlyphs::new(8, 16)),
            painter,
        )));
        let tab = terminal("t");
        main.borrow_mut()
            .set_source(Box::new(LiveSource::new(Arc::clone(&tab))));
        let view: Rc<DrawerView> = Rc::default();
        let made: Rc<Cell<u32>> = Rc::default();
        let count = Rc::clone(&made);
        let paint = DrawerPaint::new(
            Rc::clone(&view),
            Rc::clone(&main),
            Box::new(move || {
                count.set(count.get() + 1);
                Box::new(FakeGlyphs::new(8, 16))
            }),
        );
        let r = Rig {
            h,
            main,
            tab,
            view,
            paint,
            made,
        };
        r.frame();
        r
    }

    impl Rig {
        /// One frame as the window makes it. Whether each of the two grids was painted.
        fn frame(&self) -> (bool, bool) {
            let app = &self.h.comp;
            self.main.borrow_mut().resize(
                app.get_grid_phys_width() as u32,
                app.get_grid_phys_height() as u32,
                app.get_scale(),
            );
            sync_caret_shape(app, &self.main);
            let second = self.paint.draw(app);
            let first = self.main.borrow().is_dirty();
            if first {
                let image = self.main.borrow_mut().render().expect("a picture");
                app.set_grid_image(image);
            }
            (first, second)
        }

        /// As the controller tells the window: `t`'s drawer is open.
        fn open(&self, t: &Arc<TermHandle>, keys: bool) {
            *self.view.front.borrow_mut() = Some(Arc::clone(t));
            self.view.any.set(true);
            self.keys(keys);
            self.h.comp.set_drawer_open(true);
            self.h.advance(0);
        }

        /// No drawer shows. `any`: a tab still has a second shell.
        fn hide(&self, any: bool) {
            *self.view.front.borrow_mut() = None;
            self.view.any.set(any);
            self.keys(false);
            self.h.comp.set_drawer_open(false);
            self.h.advance(0);
        }

        fn keys(&self, on: bool) {
            self.view.keys.set(on);
            self.h.comp.set_drawer_keys(on);
        }

        /// The page has no room for the drawer, or has it again.
        fn low_page(&self, on: bool) {
            let keeps = if on { 5000.0 } else { MAIN_MIN };
            self.h.comp.set_drawer_main_min(keeps);
            self.h.advance(0);
            assert_eq!(second_shell_seen(&self.h.comp), !on);
        }

        fn second(&self) -> Rc<RefCell<GridHost>> {
            Rc::clone(self.paint.host.borrow().as_ref().expect("a second grid"))
        }

        /// How many pixels of the two pictures (the tab's, the drawer's) are caret ink.
        fn caret_ink(&self) -> (usize, usize) {
            let count = |image: slint::Image| {
                // None while the window has no picture.
                let Some(rgb) = image.to_rgb8() else { return 0 };
                rgb.as_bytes()
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter(|p| **p == CARET)
                    .count()
            };
            (
                count(self.h.comp.get_grid_image()),
                count(self.h.comp.get_drawer_image()),
            )
        }

        fn fits(&self) -> (usize, usize) {
            grid_dims(
                self.h.comp.get_drawer_phys_width() as u32,
                self.h.comp.get_drawer_phys_height() as u32,
                &self.main.borrow().metrics(),
            )
        }
    }

    #[test]
    fn the_second_shells_text_is_drawn_in_the_drawer_and_only_there() {
        for scale in [1.0f32, 1.5, 2.25] {
            let r = rig(scale, GridPainter::Cpu);
            let t = terminal("t+shell");
            r.open(&t, false);
            assert_eq!(r.frame(), (true, true), "scale {scale}");
            assert_eq!(t.size(), r.fits(), "scale {scale}: it fits its grid");
            let before = r.h.render();
            says(&t, "\x1b[48;2;200;30;60m          ");
            assert!(r.paint.is_due(&r.h.comp));
            assert_eq!(r.frame(), (false, true), "scale {scale}: the drawer alone");
            assert_eq!(r.frame(), (false, false), "scale {scale}: and once");
            let after = r.h.render();
            let c = &r.h.comp;
            let px = |css: f32| (css * scale).round() as u32;
            let at = (
                px(c.get_drawer_left()) + px(4.0) + 2,
                px(c.get_drawer_top()) + px(4.0) + 2,
            );
            assert!(
                Frame::near(after.px(at.0, at.1), [200, 30, 60, 255], 2),
                "scale {scale}: {:?}",
                after.px(at.0, at.1)
            );
            let above = (px(c.get_drawer_edge_y()) * after.w * 4) as usize;
            assert!(
                before.rgba[..above] == after.rgba[..above],
                "scale {scale}: a pixel above the drawer changed"
            );
            // Output of the tab's own terminal leaves the drawer alone.
            says(&r.tab, "hello");
            assert!(!r.paint.is_due(c));
            assert_eq!(r.frame(), (true, false), "scale {scale}: the tab alone");
        }
    }

    #[test]
    fn it_takes_over_the_tab_grids_look_face_size_and_caret() {
        let r = rig(1.0, GridPainter::Cpu);
        // One change before the second grid is made, one after.
        r.main.borrow_mut().set_font(&["One"], 20.0);
        let t = terminal("t+shell");
        r.open(&t, false);
        r.frame();
        assert_eq!(r.second().borrow().metrics(), r.main.borrow().metrics());
        let zoomed = t.size();
        assert_eq!(zoomed, r.fits());
        {
            let mut m = r.main.borrow_mut();
            m.set_font(&["Two"], 30.0);
            m.set_caret(CaretShape::Bar, false);
            m.set_look(Palette {
                bg: Rgba::rgb(10, 60, 90),
                ..Palette::pt_default()
            });
        }
        assert!(r.paint.is_due(&r.h.comp));
        assert_eq!(r.frame(), (true, true));
        let second = r.second();
        assert_eq!(second.borrow().metrics(), r.main.borrow().metrics());
        assert_eq!(second.borrow().caret_setting(), (CaretShape::Bar, false));
        assert_eq!(t.size(), r.fits());
        assert!(t.size().0 < zoomed.0, "larger cells, fewer columns");
        let rgb = r.h.comp.get_drawer_image().to_rgb8().expect("opaque");
        let last = rgb.as_bytes().as_chunks::<3>().0.last().copied();
        assert_eq!(last, Some([10, 60, 90]), "its ground");
        assert_eq!(r.frame(), (false, false), "nothing changed since");
    }

    #[test]
    fn one_caret_is_solid_and_it_is_the_one_with_the_keyboard() {
        let r = rig(1.0, GridPainter::Cpu);
        let (tab_solid, _) = r.caret_ink();
        let t = terminal("t+shell");
        r.open(&t, true);
        r.frame();
        let (tab_hollow, solid) = r.caret_ink();
        assert_eq!(solid, tab_solid, "the drawer's is the block");
        assert!(tab_hollow > 0 && tab_hollow < tab_solid, "an outline");
        r.keys(false);
        assert_eq!(r.frame(), (true, true));
        assert_eq!(r.caret_ink(), (tab_solid, tab_hollow));
        // A field or a menu has the keyboard: neither.
        r.keys(true);
        r.h.comp.set_menu_open(true);
        r.frame();
        assert_eq!(r.caret_ink(), (tab_hollow, tab_hollow));
        r.h.comp.set_menu_open(false);
        // The page is too low for the drawer that has the keys: nobody is typed in.
        r.low_page(true);
        r.frame();
        assert_eq!(r.caret_ink().0, tab_hollow);
        r.low_page(false);
        r.frame();
        assert_eq!(r.caret_ink(), (tab_hollow, tab_solid));
        // The drawer goes: the tab's caret is solid again.
        r.hide(true);
        r.frame();
        assert_eq!(r.caret_ink().0, tab_solid);
    }

    #[test]
    fn a_drawer_out_of_sight_paints_nothing_and_ticks_nothing() {
        let r = rig(1.0, GridPainter::Cpu);
        assert_eq!(r.made.get(), 0, "none before the first open");
        let t = terminal("t+shell");
        r.main.borrow_mut().set_window_focus(true, Instant::now());
        r.open(&t, true);
        r.frame();
        // A known tick, whatever this machine's own is.
        r.second()
            .borrow_mut()
            .set_clock(Instant::now, Duration::from_millis(530));
        says(&t, "$ ");
        assert!(r.frame().1);
        assert!(r.paint.blink.running(), "its caret ticks");
        r.keys(false);
        r.frame();
        assert!(!r.paint.blink.running(), "a hollow caret does not");
        r.keys(true);
        r.frame();
        assert!(r.paint.blink.running());

        r.hide(true);
        assert!(!r.frame().1);
        assert!(!r.paint.blink.running());
        assert_eq!(r.h.comp.get_drawer_image().size().width, 0);
        says(&t, "more");
        assert!(!r.paint.is_due(&r.h.comp));
        assert!(!r.frame().1);
        // Shown again: the same grid, painted at once.
        r.open(&t, true);
        assert!(r.frame().1);
        assert_eq!(r.made.get(), 1);
        // The last second shell ended: neither the grid nor the shell is held.
        r.hide(false);
        r.frame();
        assert!(r.paint.host.borrow().is_none());
        let gone = Arc::downgrade(&t);
        drop(t);
        assert!(gone.upgrade().is_none());
    }

    #[test]
    fn the_input_method_and_a_scrollbar_go_to_the_second_shell_with_the_keys() {
        use crate::ime::{ImeArea, ime_area, last_area, record_area};
        for scale in [1.0f32, 1.5] {
            let r = rig(scale, GridPainter::Cpu);
            let t = terminal("t+shell");
            r.open(&t, true);
            r.frame();
            let c = &r.h.comp;
            assert!(!c.get_drawer_scroll_on(), "no history yet");
            for _ in 0..200 {
                says(&t, "line\r\n");
            }
            says(&t, "$ ");
            r.frame();
            assert!(c.get_drawer_scroll_on());
            let origin = (
                (c.get_drawer_left() * scale).round() as i32,
                (c.get_drawer_top() * scale).round() as i32,
            );
            let (line, col) = t.with_emu_quiet(|e| e.cursor());
            let cell = ime_area(line as usize, col, &r.main.borrow().metrics(), origin);
            assert_eq!(last_area(), Some(cell), "scale {scale}");
            // Without the keys it leaves the input method alone.
            r.keys(false);
            let elsewhere = ImeArea {
                x: 1,
                y: 2,
                w: 3,
                h: 4,
            };
            record_area(elsewhere);
            says(&t, "more");
            assert!(r.frame().1);
            assert_eq!(last_area(), Some(elsewhere));
            r.hide(true);
            r.frame();
            assert!(!c.get_drawer_scroll_on());
        }
    }

    /// One element for the two terminals: a screen reader gets the one with the keyboard. (The Mac's element is told in
    /// the same place, `place_caret`.)
    #[cfg(windows)]
    #[test]
    fn a_screen_reader_is_given_the_terminal_with_the_keyboard() {
        use crate::uia_glue::shown_id;
        use crate::window::{FrontCell, place_ime};
        let r = rig(1.0, GridPainter::Cpu);
        let front: FrontCell = Rc::new(RefCell::new(Some(Arc::clone(&r.tab))));
        let (caret, dims) = (RefCell::new(CaretFollower::new()), Cell::new((0, 0)));
        let app = &r.h.comp;
        // A frame in the window's own order.
        let frame = || {
            crate::uia_glue::keys(app, &front);
            if r.frame().0 {
                let ime_here = !r.view.keys.get();
                place_ime(app, &front, &caret, &r.main.borrow(), &dims, ime_here);
            }
            shown_id()
        };
        let is = |id: &str| Some(id.to_string());
        r.main.borrow_mut().mark_dirty();
        assert_eq!(frame(), is("t"));
        let t = terminal("t+shell");
        r.open(&t, true);
        assert_eq!(frame(), is("t+shell"));
        says(&r.tab, "the agent works on");
        assert_eq!(frame(), is("t+shell"), "output does not take it");
        r.keys(false);
        assert_eq!(frame(), is("t"));
        says(&t, "so does a build");
        assert_eq!(frame(), is("t"));
        r.keys(true);
        assert_eq!(frame(), is("t+shell"));
        r.low_page(true);
        assert_eq!(frame(), None, "out of sight with the keys");
        r.low_page(false);
        assert_eq!(frame(), is("t+shell"));
        r.low_page(true);
        r.keys(false);
        assert_eq!(frame(), is("t"));
        r.low_page(false);
        r.keys(true);
        assert_eq!(frame(), is("t+shell"));
        r.hide(true);
        assert_eq!(frame(), is("t"), "the drawer closed");
    }

    #[test]
    fn a_mark_or_a_typed_key_gets_a_frame_although_the_shell_said_nothing() {
        let r = rig(1.0, GridPainter::Cpu);
        let t = terminal("t+shell");
        r.main.borrow_mut().set_window_focus(true, Instant::now());
        r.open(&t, true);
        r.frame();
        r.view.dirty.set(true);
        assert!(r.paint.is_due(&r.h.comp));
        assert_eq!(r.frame(), (false, true));
        assert_eq!(r.frame(), (false, false));
        // The caret has gone dark; a key lights it.
        let now = Rc::new(Cell::new(Instant::now()));
        let clock = Rc::clone(&now);
        let second = r.second();
        second
            .borrow_mut()
            .set_clock(move || clock.get(), Duration::from_millis(530));
        says(&t, "$ ");
        r.frame();
        now.set(now.get() + Duration::from_millis(600));
        assert!(second.borrow_mut().blink_tick(now.get()));
        assert!(r.frame().1, "drawn dark");
        assert!(!r.frame().1);
        r.view.lit.set(true);
        assert!(r.frame().1);
        assert!(!r.frame().1, "once");
    }

    #[test]
    fn a_shell_that_already_fits_is_not_sized_again() {
        let r = rig(1.0, GridPainter::Cpu);
        let t = terminal("t+shell");
        r.open(&t, true);
        r.frame();
        t.drain_events();
        r.hide(true);
        r.frame();
        r.open(&t, true);
        assert!(r.frame().1);
        let resized = t
            .drain_events()
            .iter()
            .any(|e| matches!(e, flare_term::emulator::TermEvent::Resized));
        assert!(!resized);
    }

    #[test]
    fn a_lost_gpu_is_let_go_of_and_the_new_one_taken() {
        let (Ok(one), Ok(two)) = (headless_device(), headless_device()) else {
            eprintln!("skipping: no wgpu adapter");
            return;
        };
        let r = rig(1.0, GridPainter::Gpu);
        r.main.borrow_mut().attach_gpu(&one.0, &one.1);
        let t = terminal("t+shell");
        r.open(&t, true);
        r.frame();
        let second = r.second();
        assert_eq!(second.borrow().painter(), GridPainter::Gpu);
        // The loss, as the window's teardown does it.
        r.h.comp.set_drawer_image(slint::Image::default());
        r.main.borrow_mut().detach_gpu();
        r.paint.detach();
        assert_eq!(second.borrow().painter(), GridPainter::Cpu);
        assert!(r.frame().1, "a picture without the GPU");
        assert_eq!(second.borrow().painter(), GridPainter::Cpu);
        r.main.borrow_mut().attach_gpu(&two.0, &two.1);
        assert!(r.frame().1);
        assert_eq!(second.borrow().painter(), GridPainter::Gpu);
        assert!(!r.frame().1, "attached once");
        // The painter switch is one for both.
        r.main.borrow_mut().toggle_painter();
        assert!(r.frame().1);
        assert_eq!(second.borrow().painter(), GridPainter::Cpu);
    }
}
