//! The focused terminal as a UI Automation text element on Windows (issue #70, part 2): the counterpart of
//! `ax_terminal` on macOS. Narrator, Magnifier and other tools read the visible screen, the cursor and the selection
//! through it, with TextPattern and TextPattern2. The text rules are pure in [`crate::uia_text`]; this module is their
//! COM side.
//!
//! AccessKit answers `WM_GETOBJECT` for Slint's controls; the element is one more child of its root
//! (`third_party/accesskit_windows/FLARE-PATCH.md`), made the first time AccessKit asks for it, so not before a tool
//! looks at the window.
//!
//! Threads. The UI thread gives a frame with [`update`]; an equal frame ends at a compare. A tool's calls come on UI
//! Automation's own threads and read only what is shared here: they never send to the UI thread or wait for it. Events
//! are raised on a worker, because raising one may wait for a slow tool.
//!
//! Locks. `Shared::state` is held for a few moves of memory only, and it is the only lock the UI thread waits for.
//! `Shared::kept` is held while the screen is read, so only a tool's thread waits for it. No lock is held while
//! AccessKit, Win32 or UI Automation is called, and no two ranges are locked together.
//!
//! A panic in a COM method ends the process, so none here unwraps, indexes or does unchecked arithmetic.

#![allow(non_upper_case_globals)] // UI Automation's own constant names, in patterns

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use accesskit_windows::{Embedded, last_child_of_root, root_of, set_embedded};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, HWND, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, SAFEARRAY,
};
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_I4, VT_R8, VT_UNKNOWN};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderFragment, IRawElementProviderFragment_Impl, IRawElementProviderFragmentRoot,
    IRawElementProviderSimple, IRawElementProviderSimple_Impl, ITextProvider_Impl, ITextProvider2,
    ITextProvider2_Impl, ITextRangeProvider, ITextRangeProvider_Impl, NavigateDirection,
    NavigateDirection_Parent, NavigateDirection_PreviousSibling, ProviderOptions,
    ProviderOptions_ServerSideProvider, SupportedTextSelection, SupportedTextSelection_Multiple,
    TextPatternRangeEndpoint, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start,
    TextUnit, UIA_AutomationFocusChangedEventId, UIA_ClassNamePropertyId,
    UIA_ControlTypePropertyId, UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION, UIA_EVENT_ID,
    UIA_HasKeyboardFocusPropertyId, UIA_IsContentElementPropertyId, UIA_IsControlElementPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsReadOnlyAttributeId, UIA_LocalizedControlTypePropertyId,
    UIA_NamePropertyId, UIA_PATTERN_ID, UIA_PROPERTY_ID, UIA_TEXTATTRIBUTE_ID,
    UIA_Text_TextSelectionChangedEventId, UIA_TextControlTypeId, UIA_TextPattern2Id,
    UIA_TextPatternId, UiaAppendRuntimeId, UiaClientsAreListening, UiaGetReservedNotSupportedValue,
    UiaPoint, UiaRaiseAutomationEvent, UiaRect,
};
use windows::core::{
    BOOL, BSTR, ComObject, Error, HRESULT, IUnknown, IUnknownImpl, Interface, Ref, Result,
    implement,
};

use crate::uia_text::{
    self, Endpoint, Pos, Rect, Screen, ScreenSource, TextRange, UiaEvent, UiaKey, UiaPlan, Unit,
};

/// The element's name: what a screen reader says for it. The same as on macOS.
pub const NAME: &str = "Terminal";
/// The element's class. Not Windows Terminal's: tools change their behaviour for that name.
pub const CLASS: &str = "FlareTerminal";
const CONTROL_TYPE: &str = "terminal";

/// The element's own part of its runtime id. AccessKit's ids are longer, so the two never match.
const RUNTIME_ID: [i32; 3] = [UiaAppendRuntimeId as i32, 0x466C_6172, 1];

/// How long a copy of the screen is used again: about one frame.
const KEEP: Duration = Duration::from_millis(16);

/// What the terminal in front shows this frame. Pixels are physical, in the window's client area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiaFrame {
    /// The terminal (tab) in front.
    pub source: u64,
    /// It holds the keyboard: the window has the focus and no field, menu or panel takes the keys.
    pub keys: bool,
    /// The cursor's cell, `None` while it is out of view.
    pub caret: Option<Pos>,
    /// The generation of the selection.
    pub selection: u64,
    /// The area of the grid.
    pub grid: Rect,
    pub cell_h: i32,
    /// The x of each column, and the grid's right edge last.
    pub columns: Vec<i32>,
}

