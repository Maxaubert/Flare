//! Flare's change to accesskit_windows (`third_party/accesskit_windows/FLARE-PATCH.md`, issue #70): one element of
//! Flare's own is the last child of the window's root, beside the controls of Slint's tree.
//!
//! Each test owns a window that is never shown and asks its providers directly, on the window's own thread, so no
//! UI Automation client and no message pump is needed.

#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Rect, Role, Tree, TreeId,
    TreeUpdate,
};
use accesskit_windows::{Embedded, SubclassingAdapter, last_child_of_root, root_of, set_embedded};
use flare_win::uia_terminal::{self, UiaFrame};
use flare_win::uia_text::{Rect as CellRect, Screen, ScreenRow, ScreenSource};
use windows::Win32::Foundation::{E_INVALIDARG, HWND, LPARAM, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::UI::Accessibility::{
    IRawElementProviderFragment, IRawElementProviderFragment_Impl, IRawElementProviderFragmentRoot,
    IRawElementProviderSimple, ITextProvider, ITextRangeProvider, NavigateDirection,
    NavigateDirection_FirstChild, NavigateDirection_LastChild, NavigateDirection_NextSibling,
    NavigateDirection_Parent, NavigateDirection_PreviousSibling, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, UIA_NamePropertyId, UIA_TextPatternId, UiaRect,
    UiaRootObjectId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETOBJECT,
    WM_KILLFOCUS, WM_SETFOCUS, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BSTR, ComObject, Error, IUnknown, Interface, Result, implement, w};

const ROOT: NodeId = NodeId(1);
const FIRST: NodeId = NodeId(2);
const GROUP: NodeId = NodeId(3);
const SECOND: NodeId = NodeId(4);
const ICON: NodeId = NodeId(5);

fn named(role: Role, label: &str, bounds: Rect) -> Node {
    let mut node = Node::new(role);
    node.set_label(label);
    node.set_bounds(bounds);
    node
}

/// A button, and a second one (with an icon in it) inside a group that AccessKit leaves out of the tree a tool sees.
fn two_buttons() -> TreeUpdate {
    let mut root = Node::new(Role::Window);
    root.set_bounds(Rect::new(0.0, 0.0, 400.0, 300.0));
    root.set_children(vec![FIRST, GROUP]);
    let mut group = Node::new(Role::GenericContainer);
    group.set_children(vec![SECOND]);
    let mut second = named(Role::Button, "Second", Rect::new(120.0, 10.0, 220.0, 40.0));
    second.set_children(vec![ICON]);
    TreeUpdate {
        nodes: vec![
            (ROOT, root),
            (
                FIRST,
                named(Role::Button, "First", Rect::new(10.0, 10.0, 110.0, 40.0)),
            ),
            (GROUP, group),
            (SECOND, second),
            (
                ICON,
                named(Role::Image, "Icon", Rect::new(125.0, 15.0, 145.0, 35.0)),
            ),
        ],
        tree: Some(Tree::new(ROOT)),
        tree_id: TreeId::ROOT,
        focus: FIRST,
    }
}

/// Gives the tree at the first question, or `None`: Slint sends its tree a moment later.
struct FirstTree(Option<TreeUpdate>);

impl ActivationHandler for FirstTree {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.take()
    }
}

struct NoActions;

impl ActionHandler for NoActions {
    fn do_action(&mut self, _request: ActionRequest) {}
}

/// A window that is never shown, with AccessKit's adapter on it as Slint has.
struct TestWindow {
    hwnd: HWND,
    adapter: Option<SubclassingAdapter>,
    open: bool,
}

impl TestWindow {
    fn new(first_tree: Option<TreeUpdate>) -> Self {
        // SAFETY: a system window class, literal strings and no parameters; without WS_VISIBLE it is never shown.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("Static"),
                w!("flare-uia-embed-test"),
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
        let adapter = SubclassingAdapter::new(hwnd, FirstTree(first_tree), NoActions);
        Self {
            hwnd,
            adapter: Some(adapter),
            open: true,
        }
    }

    fn send(&self, message: u32, lparam: isize) {
        // SAFETY: this test's own window, on the thread that owns it; none of the messages sent carries a pointer.
        unsafe { SendMessageW(self.hwnd, message, None, Some(LPARAM(lparam))) };
    }

