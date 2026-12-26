//! The terminal as a tool sees it (issue #70, part 2): a UI Automation client reads the element of `uia_terminal`
//! beside the controls of a real AccessKit adapter.
//!
//! The window is never shown and lives on a thread of its own with a message loop, as Flare's does; the tool runs on
//! another thread. The keyboard focus is what the frame says, so `GetFocusedElement` (which asks for the real one) is
//! not used: the root's own answer is asked instead. Every wait has a limit.

#![cfg(windows)]

use std::any::Any;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Rect as NodeRect, Role, Tree,
    TreeId, TreeUpdate,
};
use accesskit_windows::{SubclassingAdapter, root_of};
use flare_win::uia_terminal::{self, CLASS, NAME, UiaFrame};
use flare_win::uia_text::{Pos, Rect, Screen, ScreenRow, ScreenSource, Span};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetUBound};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IRawElementProviderFragment, IRawElementProviderSimple, IUIAutomation,
    IUIAutomationElement, IUIAutomationEventHandler, IUIAutomationEventHandler_Impl,
    IUIAutomationFocusChangedEventHandler, IUIAutomationFocusChangedEventHandler_Impl,
    IUIAutomationTextPattern, IUIAutomationTextPattern2, IUIAutomationTextRange,
    IUIAutomationTextRangeArray, SupportedTextSelection_Multiple, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Line, TreeScope_Children, TreeScope_Element,
    UIA_ClassNamePropertyId, UIA_EVENT_ID, UIA_NamePropertyId, UIA_PROPERTY_ID,
    UIA_Text_TextSelectionChangedEventId, UIA_TextControlTypeId, UIA_TextPattern2Id,
    UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostMessageW,
    PostQuitMessage, WM_NULL, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, BSTR, Interface, Ref, Result, implement, w};

/// One wait for the window or an event.
const SOON: Duration = Duration::from_secs(10);
/// A whole test.
const LIMIT: Duration = Duration::from_secs(60);

const ROOT: NodeId = NodeId(1);
const FIRST: NodeId = NodeId(2);
const SECOND: NodeId = NodeId(3);

/// The grid below the buttons: 10 columns of 10 pixels, 2 rows of 20.
const GRID: Rect = Rect {
    x: 0,
    y: 50,
    w: 100,
    h: 40,
};

struct TwoButtons;

impl ActivationHandler for TwoButtons {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let button = |label: &str, x: f64| {
            let mut node = Node::new(Role::Button);
            node.set_label(label);
            node.set_bounds(NodeRect::new(x, 10.0, x + 100.0, 40.0));
            node
        };
        let mut root = Node::new(Role::Window);
        root.set_bounds(NodeRect::new(0.0, 0.0, 400.0, 300.0));
        root.set_children(vec![FIRST, SECOND]);
        Some(TreeUpdate {
            nodes: vec![
                (ROOT, root),
                (FIRST, button("First", 10.0)),
                (SECOND, button("Second", 120.0)),
            ],
            tree: Some(Tree::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: FIRST,
        })
    }
}

struct NoActions;

impl ActionHandler for NoActions {
    fn do_action(&mut self, _request: ActionRequest) {}
}

/// "hello you" and "$ ls", with "hello" selected or nothing.
struct TwoRows {
    selected: bool,
}

impl ScreenSource for TwoRows {
    fn read(&self) -> Option<Screen> {
        let row = |text: &str| ScreenRow {
            text: format!("{text:<10}"),
            offsets: (0..=10).collect(),
            wrapped: false,
        };
        let hello = Span {
            row: 0,
            col: 0,
            width: 5,
        };
        Some(Screen {
            cols: 10,
            rows: vec![row("hello you"), row("$ ls")],
            selection: self.selected.then_some(hello).into_iter().collect(),
            block: false,
        })
    }
}

/// The terminal with the cursor on the second row.
fn frame(keys: bool, col: usize) -> UiaFrame {
    UiaFrame {
        source: 1,
        keys,
        caret: Some(Pos { row: 1, col }),
        selection: 0,
        grid: GRID,
        cell_h: 20,
        columns: (0..=10).map(|col| col * 10).collect(),
    }
}