thread_local! {
    /// The window of this (UI) thread.
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// The window shows this. `make` gives the reader of the screen and runs only when another terminal came to the front.
/// Call on the UI thread, never with the emulator's lock held.
pub fn update(hwnd: isize, frame: UiaFrame, make: impl FnOnce() -> Arc<dyn ScreenSource>) {
    UI.with_borrow_mut(|slot| {
        if slot.as_ref().is_none_or(|ui| ui.hwnd != hwnd) {
            if let Some(old) = slot.take() {
                set_embedded(handle(old.hwnd), None);
            }
            let ui = Ui::new(hwnd);
            let embedded: Arc<dyn Embedded> = ui.shared.clone();
            set_embedded(handle(hwnd), Some(embedded));
            *slot = Some(ui);
        }
        if let Some(ui) = slot {
            ui.update(frame, make);
        }
    });
}

/// No terminal is in front: the element is gone until the next [`update`].
pub fn clear(hwnd: isize) {
    with_ui(hwnd, Ui::clear);
}

/// The terminal has lost the keyboard, before a frame says so.
pub fn lose_keys(hwnd: isize) {
    with_ui(hwnd, Ui::lose_keys);
}

fn with_ui(hwnd: isize, f: impl FnOnce(&mut Ui)) {
    UI.with_borrow_mut(|slot| {
        if let Some(ui) = slot.as_mut().filter(|ui| ui.hwnd == hwnd) {
            f(ui);
        }
    });
}

/// The UI thread's side of the element.
struct Ui {
    hwnd: isize,
    /// The frame given last, so an equal one is known without a lock.
    frame: Option<Arc<UiaFrame>>,
    plan: UiaPlan,
    shared: Arc<Shared>,
    events: Events,
    /// Whether a tool wants the window's events (tests give their own answer).
    listening: fn(isize) -> bool,
}

impl Ui {
    fn new(hwnd: isize) -> Self {
        let shared = Shared::new(hwnd);
        let raiser = Arc::new(UiaRaiser(Arc::downgrade(&shared)));
        Self::with(shared, tools_listen, raiser)
    }

    fn with(shared: Arc<Shared>, listening: fn(isize) -> bool, raiser: Arc<dyn Raise>) -> Self {
        Self {
            hwnd: shared.hwnd,
            frame: None,
            plan: UiaPlan::default(),
            shared,
            events: Events::new(raiser),
            listening,
        }
    }

    fn update(&mut self, frame: UiaFrame, make: impl FnOnce() -> Arc<dyn ScreenSource>) {
        let last = self.frame.as_deref();
        if last == Some(&frame) {
            return;
        }
        let another = last.is_none_or(|last| last.source != frame.source);
        let frame = Arc::new(frame);
        self.shared.show(frame.clone(), another.then(make));
        if let Some(event) = self.plan.update(frame.keys, key(&frame)) {
            if (self.listening)(self.hwnd) {
                self.events.tell(event);
            } else {
                // Nobody heard it, so the first event a later tool gets is the focus.
                self.plan = UiaPlan::default();
            }
        }
        self.frame = Some(frame);
    }

    /// AccessKit told a tool that the window has the focus. The terminal has it, so it says so again.
    fn focus_told(&mut self) {
        let Some(frame) = self.frame.as_deref().filter(|frame| frame.keys) else {
            return;
        };
        if (self.listening)(self.hwnd) {
            self.plan.update(true, key(frame));
            self.events.tell(UiaEvent::FocusGained);
        }
    }

    fn clear(&mut self) {
        if self.frame.take().is_some() {
            self.plan = UiaPlan::default();
            self.shared.hide();
        }
    }

    fn lose_keys(&mut self) {
        let Some(frame) = self.frame.as_deref().filter(|frame| frame.keys) else {
            return;
        };
        let frame = Arc::new(UiaFrame {
            keys: false,
            ..frame.clone()
        });
        self.plan = UiaPlan::default();
        self.shared.show(frame.clone(), None);
        self.frame = Some(frame);
    }
}

/// What a tool is told of in this frame.
fn key(frame: &UiaFrame) -> UiaKey {
    UiaKey {
        source: frame.source,
        caret: frame.caret,
        selection: frame.selection,
    }
}

/// A tool has looked at this window, and one listens to events now.
fn tools_listen(hwnd: isize) -> bool {
    // SAFETY: a plain query of UI Automation's state.
    root_of(handle(hwnd)).is_some() && unsafe { UiaClientsAreListening() }.as_bool()
}

fn handle(hwnd: isize) -> HWND {
    HWND(hwnd as *mut c_void)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the UI thread and the tools' threads share for one window.
struct Shared {
    me: Weak<Shared>,
    hwnd: isize,
    state: Mutex<State>,
    kept: Mutex<Option<Kept>>,
    /// Made when AccessKit asks for it. It holds this weakly.
    element: OnceLock<ComObject<TerminalElement>>,
}

#[derive(Default)]
struct State {
    /// `None` while no terminal is in front.
    frame: Option<Arc<UiaFrame>>,
    source: Option<Arc<dyn ScreenSource>>,
    /// Counts the changes, so a copy of the screen from before one is not used after it.
    changes: u64,
}

/// A copy of the screen, used again for [`KEEP`].
struct Kept {
    at: Instant,
    changes: u64,
    screen: Arc<Screen>,
}

/// The frame and the screen at one moment. Their sizes may differ for a moment after a resize; the text rules clamp.
struct View {
    frame: Arc<UiaFrame>,
    screen: Arc<Screen>,
}

impl Shared {
    fn new(hwnd: isize) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            hwnd,
            state: Mutex::default(),
            kept: Mutex::default(),
            element: OnceLock::new(),
        })
    }

    fn show(&self, frame: Arc<UiaFrame>, source: Option<Arc<dyn ScreenSource>>) {
        let old = {
            let mut state = lock(&self.state);
            state.frame = Some(frame);
            state.changes = state.changes.wrapping_add(1);
            source.and_then(|source| state.source.replace(source))
        };
        drop(old);
        self.drop_kept();
    }

    fn hide(&self) {
        let old = {
            let mut state = lock(&self.state);
            state.changes = state.changes.wrapping_add(1);
            (state.frame.take(), state.source.take())
        };
        drop(old);
        self.drop_kept();
    }

    /// Frees the old copy, unless a tool is reading now: `changes` keeps that one from being used.
    fn drop_kept(&self) {
        if let Ok(mut kept) = self.kept.try_lock() {
            *kept = None;
        }
    }

    fn frame(&self) -> Option<Arc<UiaFrame>> {
        lock(&self.state).frame.clone()
    }

    /// The frame and the screen for a tool's call at `now`; `None` with no terminal in front, or once it is closed.
    fn look(&self, now: Instant) -> Option<View> {
        // Held over the read, so tools that ask at the same time share one copy.
        let mut kept = lock(&self.kept);
        let (frame, source, changes) = {
            let state = lock(&self.state);
            (state.frame.clone()?, state.source.clone()?, state.changes)
        };
        if let Some(kept) = kept.as_ref()
            && kept.changes == changes
            && now.saturating_duration_since(kept.at) < KEEP
        {
            let screen = kept.screen.clone();
            return Some(View { frame, screen });
        }
        *kept = None;
        let screen = Arc::new(source.read()?);
        *kept = Some(Kept {
            at: now,
            changes,
            screen: screen.clone(),
        });
        Some(View { frame, screen })
    }

    fn element(&self) -> &ComObject<TerminalElement> {
        self.element.get_or_init(|| {
            ComObject::new(TerminalElement {
                shared: self.me.clone(),
            })
        })
    }

    /// The screen place of the client area's top left; `None` once the window is gone.
    fn origin(&self) -> Option<(f64, f64)> {
        let mut point = POINT::default();
        // SAFETY: a point that outlives the call; a stale handle just fails.
        let ok = unsafe { ClientToScreen(handle(self.hwnd), &mut point) }.as_bool();
        ok.then(|| (f64::from(point.x), f64::from(point.y)))
    }
}