    /// What Windows sends when a tool looks at the window.
    fn a_tool_asks(&self) {
        self.send(WM_GETOBJECT, UiaRootObjectId as isize);
    }

    fn root(&self) -> IRawElementProviderFragmentRoot {
        root_of(self.hwnd).expect("a tool has asked for the root")
    }

    fn focus(&self) -> Option<IRawElementProviderFragment> {
        // SAFETY: a live provider of this process.
        unsafe { self.root().GetFocus() }.ok()
    }

    /// The element at a point of the client area.
    fn at(&self, x: i32, y: i32) -> Option<IRawElementProviderFragment> {
        let mut point = POINT { x, y };
        // SAFETY: a live window and a point that outlives the call.
        assert!(unsafe { ClientToScreen(self.hwnd, &mut point) }.as_bool());
        // SAFETY: a live provider of this process.
        unsafe {
            self.root()
                .ElementProviderFromPoint(point.x.into(), point.y.into())
        }
        .ok()
    }

    /// The names of the root's children from the first to the last, then from the last to the first.
    fn children(&self) -> (Vec<String>, Vec<String>) {
        let root = self.root();
        (
            walk(
                &root,
                NavigateDirection_FirstChild,
                NavigateDirection_NextSibling,
            ),
            walk(
                &root,
                NavigateDirection_LastChild,
                NavigateDirection_PreviousSibling,
            ),
        )
    }

    /// Slint sends a change of its tree.
    fn update(&mut self, change: TreeUpdate) {
        let adapter = self.adapter.as_mut().expect("the adapter");
        if let Some(events) = adapter.update_if_active(|| change) {
            events.raise();
        }
    }

    fn destroy(&mut self) {
        if std::mem::replace(&mut self.open, false) {
            // SAFETY: this test's own window, on the thread that owns it.
            unsafe { DestroyWindow(self.hwnd) }.expect("the window goes");
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        self.adapter = None;
        self.destroy();
    }
}

fn step(
    from: &IRawElementProviderFragment,
    direction: NavigateDirection,
) -> Option<IRawElementProviderFragment> {
    // SAFETY: a live provider of this process.
    unsafe { from.Navigate(direction) }.ok()
}

fn walk(
    root: &IRawElementProviderFragmentRoot,
    first: NavigateDirection,
    next: NavigateDirection,
) -> Vec<String> {
    let root: IRawElementProviderFragment = root.cast().expect("the root is a fragment");
    std::iter::successors(step(&root, first), |at| step(at, next))
        .take(10)
        .map(|element| name(&element))
        .collect()
}

/// A control's name. The fake element has no properties, so it is the one without `IRawElementProviderSimple`.
fn name(element: &IRawElementProviderFragment) -> String {
    let Ok(control) = element.cast::<IRawElementProviderSimple>() else {
        return "terminal".to_owned();
    };
    // SAFETY: a live provider of this process.
    let value = unsafe { control.GetPropertyValue(UIA_NamePropertyId) }.expect("a name");
    BSTR::try_from(&value).expect("a text").to_string()
}

fn name_of(element: Option<IRawElementProviderFragment>) -> Option<String> {
    element.as_ref().map(name)
}

/// The same object, whichever of its interfaces is held.
fn same(a: &impl Interface, b: &impl Interface) -> bool {
    a.cast::<IUnknown>().expect("an object") == b.cast::<IUnknown>().expect("an object")
}

/// A stand-in for the terminal's element. It keeps the window as a number, so any thread may hold it.
#[implement(IRawElementProviderFragment)]
struct FakeElement {
    hwnd: isize,
}

impl IRawElementProviderFragment_Impl for FakeElement_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        if direction == NavigateDirection_Parent {
            root_of(handle(self.hwnd)).ok_or_else(Error::empty)?.cast()
        } else if direction == NavigateDirection_PreviousSibling {
            last_child_of_root(handle(self.hwnd)).ok_or_else(Error::empty)
        } else {
            Err(Error::empty())
        }
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        Ok(UiaRect::default())
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }

    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        root_of(handle(self.hwnd)).ok_or_else(Error::empty)
    }
}

fn handle(hwnd: isize) -> HWND {
    HWND(hwnd as *mut _)
}