fn handle(hwnd: isize) -> HWND {
    HWND(hwnd as *mut _)
}

type Job = Box<dyn FnOnce(isize) + Send>;

/// The hidden window on its own thread.
struct Host {
    hwnd: isize,
    jobs: Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    fn new() -> Self {
        let (jobs, todo) = channel();
        let (made, wait) = channel();
        let thread = std::thread::spawn(move || window_thread(&made, &todo));
        let hwnd = wait.recv_timeout(SOON).expect("the window is made");
        Self {
            hwnd,
            jobs,
            thread: Some(thread),
        }
    }

    /// Starts a job on the window's thread.
    fn start(&self, job: impl FnOnce(isize) + Send + 'static) {
        self.jobs.send(Box::new(job)).expect("the window's thread");
        // SAFETY: a message without pointers wakes the loop; a stale handle just fails.
        unsafe { PostMessageW(Some(handle(self.hwnd)), WM_NULL, WPARAM(0), LPARAM(0)) }
            .expect("the window's queue");
    }

    /// Runs a job on the window's thread and waits for it.
    fn run(&self, job: impl FnOnce(isize) + Send + 'static) {
        let (done, wait) = channel();
        self.start(move |hwnd| {
            job(hwnd);
            let _ = done.send(());
        });
        wait.recv_timeout(SOON)
            .expect("the window's thread answers");
    }

    fn show(&self, frame: UiaFrame, selected: bool) {
        self.run(move |hwnd| {
            uia_terminal::update(hwnd, frame, || Arc::new(TwoRows { selected }));
        });
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: asks the calling thread's own loop to end.
        let _ = self.jobs.send(Box::new(|_| unsafe { PostQuitMessage(0) }));
        // SAFETY: as in `start`.
        let woken = unsafe { PostMessageW(Some(handle(self.hwnd)), WM_NULL, WPARAM(0), LPARAM(0)) };
        if woken.is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

fn window_thread(made: &Sender<isize>, todo: &Receiver<Job>) {
    // SAFETY: a system window class, literal strings and no parameters; without WS_VISIBLE it is never shown.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("Static"),
            w!("flare-uia-terminal-test"),
            WS_POPUP,
            40,
            30,
            400,
            300,
            None,
            None,
            None,
            None,
        )
    }
    .expect("a hidden window");
    let adapter = SubclassingAdapter::new(hwnd, TwoButtons, NoActions);
    made.send(hwnd.0 as isize).expect("the test waits");
    let mut message = MSG::default();
    // SAFETY: a message that outlives the calls, on the thread that owns the window.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        // SAFETY: the message just taken.
        unsafe { DispatchMessageW(&message) };
        while let Ok(job) = todo.try_recv() {
            job(hwnd.0 as isize);
        }
    }
    drop(adapter);
    // SAFETY: this thread's own window.
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// The multithreaded apartment a tool lives in.
struct Mta;

impl Mta {
    fn enter() -> Self {
        // SAFETY: this thread's own apartment; the matching CoUninitialize is in Drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .expect("COM starts");
        Self
    }
}

impl Drop for Mta {
    fn drop(&mut self) {
        // SAFETY: CoInitializeEx succeeded on this thread.
        unsafe { CoUninitialize() };
    }
}

/// A tool that looks at the window.
struct Tool {
    uia: IUIAutomation,
    window: IUIAutomationElement,
}

impl Tool {
    fn new(host: &Host) -> Self {
        // SAFETY: a system COM class, on a thread with COM started.
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
                .expect("UI Automation");
        // SAFETY: a live window, whose thread answers messages.
        let window = unsafe { uia.ElementFromHandle(handle(host.hwnd)) }.expect("the window");
        Self { uia, window }
    }

    /// The window's child with this property, if there is one.
    fn child(&self, property: UIA_PROPERTY_ID, value: &str) -> Option<IUIAutomationElement> {
        // SAFETY: live client objects.
        unsafe {
            let wanted = self
                .uia
                .CreatePropertyCondition(property, &value.into())
                .expect("a condition");
            self.window.FindFirst(TreeScope_Children, &wanted).ok()
        }
    }