impl Embedded for Shared {
    fn fragment(&self) -> Option<IRawElementProviderFragment> {
        self.frame()?;
        Some(self.element().to_interface())
    }

    fn has_focus(&self) -> bool {
        self.frame().is_some_and(|frame| frame.keys)
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        let (Some(frame), Some(origin)) = (self.frame(), self.origin()) else {
            return false;
        };
        let area = on_screen(frame.grid, origin);
        (area.left..area.left + area.width).contains(&x)
            && (area.top..area.top + area.height).contains(&y)
    }

    fn focus_told(&self) {
        // This runs inside a window procedure, so the cell may be in use further up the stack: it is only tried.
        let _ = UI.try_with(|slot| {
            if let Ok(mut slot) = slot.try_borrow_mut()
                && let Some(ui) = slot.as_mut().filter(|ui| ui.hwnd == self.hwnd)
            {
                ui.focus_told();
            }
        });
    }
}

fn on_screen(rect: Rect, (left, top): (f64, f64)) -> UiaRect {
    UiaRect {
        left: left + f64::from(rect.x),
        top: top + f64::from(rect.y),
        width: f64::from(rect.w),
        height: f64::from(rect.h),
    }
}

/// Tells UI Automation of an event. It may wait for a tool.
trait Raise: Send + Sync {
    fn raise(&self, event: UiaEvent);
}

struct UiaRaiser(Weak<Shared>);

impl Raise for UiaRaiser {
    fn raise(&self, event: UiaEvent) {
        let Some(shared) = self.0.upgrade() else {
            return;
        };
        // The keyboard may have gone elsewhere since the UI thread told of this.
        if !shared.has_focus() {
            return;
        }
        let ids: &[UIA_EVENT_ID] = match event {
            // The cursor too: a magnifier follows it as soon as the terminal has the focus.
            UiaEvent::FocusGained => &[
                UIA_AutomationFocusChangedEventId,
                UIA_Text_TextSelectionChangedEventId,
            ],
            UiaEvent::SelectionChanged => &[UIA_Text_TextSelectionChangedEventId],
        };
        let element: IRawElementProviderSimple = shared.element().to_interface();
        for &id in ids {
            // SAFETY: a live provider of this process, with no lock held: UI Automation may call it back.
            if let Err(e) = unsafe { UiaRaiseAutomationEvent(&element, id) } {
                log::debug!("uia: event {} was not raised: {e}", id.0);
            }
        }
    }
}

/// The worker that raises the events, started at the first one. It takes the newest state when it is free, so a slow
/// tool gets fewer events and never slows the UI thread.
struct Events {
    mailbox: Arc<Mailbox>,
    raiser: Arc<dyn Raise>,
    running: bool,
}

#[derive(Default)]
struct Mailbox {
    post: Mutex<Post>,
    ready: Condvar,
}

#[derive(Default)]
struct Post {
    event: Option<UiaEvent>,
    closed: bool,
}

impl Events {
    fn new(raiser: Arc<dyn Raise>) -> Self {
        Self {
            mailbox: Arc::default(),
            raiser,
            running: false,
        }
    }

    fn tell(&mut self, event: UiaEvent) {
        self.mailbox.put(event);
        if self.running {
            return;
        }
        let (mailbox, raiser) = (self.mailbox.clone(), self.raiser.clone());
        let spawned = std::thread::Builder::new()
            .name("flare-uia".into())
            .spawn(move || {
                let _com = Mta::enter();
                while let Some(event) = mailbox.next() {
                    raiser.raise(event);
                }
            });
        match spawned {
            Ok(_) => self.running = true,
            Err(e) => log::warn!("uia: the event thread did not start: {e}"),
        }
    }
}

impl Drop for Events {
    /// The worker ends by itself. Nobody waits for it, at the quit either (an exception to rule 28): a raise can wait
    /// for a slow tool, and a join would let that tool hold up the quit. The worker holds only its mailbox and weak
    /// references to the terminal, and `main` ends with TerminateProcess (`end_process_clean`), so no callback runs
    /// during a teardown.
    fn drop(&mut self) {
        lock(&self.mailbox.post).closed = true;
        self.mailbox.ready.notify_one();
    }
}

impl Mailbox {
    /// A focus that waits stays a focus: it tells of the cursor too.
    fn put(&self, event: UiaEvent) {
        let mut post = lock(&self.post);
        if post.event != Some(UiaEvent::FocusGained) {
            post.event = Some(event);
        }
        drop(post);
        self.ready.notify_one();
    }