struct Fake {
    hwnd: isize,
    element: ComObject<FakeElement>,
    there: AtomicBool,
    has_keys: AtomicBool,
    covers: AtomicBool,
    /// Every call takes the locks it may not be called under.
    takes_the_locks: AtomicBool,
    calls: AtomicUsize,
    /// How often it heard that the root was told to have the focus.
    focus_told: AtomicUsize,
}

impl Fake {
    /// The element of this window, there, without the keyboard, and over every point.
    fn in_window(window: &TestWindow) -> Arc<Self> {
        let hwnd = window.hwnd.0 as isize;
        let fake = Arc::new(Self {
            hwnd,
            element: ComObject::new(FakeElement { hwnd }),
            there: AtomicBool::new(true),
            has_keys: AtomicBool::new(false),
            covers: AtomicBool::new(true),
            takes_the_locks: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            focus_told: AtomicUsize::new(0),
        });
        let embedded: Arc<dyn Embedded> = fake.clone();
        set_embedded(window.hwnd, Some(embedded));
        fake
    }

    fn called(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.takes_the_locks.load(Ordering::SeqCst) {
            // The registry's lock.
            let _ = root_of(handle(self.hwnd));
            // The tree's lock for writing: AccessKit notes the window's focus in the tree.
            // SAFETY: this test's own window, on the thread that owns it; the message carries no pointer.
            unsafe { SendMessageW(handle(self.hwnd), WM_KILLFOCUS, None, None) };
        }
    }
}

impl Embedded for Fake {
    fn fragment(&self) -> Option<IRawElementProviderFragment> {
        self.called();
        self.there
            .load(Ordering::SeqCst)
            .then(|| self.element.to_interface())
    }

    fn has_focus(&self) -> bool {
        self.called();
        self.has_keys.load(Ordering::SeqCst)
    }

    fn contains(&self, _x: f64, _y: f64) -> bool {
        self.called();
        self.covers.load(Ordering::SeqCst)
    }

    fn focus_told(&self) {
        self.called();
        self.focus_told.fetch_add(1, Ordering::SeqCst);
    }
}

fn some(name: &str) -> Option<String> {
    Some(name.to_owned())
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn no_root_before_a_tool_asks() {
    let window = TestWindow::new(Some(two_buttons()));
    let fake = Fake::in_window(&window);
    assert!(root_of(window.hwnd).is_none());
    assert!(last_child_of_root(window.hwnd).is_none());
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0, "nothing asked for it");
    window.a_tool_asks();
    assert!(root_of(window.hwnd).is_some());
    assert_eq!(name_of(last_child_of_root(window.hwnd)), some("Second"));
}

#[test]
fn the_embedded_element_is_the_last_child_and_the_controls_stay() {
    let window = TestWindow::new(Some(two_buttons()));
    let fake = Fake::in_window(&window);
    window.a_tool_asks();
    let (forward, backward) = window.children();
    assert_eq!(forward, names(&["First", "Second", "terminal"]));
    assert_eq!(backward, names(&["terminal", "Second", "First"]));

    let root: IRawElementProviderFragment = window.root().cast().expect("a fragment");
    let last = step(&root, NavigateDirection_LastChild).expect("a last child");
    assert!(same(&last, &fake.element.to_interface::<IUnknown>()));
    let parent = step(&last, NavigateDirection_Parent).expect("a parent");
    assert!(same(&parent, &root));

    // A control inside a control has no such neighbour.
    let second = step(&last, NavigateDirection_PreviousSibling).expect("the second button");
    let icon = step(&second, NavigateDirection_LastChild).expect("its icon");
    assert_eq!(name(&icon), "Icon");
    assert!(step(&icon, NavigateDirection_NextSibling).is_none());
    assert!(step(&icon, NavigateDirection_FirstChild).is_none());
    assert!(step(&root, NavigateDirection_NextSibling).is_none());
}

#[test]
fn the_element_is_there_before_and_after_slints_tree_arrives() {
    let mut window = TestWindow::new(None);
    let _fake = Fake::in_window(&window);
    window.a_tool_asks();
    let early_root = window.root();
    assert_eq!(
        window.children(),
        (names(&["terminal"]), names(&["terminal"]))
    );

    window.update(two_buttons());
    let all = names(&["First", "Second", "terminal"]);
    assert_eq!(window.children().0, all);
    // A tool may keep the root it got first.
    let kept = walk(
        &early_root,
        NavigateDirection_FirstChild,
        NavigateDirection_NextSibling,
    );
    assert_eq!(kept, all);
}