    fn terminal(&self) -> Option<IUIAutomationElement> {
        self.child(UIA_ClassNamePropertyId, CLASS)
    }

    fn button(&self, name: &str) -> Option<IUIAutomationElement> {
        self.child(UIA_NamePropertyId, name)
    }
}

fn text_of(range: &IUIAutomationTextRange) -> String {
    // SAFETY: a live client object.
    unsafe { range.GetText(-1) }.expect("a text").to_string()
}

fn texts_of(ranges: &IUIAutomationTextRangeArray) -> Vec<String> {
    // SAFETY: a live client object, and indexes below its length.
    unsafe {
        (0..ranges.Length().expect("a length"))
            .map(|i| text_of(&ranges.GetElement(i).expect("a range")))
            .collect()
    }
}

fn text_pattern(terminal: &IUIAutomationElement) -> IUIAutomationTextPattern2 {
    // SAFETY: a live client object.
    unsafe { terminal.GetCurrentPatternAs(UIA_TextPattern2Id) }.expect("TextPattern2")
}

/// The numbers a range's rectangles have: four for each.
fn rectangle_numbers(range: &IUIAutomationTextRange) -> i32 {
    // SAFETY: a live client object; the array is this caller's, and is freed once.
    unsafe {
        let array = range.GetBoundingRectangles().expect("rectangles");
        let last = SafeArrayGetUBound(array, 1).expect("an array");
        SafeArrayDestroy(array).expect("freed");
        last + 1
    }
}

/// Runs a test on a thread of its own, so a call that hangs fails the test.
fn in_time(test: impl FnOnce() + Send + 'static) {
    let (done, wait) = channel();
    let thread = std::thread::spawn(move || {
        test();
        let _ = done.send(());
    });
    match wait.recv_timeout(LIMIT) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => panic!("a call hangs"),
        Err(RecvTimeoutError::Disconnected) => {
            let why: Box<dyn Any + Send> = thread.join().expect_err("the test failed");
            std::panic::resume_unwind(why);
        }
    }
}

fn class_of(element: &IRawElementProviderFragment) -> String {
    let element: IRawElementProviderSimple = element.cast().expect("an element");
    // SAFETY: a live provider of this process.
    let class = unsafe { element.GetPropertyValue(UIA_ClassNamePropertyId) }.expect("a class");
    BSTR::try_from(&class)
        .map(|class| class.to_string())
        .unwrap_or_default()
}

#[test]
fn a_tool_finds_the_terminal_and_the_buttons() {
    in_time(|| {
        let host = Host::new();
        let _com = Mta::enter();
        host.show(frame(true, 4), false);
        let tool = Tool::new(&host);
        let terminal = tool.terminal().expect("the terminal");
        // SAFETY: a live client object.
        unsafe {
            assert_eq!(terminal.CurrentName().expect("a name"), NAME);
            assert_eq!(
                terminal.CurrentControlType().expect("a type"),
                UIA_TextControlTypeId
            );
            assert!(terminal.CurrentHasKeyboardFocus().expect("said").as_bool());
        }
        assert!(tool.button("First").is_some());
        assert!(tool.button("Second").is_some());

        let root = root_of(handle(host.hwnd)).expect("the tool asked for it");
        let mut corner = POINT::default();
        // SAFETY: a live window and a point that outlives the call.
        assert!(unsafe { ClientToScreen(handle(host.hwnd), &mut corner) }.as_bool());
        let (left, top) = (f64::from(corner.x), f64::from(corner.y));
        // SAFETY: live providers of this process.
        unsafe {
            let focus = root.GetFocus().expect("the focus");
            assert_eq!(class_of(&focus), CLASS);
            let area = focus.BoundingRectangle().expect("an area");
            assert_eq!(
                (area.left, area.top, area.width, area.height),
                (left, top + 50.0, 100.0, 40.0)
            );
            let hit = root
                .ElementProviderFromPoint(left + 15.0, top + 75.0)
                .expect("an element");
            assert_eq!(class_of(&hit), CLASS, "a point in the grid");
            let hit = root
                .ElementProviderFromPoint(left + 15.0, top + 15.0)
                .expect("an element");
            assert_ne!(class_of(&hit), CLASS, "a point on a button");
        }

        host.run(uia_terminal::lose_keys);
        // SAFETY: a live provider of this process.
        let focus = unsafe { root.GetFocus() }.ok();
        assert_ne!(focus.as_ref().map(class_of), Some(CLASS.to_owned()));
        assert!(tool.terminal().is_some(), "it is still there to read");
    });
}