    /// The next event, or `None` once the window is gone.
    fn next(&self) -> Option<UiaEvent> {
        let mut post = lock(&self.post);
        loop {
            if post.closed {
                return None;
            }
            if let Some(event) = post.event.take() {
                return Some(event);
            }
            post = self
                .ready
                .wait(post) // sync-ok: the flare-uia worker's own thread waits for the next event
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// COM's multithreaded apartment on the calling thread, until it is dropped.
struct Mta(bool);

impl Mta {
    fn enter() -> Self {
        // SAFETY: the worker's own thread; the matching CoUninitialize is in Drop, on the same thread.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Mta {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: CoInitializeEx succeeded on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

// What the COM methods answer. `Error::empty()` is success with nothing to give (a null pointer).

fn gone() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn refused() -> Error {
    Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32))
}

fn invalid_arg() -> Error {
    Error::from_hresult(E_INVALIDARG)
}

/// A new array of `items`; `at` gives the pointer COM copies an item from.
fn safe_array<T>(
    kind: VARENUM,
    items: &[T],
    at: impl Fn(&T) -> *const c_void,
) -> Result<*mut SAFEARRAY> {
    let len = u32::try_from(items.len()).map_err(|_| invalid_arg())?;
    // SAFETY: a plain allocation; a null result is handled below.
    let array = unsafe { SafeArrayCreateVector(kind, 0, len) };
    if array.is_null() {
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }
    for (index, item) in (0i32..).zip(items) {
        // SAFETY: the array was made above with this many items of `kind`, and `at` points to one of that kind.
        if let Err(e) = unsafe { SafeArrayPutElement(array, &index, at(item)) } {
            // SAFETY: made above and given to nobody.
            let _ = unsafe { SafeArrayDestroy(array) };
            return Err(e);
        }
    }
    Ok(array)
}

fn range_array(shared: &Arc<Shared>, ranges: Vec<TextRange>) -> Result<*mut SAFEARRAY> {
    let objects: Vec<IUnknown> = ranges
        .into_iter()
        .map(|range| TerminalRange::new(shared, range).into())
        .collect();
    // An interface's item is the interface pointer itself; the array adds its own reference.
    safe_array(VT_UNKNOWN, &objects, |object| object.as_raw().cast_const())
}

fn view(shared: &Weak<Shared>) -> Result<(Arc<Shared>, View)> {
    let shared = shared.upgrade().ok_or_else(gone)?;
    let view = shared.look(Instant::now()).ok_or_else(gone)?;
    Ok((shared, view))
}

/// The terminal in front.
#[implement(IRawElementProviderSimple, IRawElementProviderFragment, ITextProvider2)]
struct TerminalElement {
    shared: Weak<Shared>,
}

impl TerminalElement {
    /// The window and the frame, while a terminal is in front.
    fn front(&self) -> Result<(Arc<Shared>, Arc<UiaFrame>)> {
        let shared = self.shared.upgrade().ok_or_else(gone)?;
        let frame = shared.frame().ok_or_else(gone)?;
        Ok((shared, frame))
    }
}

impl IRawElementProviderSimple_Impl for TerminalElement_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        // As AccessKit's nodes: without UseComThreading, so a call never goes through the UI thread's message queue.
        Ok(ProviderOptions_ServerSideProvider)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        self.front()?;
        match pattern {
            UIA_TextPatternId | UIA_TextPattern2Id => {
                self.to_interface::<ITextProvider2>().cast::<IUnknown>()
            }
            _ => Err(Error::empty()),
        }
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let front = self.front();
        if property == UIA_IsOffscreenPropertyId {
            return Ok(front.is_err().into());
        }
        let (_, frame) = front?;
        Ok(match property {
            UIA_NamePropertyId => NAME.into(),
            UIA_ClassNamePropertyId => CLASS.into(),
            UIA_LocalizedControlTypePropertyId => CONTROL_TYPE.into(),
            UIA_ControlTypePropertyId => UIA_TextControlTypeId.0.into(),
            UIA_HasKeyboardFocusPropertyId => frame.keys.into(),
            UIA_IsKeyboardFocusablePropertyId
            | UIA_IsEnabledPropertyId
            | UIA_IsControlElementPropertyId
            | UIA_IsContentElementPropertyId => true.into(),
            UIA_IsPasswordPropertyId => false.into(),
            _ => VARIANT::default(),
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        // Only the root stands for a window.
        Err(Error::empty())
    }
}

impl IRawElementProviderFragment_Impl for TerminalElement_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let (shared, _) = self.front()?;
        let hwnd = handle(shared.hwnd);
        match direction {
            NavigateDirection_Parent => root_of(hwnd).ok_or_else(gone)?.cast(),
            NavigateDirection_PreviousSibling => last_child_of_root(hwnd).ok_or_else(Error::empty),
            _ => Err(Error::empty()),
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        safe_array(VT_I4, &RUNTIME_ID, |part| std::ptr::from_ref(part).cast())
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let (shared, frame) = self.front()?;
        let origin = shared.origin().ok_or_else(gone)?;
        Ok(on_screen(frame.grid, origin))
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    /// A tool cannot take the keyboard from a field or a menu; asking for what is so already is fine.
    fn SetFocus(&self) -> Result<()> {
        let (_, frame) = self.front()?;
        if frame.keys { Ok(()) } else { Err(refused()) }
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        let shared = self.shared.upgrade().ok_or_else(gone)?;
        root_of(handle(shared.hwnd)).ok_or_else(gone)
    }
}

impl ITextProvider_Impl for TerminalElement_Impl {
    /// The selection, else the cursor as an empty range.
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        let (shared, View { frame, screen }) = view(&self.shared)?;
        let mut ranges = uia_text::selection_ranges(&screen);
        if ranges.is_empty() {
            ranges.extend(frame.caret.map(|cell| uia_text::caret(&screen, cell)));
        }
        range_array(&shared, ranges)
    }

    fn GetVisibleRanges(&self) -> Result<*mut SAFEARRAY> {
        let (shared, view) = view(&self.shared)?;
        range_array(&shared, uia_text::visible_rows(&view.screen))
    }

    fn RangeFromChild(&self, _child: Ref<IRawElementProviderSimple>) -> Result<ITextRangeProvider> {
        // The element has no children.
        Err(invalid_arg())
    }

    fn RangeFromPoint(&self, point: &UiaPoint) -> Result<ITextRangeProvider> {
        let (shared, View { frame, screen }) = view(&self.shared)?;
        let (left, top) = shared.origin().ok_or_else(gone)?;
        // A cast from a float stops at the ends of i32.
        let (x, y) = (
            (point.x - left).floor() as i32,
            (point.y - top).floor() as i32,
        );
        let cell = uia_text::pos_at(&screen, &frame.columns, frame.grid.y, frame.cell_h, x, y);
        Ok(TerminalRange::new(&shared, TextRange::empty(cell)).into())
    }

    fn DocumentRange(&self) -> Result<ITextRangeProvider> {
        let (shared, view) = view(&self.shared)?;
        Ok(TerminalRange::new(&shared, uia_text::document(&view.screen)).into())
    }

    fn SupportedTextSelection(&self) -> Result<SupportedTextSelection> {
        // A block selection is one range for each row.
        Ok(SupportedTextSelection_Multiple)
    }
}

impl ITextProvider2_Impl for TerminalElement_Impl {
    fn RangeFromAnnotation(
        &self,
        _annotation: Ref<IRawElementProviderSimple>,
    ) -> Result<ITextRangeProvider> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    /// The cursor's cell as an empty range; nothing while it is scrolled out of view.
    fn GetCaretRange(&self, is_active: *mut BOOL) -> Result<ITextRangeProvider> {
        let (shared, View { frame, screen }) = view(&self.shared)?;
        if !is_active.is_null() {
            let active = frame.keys && frame.caret.is_some();
            // SAFETY: not null, and COM's contract is that it points to the caller's BOOL.
            unsafe { is_active.write(active.into()) };
        }
        let cell = frame.caret.ok_or_else(Error::empty)?;
        Ok(TerminalRange::new(&shared, uia_text::caret(&screen, cell)).into())
    }
}

/// Two places on the screen, for a tool to move and read.
#[implement(ITextRangeProvider)]
struct TerminalRange {
    shared: Weak<Shared>,
    /// Read or written in one step, never held with another range's: a tool compares a range with itself.
    at: Mutex<TextRange>,
}

impl TerminalRange {
    fn new(shared: &Arc<Shared>, at: TextRange) -> Self {
        Self {
            shared: Arc::downgrade(shared),
            at: Mutex::new(at),
        }
    }

    fn at(&self) -> TextRange {
        *lock(&self.at)
    }

    /// Moves the range by a rule of `uia_text` on the screen as it is now.
    fn change<T>(&self, f: impl FnOnce(&Screen, TextRange) -> (TextRange, T)) -> Result<T> {
        let (_, view) = view(&self.shared)?;
        let mut at = lock(&self.at);
        let (next, out) = f(&view.screen, *at);
        *at = next;
        Ok(out)
    }

    /// The places of another range of the same terminal window; a range of another provider is refused.
    fn places_of(&self, other: &Ref<ITextRangeProvider>) -> Result<TextRange> {
        let other = other.ok().map_err(|_| invalid_arg())?;
        let other = other
            .cast_object_ref::<TerminalRange>()
            .map_err(|_| invalid_arg())?;
        if Weak::ptr_eq(&self.shared, &other.shared) {
            Ok(other.at())
        } else {
            Err(invalid_arg())
        }
    }
}

fn unit(unit: TextUnit) -> Result<Unit> {
    Unit::from_uia(unit.0).ok_or_else(invalid_arg)
}

fn endpoint(end: TextPatternRangeEndpoint) -> Result<Endpoint> {
    match end {
        TextPatternRangeEndpoint_Start => Ok(Endpoint::Start),
        TextPatternRangeEndpoint_End => Ok(Endpoint::End),
        _ => Err(invalid_arg()),
    }
}

impl ITextRangeProvider_Impl for TerminalRange_Impl {
    fn Clone(&self) -> Result<ITextRangeProvider> {
        let copy = TerminalRange {
            shared: self.shared.clone(),
            at: Mutex::new(self.at()),
        };
        Ok(copy.into())
    }

    fn Compare(&self, other: Ref<ITextRangeProvider>) -> Result<BOOL> {
        let (a, b) = (self.at(), self.places_of(&other)?);
        let (_, view) = view(&self.shared)?;
        let same = |end| uia_text::compare_endpoints(&view.screen, a, end, b, end) == 0;
        Ok((same(Endpoint::Start) && same(Endpoint::End)).into())
    }

    fn CompareEndpoints(
        &self,
        end: TextPatternRangeEndpoint,
        other: Ref<ITextRangeProvider>,
        other_end: TextPatternRangeEndpoint,
    ) -> Result<i32> {
        let (end, other_end) = (endpoint(end)?, endpoint(other_end)?);
        let (a, b) = (self.at(), self.places_of(&other)?);
        let (_, view) = view(&self.shared)?;
        Ok(uia_text::compare_endpoints(
            &view.screen,
            a,
            end,
            b,
            other_end,
        ))
    }

    fn ExpandToEnclosingUnit(&self, by: TextUnit) -> Result<()> {
        let by = unit(by)?;
        self.change(|screen, at| (uia_text::expand(screen, at, by), ()))
    }

    fn FindAttribute(
        &self,
        _id: UIA_TEXTATTRIBUTE_ID,
        _value: &VARIANT,
        _backward: BOOL,
    ) -> Result<ITextRangeProvider> {
        // Colours and styles are not told, so none is found.
        Err(Error::empty())
    }

    fn FindText(
        &self,
        needle: &BSTR,
        backward: BOOL,
        ignore_case: BOOL,
    ) -> Result<ITextRangeProvider> {
        let (shared, view) = view(&self.shared)?;
        let found = uia_text::find(
            &view.screen,
            self.at(),
            &needle.to_string(),
            backward.as_bool(),
            ignore_case.as_bool(),
        );
        let found = found.ok_or_else(Error::empty)?;
        Ok(TerminalRange::new(&shared, found).into())
    }

    fn GetAttributeValue(&self, id: UIA_TEXTATTRIBUTE_ID) -> Result<VARIANT> {
        if id == UIA_IsReadOnlyAttributeId {
            return Ok(false.into());
        }
        // SAFETY: a plain query of a value UI Automation keeps.
        Ok(unsafe { UiaGetReservedNotSupportedValue() }?.into())
    }

    fn GetBoundingRectangles(&self) -> Result<*mut SAFEARRAY> {
        let (shared, View { frame, screen }) = view(&self.shared)?;
        let origin = shared.origin().ok_or_else(gone)?;
        let rects = uia_text::rects(
            &screen,
            self.at(),
            &frame.columns,
            frame.grid.y,
            frame.cell_h,
        );
        let numbers: Vec<f64> = rects
            .into_iter()
            .map(|rect| on_screen(rect, origin))
            .flat_map(|rect| [rect.left, rect.top, rect.width, rect.height])
            .collect();
        safe_array(VT_R8, &numbers, |number| std::ptr::from_ref(number).cast())
    }

    fn GetEnclosingElement(&self) -> Result<IRawElementProviderSimple> {
        let shared = self.shared.upgrade().ok_or_else(gone)?;
        Ok(shared.element().to_interface())
    }

    fn GetText(&self, max: i32) -> Result<BSTR> {
        let (_, view) = view(&self.shared)?;
        let text = uia_text::text(&view.screen, self.at(), max);
        Ok(BSTR::from(text.as_str()))
    }

    fn Move(&self, by: TextUnit, count: i32) -> Result<i32> {
        let by = unit(by)?;
        self.change(|screen, at| uia_text::move_by(screen, at, by, count))
    }

    fn MoveEndpointByUnit(
        &self,
        end: TextPatternRangeEndpoint,
        by: TextUnit,
        count: i32,
    ) -> Result<i32> {
        let (end, by) = (endpoint(end)?, unit(by)?);
        self.change(|screen, at| uia_text::move_endpoint(screen, at, end, by, count))
    }

    fn MoveEndpointByRange(
        &self,
        end: TextPatternRangeEndpoint,
        other: Ref<ITextRangeProvider>,
        other_end: TextPatternRangeEndpoint,
    ) -> Result<()> {
        let (end, other_end) = (endpoint(end)?, endpoint(other_end)?);
        let to = self.places_of(&other)?.at(other_end);
        self.change(|screen, at| (uia_text::move_endpoint_to(screen, at, end, to), ()))
    }

    fn Select(&self) -> Result<()> {
        Err(refused())
    }

    fn AddToSelection(&self) -> Result<()> {
        Err(refused())
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        Err(refused())
    }

    fn ScrollIntoView(&self, _align_to_top: BOOL) -> Result<()> {
        // A range is on the visible screen already.
        Ok(())
    }

    fn GetChildren(&self) -> Result<*mut SAFEARRAY> {
        safe_array(VT_UNKNOWN, &[], |object: &IUnknown| {
            object.as_raw().cast_const()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uia_text::ScreenRow;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation8, IUIAutomation, IUIAutomationElement, IUIAutomationFocusChangedEventHandler,
        IUIAutomationFocusChangedEventHandler_Impl, TextUnit_Character, TextUnit_Document,
    };

    const SOON: Duration = Duration::from_secs(10);

    /// One row, "hello you", and how often it was read.
    #[derive(Default)]
    struct Counted(AtomicUsize);

    impl Counted {
        fn reads(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl ScreenSource for Counted {
        fn read(&self) -> Option<Screen> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Some(Screen {
                cols: 9,
                rows: vec![ScreenRow {
                    text: "hello you".to_owned(),
                    offsets: (0..=9).collect(),
                    wrapped: false,
                }],
                ..Screen::default()
            })
        }
    }

    /// Notes each event, and can wait before it lets the worker go on.
    struct Recorder {
        told: Mutex<Sender<UiaEvent>>,
        go_on: Option<Mutex<Receiver<()>>>,
    }

    impl Raise for Recorder {
        fn raise(&self, event: UiaEvent) {
            let _ = lock(&self.told).send(event);
            if let Some(go_on) = &self.go_on {
                let _ = lock(go_on).recv();
            }
        }
    }

    fn recorder() -> (Arc<Recorder>, Receiver<UiaEvent>) {
        let (told, events) = channel();
        let recorder = Recorder {
            told: Mutex::new(told),
            go_on: None,
        };
        (Arc::new(recorder), events)
    }

    fn frame(col: usize) -> UiaFrame {
        UiaFrame {
            source: 1,
            keys: true,
            caret: Some(Pos { row: 0, col }),
            selection: 0,
            grid: Rect {
                x: 0,
                y: 0,
                w: 90,
                h: 20,
            },
            cell_h: 20,
            columns: (0..=9).map(|col| col * 10).collect(),
        }
    }

    fn ui(listening: fn(isize) -> bool, raiser: Arc<dyn Raise>) -> Ui {
        Ui::with(Shared::new(0), listening, raiser)
    }

    /// A window with this frame in front, read from a counted source.
    fn shown(frame: UiaFrame) -> (Ui, Arc<Counted>) {
        let source = Arc::new(Counted::default());
        let mut ui = ui(|_| false, recorder().0);
        let given = source.clone();
        ui.update(frame, || given);
        (ui, source)
    }

    #[test]
    fn an_equal_frame_takes_no_lock_and_makes_no_source() {
        let (mut ui, _) = shown(frame(3));
        let shared = ui.shared.clone();
        let (done, wait) = channel();
        let state = lock(&shared.state);
        let kept = lock(&shared.kept);
        let thread = std::thread::spawn(move || {
            ui.update(frame(3), || panic!("the terminal is the same"));
            let _ = done.send(());
        });
        wait.recv_timeout(SOON)
            .expect("an equal frame waits for no lock");
        drop((state, kept));
        thread.join().expect("no source was asked for");
    }

    #[test]
    fn a_source_is_made_for_another_terminal_and_after_a_clear_only() {
        let (mut ui, _) = shown(frame(3));
        let made = AtomicUsize::new(0);
        let make = || -> Arc<dyn ScreenSource> {
            made.fetch_add(1, Ordering::SeqCst);
            Arc::new(Counted::default())
        };
        ui.update(frame(4), make);
        ui.lose_keys();
        ui.update(frame(4), make);
        assert_eq!(made.load(Ordering::SeqCst), 0, "the same terminal");
        ui.update(
            UiaFrame {
                source: 2,
                ..frame(4)
            },
            make,
        );
        assert_eq!(made.load(Ordering::SeqCst), 1);
        ui.clear();
        assert!(ui.shared.look(Instant::now()).is_none());
        assert!(ui.shared.fragment().is_none());
        ui.update(frame(4), make);
        assert_eq!(made.load(Ordering::SeqCst), 2);
        assert!(ui.shared.look(Instant::now()).is_some());
    }

    /// A tool that wants the focus events and does nothing with them.
    #[implement(IUIAutomationFocusChangedEventHandler)]
    struct Deaf;

    impl IUIAutomationFocusChangedEventHandler_Impl for Deaf_Impl {
        fn HandleFocusChangedEvent(&self, _sender: Ref<IUIAutomationElement>) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_tool_that_never_asked_for_this_window_does_not_listen_to_it() {
        let (done, wait) = channel();
        // A thread of its own, in the multithreaded apartment, as a tool is.
        std::thread::spawn(move || {
            let _com = Mta::enter();
            // SAFETY: a system COM class, on a thread with COM started.
            let uia: IUIAutomation =
                unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
                    .expect("UI Automation");
            let handler: IUIAutomationFocusChangedEventHandler = Deaf.into();
            // SAFETY: live client objects; UI Automation holds the handler itself.
            unsafe { uia.AddFocusChangedEventHandler(None, &handler) }.expect("listens");
            // SAFETY: a plain query of UI Automation's state.
            let one_listens = unsafe { UiaClientsAreListening() }.as_bool();
            let to_this_window = tools_listen(0);
            // SAFETY: a live client object.
            unsafe { uia.RemoveAllEventHandlers() }.expect("no handler is left");
            let _ = done.send((one_listens, to_this_window));
        });
        let (one_listens, to_this_window) = wait.recv_timeout(SOON).expect("UI Automation answers");
        assert!(one_listens, "or this test checks nothing");
        assert!(!to_this_window, "it never asked for this window's root");
    }

    #[test]
    fn no_event_before_a_tool_asked() {
        assert!(!tools_listen(0), "there is no such window");
        let (raiser, events) = recorder();
        let mut ui = ui(|_| false, raiser);
        let source = Arc::new(Counted::default());
        ui.update(frame(1), || source);
        ui.update(frame(2), || unreachable!());
        assert!(!ui.events.running, "no worker either");
        assert!(events.try_recv().is_err());
        assert!(ui.shared.element.get().is_none(), "and no COM object");

        ui.listening = |_| true;
        ui.update(frame(3), || unreachable!());
        assert_eq!(
            events.recv_timeout(SOON),
            Ok(UiaEvent::FocusGained),
            "the first event a tool gets is the focus"
        );
        ui.update(frame(4), || unreachable!());
        assert_eq!(events.recv_timeout(SOON), Ok(UiaEvent::SelectionChanged));
    }

    #[test]
    fn the_focus_is_told_again_after_accesskit_told_the_window() {
        let (raiser, events) = recorder();
        let mut ui = ui(|_| false, raiser);
        let source = Arc::new(Counted::default());
        ui.update(frame(0), || source);
        ui.focus_told();
        assert!(!ui.events.running, "no tool listens");
        ui.listening = |_| true;
        ui.lose_keys();
        ui.focus_told();
        assert!(!ui.events.running, "another part has the keyboard");
        ui.listening = |_| false;
        ui.update(frame(0), || unreachable!());
        ui.listening = |_| true;

        // As AccessKit calls it: through the window's cell.
        let shared = ui.shared.clone();
        UI.set(Some(ui));
        UI.with_borrow_mut(|_in_use| shared.focus_told());
        assert!(events.try_recv().is_err(), "a cell in use is left alone");
        for _ in 0..2 {
            shared.focus_told();
            assert_eq!(events.recv_timeout(SOON), Ok(UiaEvent::FocusGained));
        }
        with_ui(0, |ui| ui.update(frame(1), || unreachable!()));
        assert_eq!(
            events.recv_timeout(SOON),
            Ok(UiaEvent::SelectionChanged),
            "the focus is told already"
        );
        UI.set(None);
    }

    #[test]
    fn events_merge_while_a_raise_is_slow() {
        let (told, events) = channel();
        let (go_on, wait) = channel();
        let raiser = Recorder {
            told: Mutex::new(told),
            go_on: Some(Mutex::new(wait)),
        };
        let mut ui = ui(|_| true, Arc::new(raiser));
        let source = Arc::new(Counted::default());
        ui.update(frame(0), || source);
        assert_eq!(events.recv_timeout(SOON), Ok(UiaEvent::FocusGained));

        // The tool is still busy with the first event. These all return, and become one.
        for col in 1..9 {
            ui.update(frame(col), || unreachable!());
        }
        assert!(events.try_recv().is_err());
        go_on.send(()).expect("the worker waits");
        assert_eq!(events.recv_timeout(SOON), Ok(UiaEvent::SelectionChanged));

        // The focus went and came back, then the cursor moved: the focus is told.
        ui.lose_keys();
        ui.update(frame(8), || unreachable!());
        ui.update(frame(7), || unreachable!());
        go_on.send(()).expect("the worker waits");
        assert_eq!(events.recv_timeout(SOON), Ok(UiaEvent::FocusGained));

        // Nothing is left: the worker ends with the window and lets its end of the channel go.
        drop(ui);
        go_on.send(()).expect("the worker waits");
        assert!(events.recv_timeout(SOON).is_err(), "no event more");
    }

    #[test]
    fn many_reads_take_the_screen_once_in_16_ms() {
        let (ui, source) = shown(frame(0));
        assert_eq!(source.reads(), 0, "a frame alone reads nothing");
        let start = Instant::now();
        for ms in 0..16 {
            assert!(ui.shared.look(start + Duration::from_millis(ms)).is_some());
        }
        assert_eq!(source.reads(), 1);
        assert!(ui.shared.look(start + KEEP).is_some());
        assert_eq!(source.reads(), 2);
    }

    #[test]
    fn a_changed_frame_drops_the_kept_screen() {
        let (mut ui, source) = shown(frame(0));
        let now = Instant::now();
        assert!(ui.shared.look(now).is_some());
        ui.update(frame(0), || unreachable!());
        assert!(ui.shared.look(now).is_some());
        assert_eq!(source.reads(), 1, "an equal frame keeps it");
        ui.update(frame(1), || unreachable!());
        assert!(lock(&ui.shared.kept).is_none());
        assert!(ui.shared.look(now).is_some());
        assert_eq!(source.reads(), 2);
    }

    fn text_provider(ui: &Ui) -> ITextProvider2 {
        ui.shared.element().to_interface()
    }

    fn document(ui: &Ui) -> ITextRangeProvider {
        // SAFETY: a live provider of this process.
        unsafe { text_provider(ui).DocumentRange() }.expect("the document")
    }

    fn code<T>(result: Result<T>) -> Option<HRESULT> {
        result.err().map(|e| e.code())
    }

    /// How the element and a range answer a tool that kept them.
    fn answers(text: &ITextProvider2, range: &ITextRangeProvider) -> [Option<HRESULT>; 2] {
        // SAFETY: live objects of this process.
        unsafe { [code(text.DocumentRange()), code(range.GetText(-1))] }
    }

    #[test]
    fn a_range_works_with_itself() {
        let (ui, _) = shown(frame(0));
        let range = document(&ui);
        let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
        // SAFETY: live providers of this process.
        unsafe {
            assert_eq!(range.CompareEndpoints(start, &range, end), Ok(-1));
            assert!(range.Compare(&range).expect("compared").as_bool());
            range
                .MoveEndpointByRange(start, &range, end)
                .expect("moved");
            assert_eq!(range.CompareEndpoints(start, &range, end), Ok(0));
            range.ExpandToEnclosingUnit(TextUnit_Document).expect("all");
            assert_eq!(range.GetText(-1).expect("text"), "hello you");
        }
    }

    #[test]
    fn a_range_of_another_provider_or_none_is_refused() {
        let ((ui, _), (other_ui, _)) = (shown(frame(0)), shown(frame(0)));
        let (range, other) = (document(&ui), document(&other_ui));
        let start = TextPatternRangeEndpoint_Start;
        // SAFETY: live providers of this process; a null range is what is tested.
        unsafe {
            assert_eq!(code(range.Compare(&other)), Some(E_INVALIDARG));
            assert_eq!(
                code(range.CompareEndpoints(start, &other, start)),
                Some(E_INVALIDARG)
            );
            assert_eq!(
                code(range.MoveEndpointByRange(start, &other, start)),
                Some(E_INVALIDARG)
            );
            assert_eq!(
                code(range.Compare(None::<&ITextRangeProvider>)),
                Some(E_INVALIDARG)
            );
            assert_eq!(
                code(range.Move(TextUnit(99), 1)),
                Some(E_INVALIDARG),
                "an unknown unit"
            );
        }
    }

    #[test]
    fn a_tool_cannot_change_the_selection_or_take_the_keyboard() {
        let (mut ui, _) = shown(frame(0));
        let (text, range) = (text_provider(&ui), document(&ui));
        let refused = Some(HRESULT(UIA_E_INVALIDOPERATION as i32));
        let gone = Some(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
        let none = None::<&IRawElementProviderSimple>;
        // SAFETY: live providers of this process; a null element is allowed.
        unsafe {
            assert_eq!(code(range.Select()), refused);
            assert_eq!(code(range.AddToSelection()), refused);
            assert_eq!(code(range.RemoveFromSelection()), refused);
            assert_eq!(code(range.ScrollIntoView(true)), None);
            assert_eq!(
                range.GetAttributeValue(UIA_IsReadOnlyAttributeId),
                Ok(VARIANT::from(false))
            );
            assert_eq!(code(text.RangeFromChild(none)), Some(E_INVALIDARG));
            assert_eq!(code(text.RangeFromAnnotation(none)), Some(E_NOTIMPL));
        }

        let element: IRawElementProviderFragment = ui.shared.element().to_interface();
        // SAFETY: a live provider of this process.
        let set_focus = || code(unsafe { element.SetFocus() });
        assert_eq!(set_focus(), None, "it has the keyboard already");
        ui.lose_keys();
        assert_eq!(set_focus(), refused, "another part has it");
        ui.clear();
        assert_eq!(set_focus(), gone);
    }

    #[test]
    fn the_cursor_out_of_view_gives_no_range() {
        let (mut ui, _) = shown(frame(4));
        let text = text_provider(&ui);
        let mut active = BOOL(0);
        // SAFETY: a live provider of this process, and a BOOL that outlives the call or null.
        unsafe {
            let caret = text.GetCaretRange(&mut active).expect("the cursor");
            assert!(active.as_bool());
            caret
                .ExpandToEnclosingUnit(TextUnit_Character)
                .expect("a character");
            assert_eq!(caret.GetText(-1).expect("text"), "o");
            assert!(text.GetCaretRange(std::ptr::null_mut()).is_ok());
        }
        ui.update(
            UiaFrame {
                caret: None,
                ..frame(4)
            },
            || unreachable!(),
        );
        // SAFETY: as above.
        let caret = unsafe { text.GetCaretRange(&mut active) };
        assert_eq!(code(caret), Some(HRESULT(0)), "nothing, and no failure");
        assert!(!active.as_bool());
    }

    #[test]
    fn a_tool_that_keeps_the_element_finds_it_gone() {
        let (mut ui, _) = shown(frame(0));
        let (text, range) = (text_provider(&ui), document(&ui));
        let gone = Some(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
        assert_eq!(answers(&text, &range), [None, None]);
        ui.clear();
        assert_eq!(answers(&text, &range), [gone, gone], "no terminal in front");
        let source = Arc::new(Counted::default());
        ui.update(frame(0), || source);
        assert_eq!(answers(&text, &range), [None, None]);
        let shared = Arc::downgrade(&ui.shared);
        drop(ui);
        assert!(shared.upgrade().is_none(), "the element does not hold it");
        assert_eq!(answers(&text, &range), [gone, gone], "no window");
    }
}