#[test]
fn the_embedded_element_has_the_focus_only_when_it_says_so() {
    let window = TestWindow::new(Some(two_buttons()));
    let fake = Fake::in_window(&window);
    window.send(WM_SETFOCUS, 0);
    window.a_tool_asks();
    assert_eq!(name_of(window.focus()), some("First"));
    fake.has_keys.store(true, Ordering::SeqCst);
    assert_eq!(name_of(window.focus()), some("terminal"));
    fake.there.store(false, Ordering::SeqCst);
    assert_eq!(name_of(window.focus()), some("First"));
}

#[test]
fn the_element_hears_when_the_root_is_told_to_have_the_focus() {
    let mut window = TestWindow::new(None);
    let fake = Fake::in_window(&window);
    let told = || fake.focus_told.load(Ordering::SeqCst);
    window.send(WM_SETFOCUS, 0);
    window.a_tool_asks();
    assert_eq!(told(), 0, "no event yet");

    // Slint's tree arrives, with no control that has the focus.
    window.update(TreeUpdate {
        focus: ROOT,
        ..two_buttons()
    });
    assert_eq!(told(), 1);
    window.send(WM_ENTERSIZEMOVE, 0);
    assert_eq!(told(), 1, "nothing has the focus during the move");
    window.send(WM_EXITSIZEMOVE, 0);
    assert_eq!(told(), 2);

    // A control has the focus: the element does not talk over it.
    window.update(TreeUpdate {
        focus: FIRST,
        ..two_buttons()
    });
    window.send(WM_ENTERSIZEMOVE, 0);
    window.send(WM_EXITSIZEMOVE, 0);
    assert_eq!(told(), 2);
}

#[test]
fn a_control_over_the_element_wins_the_hit_test() {
    let window = TestWindow::new(Some(two_buttons()));
    let fake = Fake::in_window(&window);
    window.a_tool_asks();
    assert_eq!(name_of(window.at(20, 20)), some("First"));
    assert_eq!(name_of(window.at(200, 20)), some("Second"));
    assert_eq!(name_of(window.at(200, 200)), some("terminal"));
    fake.covers.store(false, Ordering::SeqCst);
    let under = window.at(200, 200).expect("the root itself");
    assert!(same(&under, &window.root()));
}

#[test]
fn no_embedded_element_leaves_the_tree_as_it_was() {
    let as_it_was = |window: &TestWindow| {
        assert_eq!(
            window.children(),
            (names(&["First", "Second"]), names(&["Second", "First"]))
        );
        assert!(window.focus().is_none());
        assert!(same(
            &window.at(200, 200).expect("the root"),
            &window.root()
        ));
    };
    let window = TestWindow::new(Some(two_buttons()));
    window.a_tool_asks();
    as_it_was(&window);

    // Given, but not there now.
    let fake = Fake::in_window(&window);
    fake.has_keys.store(true, Ordering::SeqCst);
    fake.there.store(false, Ordering::SeqCst);
    as_it_was(&window);

    // Taken away again.
    fake.there.store(true, Ordering::SeqCst);
    set_embedded(window.hwnd, None);
    as_it_was(&window);
    assert_eq!(Arc::strong_count(&fake), 1);
}

#[test]
fn the_element_is_never_asked_under_a_lock() {
    // A lock held here would stop the thread for good, so it is not the test's own.
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let window = TestWindow::new(Some(TreeUpdate {
            focus: ROOT,
            ..two_buttons()
        }));
        let fake = Fake::in_window(&window);
        fake.has_keys.store(true, Ordering::SeqCst);
        window.a_tool_asks();
        fake.takes_the_locks.store(true, Ordering::SeqCst);
        let answers = (
            window.children().0,
            name_of(window.focus()),
            name_of(window.at(200, 200)),
        );
        window.send(WM_SETFOCUS, 0);
        let _ = done.send((answers, fake.focus_told.load(Ordering::SeqCst)));
    });
    let (answers, focus_told) = wait
        .recv_timeout(Duration::from_secs(20))
        .expect("the element was asked with a lock held");
    assert_eq!(answers.0, names(&["First", "Second", "terminal"]));
    assert_eq!(answers.1, some("terminal"));
    assert_eq!(answers.2, some("terminal"));
    assert_eq!(focus_told, 1);
}