#[test]
fn text_pattern_2_gives_the_screen_the_caret_and_the_selection() {
    in_time(|| {
        let host = Host::new();
        let _com = Mta::enter();
        host.show(frame(true, 4), true);
        let tool = Tool::new(&host);
        let terminal = tool.terminal().expect("the terminal");
        // SAFETY: live client objects, and a BOOL that outlives the call.
        unsafe {
            let old: IUIAutomationTextPattern = terminal
                .GetCurrentPatternAs(UIA_TextPatternId)
                .expect("TextPattern");
            let all = old.DocumentRange().expect("the document");
            assert_eq!(text_of(&all), "hello you\r\n$ ls");
            assert_eq!(rectangle_numbers(&all), 8, "one rectangle for each row");

            let text = text_pattern(&terminal);
            assert_eq!(
                text.SupportedTextSelection().expect("said"),
                SupportedTextSelection_Multiple
            );
            let rows = text.GetVisibleRanges().expect("the rows");
            assert_eq!(texts_of(&rows), ["hello you", "$ ls"]);
            let selected = text.GetSelection().expect("the selection");
            assert_eq!(texts_of(&selected), ["hello"]);

            let mut active = BOOL(0);
            let caret = text.GetCaretRange(&mut active).expect("the cursor");
            assert!(active.as_bool());
            let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
            assert_eq!(caret.CompareEndpoints(start, &caret, end), Ok(0), "empty");
            assert_eq!(rectangle_numbers(&caret), 4, "a thin caret to follow");
            caret.ExpandToEnclosingUnit(TextUnit_Line).expect("a line");
            assert_eq!(text_of(&caret), "$ ls");

            let you = all
                .FindText(&BSTR::from("YOU"), false, true)
                .expect("found");
            assert_eq!(text_of(&you), "you");
        }

        // Another terminal, with nothing selected: the cursor is given, as an empty range.
        let other = UiaFrame {
            source: 2,
            ..frame(true, 4)
        };
        host.show(other, false);
        // SAFETY: a live client object.
        let selected = unsafe { text_pattern(&terminal).GetSelection() }.expect("the cursor");
        assert_eq!(texts_of(&selected), [""]);
    });
}

#[test]
fn a_tool_reads_while_the_window_thread_is_blocked() {
    in_time(|| {
        let host = Host::new();
        let _com = Mta::enter();
        host.show(frame(true, 4), true);
        let tool = Tool::new(&host);
        let terminal = tool.terminal().expect("the terminal");
        let text = text_pattern(&terminal);

        let (blocked, is_blocked) = channel();
        let (go_on, wait) = channel::<()>();
        host.start(move |_| {
            let _ = blocked.send(());
            let _ = wait.recv();
        });
        is_blocked.recv_timeout(SOON).expect("the thread is busy");
        // SAFETY: live client objects, and a BOOL that outlives the call.
        unsafe {
            let all = text.DocumentRange().expect("the document");
            assert_eq!(text_of(&all), "hello you\r\n$ ls");
            assert_eq!(rectangle_numbers(&all), 8);
            let mut active = BOOL(0);
            assert!(text.GetCaretRange(&mut active).is_ok());
            let selected = text.GetSelection().expect("the selection");
            assert_eq!(texts_of(&selected), ["hello"]);
        }
        go_on.send(()).expect("it was blocked all the time");
    });
}

/// An element from a client in the multithreaded apartment.
struct FromMta(IUIAutomationElement);

// SAFETY: a client object of the multithreaded apartment may be used from any of its threads, and both ends are in it.
unsafe impl Send for FromMta {}

#[implement(IUIAutomationEventHandler, IUIAutomationFocusChangedEventHandler)]
struct Listener(Mutex<Sender<FromMta>>);

impl Listener {
    fn note(&self, sender: Ref<IUIAutomationElement>) {
        if let (Some(element), Ok(events)) = (sender.cloned(), self.0.lock()) {
            let _ = events.send(FromMta(element));
        }
    }
}

impl IUIAutomationEventHandler_Impl for Listener_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
        _event: UIA_EVENT_ID,
    ) -> Result<()> {
        self.note(sender);
        Ok(())
    }
}

impl IUIAutomationFocusChangedEventHandler_Impl for Listener_Impl {
    fn HandleFocusChangedEvent(&self, sender: Ref<IUIAutomationElement>) -> Result<()> {
        self.note(sender);
        Ok(())
    }
}

/// Listens to the terminal's selection event and to every focus event on the desktop.
fn listen(tool: &Tool, terminal: &IUIAutomationElement) -> (Receiver<FromMta>, Receiver<FromMta>) {
    let (selection, selections) = channel();
    let (focus, focuses) = channel();
    let selection: IUIAutomationEventHandler = Listener(Mutex::new(selection)).into();
    let focus: IUIAutomationFocusChangedEventHandler = Listener(Mutex::new(focus)).into();
    // SAFETY: live client objects; UI Automation holds the handlers itself.
    unsafe {
        tool.uia
            .AddAutomationEventHandler(
                UIA_Text_TextSelectionChangedEventId,
                terminal,
                TreeScope_Element,
                None,
                &selection,
            )
            .expect("listens to the selection");
        tool.uia
            .AddFocusChangedEventHandler(None, &focus)
            .expect("listens to the focus");
    }
    (selections, focuses)
}

/// Waits for an event of the terminal; the desktop's other focus events are passed over.
fn arrives(tool: &Tool, terminal: &IUIAutomationElement, events: &Receiver<FromMta>) -> bool {
    while let Ok(FromMta(element)) = events.recv_timeout(SOON) {
        // SAFETY: live client objects.
        let same = unsafe { tool.uia.CompareElements(&element, terminal) };
        if same.is_ok_and(|same| same.as_bool()) {
            return true;
        }
    }
    false
}

#[test]
fn focus_and_selection_events_arrive() {
    in_time(|| {
        let host = Host::new();
        let _com = Mta::enter();
        host.show(frame(false, 4), false);
        let tool = Tool::new(&host);
        let terminal = tool.terminal().expect("the terminal");
        let (selections, focuses) = listen(&tool, &terminal);

        host.show(frame(true, 4), false);
        assert!(
            arrives(&tool, &terminal, &selections),
            "the cursor is told with the focus"
        );
        host.show(frame(true, 5), false);
        assert!(
            arrives(&tool, &terminal, &selections),
            "a move of the cursor is told"
        );
        assert!(arrives(&tool, &terminal, &focuses), "the focus is told");
        // SAFETY: a live client object.
        unsafe { tool.uia.RemoveAllEventHandlers() }.expect("no handler is left");
    });
}

#[test]
fn with_no_terminal_in_front_the_element_is_gone() {
    in_time(|| {
        let host = Host::new();
        let _com = Mta::enter();
        host.show(frame(true, 4), false);
        let tool = Tool::new(&host);
        let terminal = tool.terminal().expect("the terminal");
        // SAFETY: a live client object.
        let all = unsafe { text_pattern(&terminal).DocumentRange() }.expect("the document");

        host.run(uia_terminal::clear);
        assert!(tool.terminal().is_none());
        assert!(tool.button("First").is_some());
        assert!(tool.button("Second").is_some());
        // SAFETY: a live client object of an element that is gone.
        assert!(unsafe { all.GetText(-1) }.is_err(), "a range that was kept");

        host.show(frame(true, 4), false);
        assert!(tool.terminal().is_some());
        assert_eq!(text_of(&all), "hello you\r\n$ ls");
    });
}