/// A text field with "abc" in it, as Slint gives one.
fn a_text_field() -> TreeUpdate {
    let mut root = Node::new(Role::Window);
    root.set_children(vec![FIRST]);
    let mut field = named(Role::TextInput, "Find", Rect::new(10.0, 10.0, 110.0, 40.0));
    field.set_children(vec![SECOND]);
    let mut run = Node::new(Role::TextRun);
    run.set_value("abc");
    run.set_character_lengths([1, 1, 1]);
    TreeUpdate {
        nodes: vec![(ROOT, root), (FIRST, field), (SECOND, run)],
        tree: Some(Tree::new(ROOT)),
        tree_id: TreeId::ROOT,
        focus: FIRST,
    }
}

/// The real terminal's screen: one row, "ls".
struct OneRow;

impl ScreenSource for OneRow {
    fn read(&self) -> Option<Screen> {
        Some(Screen {
            cols: 2,
            rows: vec![ScreenRow {
                text: "ls".to_owned(),
                offsets: vec![0, 1, 2],
                wrapped: false,
            }],
            ..Screen::default()
        })
    }
}

/// The range of an element's whole text.
fn all_text(element: &IRawElementProviderFragment) -> ITextRangeProvider {
    let element: IRawElementProviderSimple = element.cast().expect("an element");
    // SAFETY: live providers of this process.
    unsafe {
        let text: ITextProvider = element
            .GetPatternProvider(UIA_TextPatternId)
            .expect("a text")
            .cast()
            .expect("TextPattern");
        text.DocumentRange().expect("the document")
    }
}

#[test]
fn a_text_field_refuses_a_range_of_the_terminal() {
    let window = TestWindow::new(Some(a_text_field()));
    let frame = UiaFrame {
        source: 1,
        keys: false,
        caret: None,
        selection: 0,
        grid: CellRect {
            x: 0,
            y: 50,
            w: 20,
            h: 20,
        },
        cell_h: 20,
        columns: vec![0, 10, 20],
    };
    uia_terminal::update(window.hwnd.0 as isize, frame, || Arc::new(OneRow));
    window.a_tool_asks();
    let root: IRawElementProviderFragment = window.root().cast().expect("a fragment");
    let field = all_text(&step(&root, NavigateDirection_FirstChild).expect("the field"));
    let terminal = all_text(&step(&root, NavigateDirection_LastChild).expect("the terminal"));
    let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
    let refused = Some(E_INVALIDARG);
    // SAFETY: live providers of this process.
    unsafe {
        assert_eq!(field.Compare(&terminal).err().map(|e| e.code()), refused);
        let compared = field.CompareEndpoints(start, &terminal, start);
        assert_eq!(compared.err().map(|e| e.code()), refused);
        let moved = field.MoveEndpointByRange(start, &terminal, start);
        assert_eq!(moved.err().map(|e| e.code()), refused);

        // Its own ranges work as before.
        let copy = field.Clone().expect("a copy");
        assert!(field.Compare(&copy).expect("compared").as_bool());
        assert_eq!(field.CompareEndpoints(start, &copy, end), Ok(-1));
        field.MoveEndpointByRange(start, &copy, end).expect("moved");
        assert_eq!(field.CompareEndpoints(start, &copy, end), Ok(0));
    }
}

#[test]
fn a_destroyed_window_is_forgotten() {
    let mut window = TestWindow::new(Some(two_buttons()));
    let fake = Fake::in_window(&window);
    window.a_tool_asks();
    assert!(root_of(window.hwnd).is_some());
    // AccessKit's adapter is still there, so only the window's end can clear the entry.
    window.destroy();
    assert!(root_of(window.hwnd).is_none());
    assert!(last_child_of_root(window.hwnd).is_none());
    assert_eq!(Arc::strong_count(&fake), 1);
}

#[test]
fn an_adapter_that_goes_before_its_window_is_forgotten() {
    let mut window = TestWindow::new(Some(two_buttons()));
    let fake = Fake::in_window(&window);
    window.a_tool_asks();
    window.adapter = None;
    assert!(root_of(window.hwnd).is_none());
    assert_eq!(Arc::strong_count(&fake), 1);
}
