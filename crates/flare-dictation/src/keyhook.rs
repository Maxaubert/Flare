//! The low-level keyboard hook thread (Task 19). Ported from Prism Terminal's `src/main/hook/appHelper.ps1`
//! at e5848cb (D6: native, on its own thread, not a PowerShell helper).
//!
//! PRIVACY: the hook reads only the keys the owner names (the dictation binding), says only "another key"
//! (never which) while one of them is down, and, only while the session picker is open (or Esc alone while a
//! recording is live), the digits 1 to 9 and Esc. It swallows nothing else, ever. It is never installed under `--e2e` (the app does not call
//! `KeyHook::start` there; N16 feeds helper lines through the test seam), and no test here installs it.
//!
//! ONE HOOK FOR EVERY COPY OF THE APP: a hook installs only while this process holds the lock file
//! `%TEMP%\Flare-dictation-key.lock` (opened with no sharing; Windows closes it when the process ends).
//! The first copy started owns the key, a later one reports `Waiting` and takes over within the 500 ms poll
//! when the first lets go. A copy that runs where no keyboard is (session 0, a hidden desktop) never takes it.
//!
//! READY IS NOT ENOUGH: a hook that is in can still hear nothing (issue 492), so the thread's timer checks that the
//! binding's keys arrive and puts the hook in again (`keywatch.rs`).

// Off Windows the hook is `macos/keyhook.rs` (port phase 7); some of the Windows half's imports go unused there.
#![cfg_attr(not(windows), allow(unused_imports))]
use crate::keyfeed::{code_of_vk, vk_of_code, HookEvent};
#[cfg(windows)]
use crate::keywatch::{Front, Sys, Verdict, Watch};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

#[cfg(windows)]
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE, LPARAM, LRESULT, WPARAM,
};
#[cfg(windows)]
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
#[cfg(windows)]
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
#[cfg(windows)]
use windows_sys::Win32::System::SystemInformation::GetTickCount;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, OpenProcess,
    OpenProcessToken, SetThreadPriority, PROCESS_QUERY_LIMITED_INFORMATION,
    THREAD_PRIORITY_HIGHEST,
};
#[cfg(windows)]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, LASTINPUTINFO,
};
#[cfg(windows)]
use windows_sys::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PeekMessageW,
    PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT,
    MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER,
};

/// The lock file's name, in the folder `KeyHook::start` is given (`%TEMP%` in the app).
pub const LOCK_NAME: &str = "Flare-dictation-key.lock";

/// An unassigned virtual key: what AutoHotkey sends to keep the Start menu shut.
const MASK_VK: u16 = 0xe8;
const VK_LCTRL: u16 = 0xa2;
const VK_RCTRL: u16 = 0xa3;
const VK_CTRL: u16 = 0x11;
const VK_LWIN: u16 = 0x5b;
const VK_RWIN: u16 = 0x5c;
const VK_ESC: u16 = 0x1b;
const VK_SHIFT: u16 = 0x10;
const VK_MENU: u16 = 0x12;
const VK_LSHIFT: u16 = 0xa0;
const VK_RSHIFT: u16 = 0xa1;
const VK_LMENU: u16 = 0xa4;
const VK_RMENU: u16 = 0xa5;

/// The modifier families a binding may name: a family counts as held when any of its keys is.
const FAMILIES: [&[u16]; 4] = [
    &[VK_LCTRL, VK_RCTRL, VK_CTRL],
    &[VK_LSHIFT, VK_RSHIFT, VK_SHIFT],
    &[VK_LMENU, VK_RMENU, VK_MENU],
    &[VK_LWIN, VK_RWIN],
];

/// What the owner has switched on for the hook: the picker, a live recording, the Start-menu mask.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    /// The session picker is open: digits 1 to 9 and Esc are reported and swallowed.
    pub pick: bool,
    /// A recording is live: Esc is reported and swallowed, so it can cancel.
    pub rec: bool,
    /// Mask the Start menu on a Win up after Ctrl+Win.
    pub mask: bool,
}

/// What the hook remembers between keys: the binding keys held, and the Win and Ctrl rule's flags.
#[derive(Debug, Default)]
pub struct HookState {
    down: HashSet<u16>,
    win_down: bool,
    ctrl_with_win: bool,
    /// Keys whose down was swallowed: their repeats and their up are swallowed with them.
    swallowed: HashSet<u16>,
    /// A bound Alt went down and no other key has gone down since: only then does its up open the
    /// window menu, so only then is the mask sent (an AltGr character or Alt+Tab needs none).
    alt_alone: bool,
}

impl HookState {
    /// Forget everything held (the hook was removed).
    pub fn reset(&mut self) {
        self.down.clear();
        self.win_down = false;
        self.ctrl_with_win = false;
        self.swallowed.clear();
        self.alt_alone = false;
    }
}

fn is_ctrl(vk: u16) -> bool {
    matches!(vk, VK_LCTRL | VK_RCTRL | VK_CTRL)
}

fn is_win(vk: u16) -> bool {
    matches!(vk, VK_LWIN | VK_RWIN)
}

fn is_digit_key(vk: u16) -> bool {
    (0x31..=0x39).contains(&vk) || (0x61..=0x69).contains(&vk)
}

/// A key that is no modifier: the one a chord such as Ctrl+Shift+D or F9 ends in.
fn is_plain_binding_key(vk: u16) -> bool {
    !FAMILIES.iter().any(|f| f.contains(&vk))
}

/// True when every modifier family the binding names has a key held (a binding with none is always held).
fn binding_held(s: &HookState, keys: &HashSet<u16>) -> bool {
    FAMILIES
        .iter()
        .filter(|f| f.iter().any(|k| keys.contains(k)))
        .all(|f| f.iter().any(|k| s.down.contains(k)))
}

fn is_alt(vk: u16) -> bool {
    matches!(vk, VK_LMENU | VK_RMENU | VK_MENU)
}

/// A Ctrl, Alt (AltGr is Ctrl+Alt), Shift or Win the binding does not name is physically down: the key
/// is then part of a chord or a typed character in another app.
///
/// `altgr_ctrl_ok` excuses the Ctrl the system injects around a bound Right Alt, and only while that Alt
/// is really held (`alt_held`): it is for Esc alone. A picker digit keeps counting Ctrl as foreign, so
/// Ctrl+2 in a browser and AltGr+2 ('@') stay the app's.
fn foreign_modifier_down(
    keys: &HashSet<u16>,
    is_down: &dyn Fn(u16) -> bool,
    altgr_ctrl_ok: bool,
    alt_held: bool,
) -> bool {
    [
        (VK_CTRL, FAMILIES[0]),
        (VK_SHIFT, FAMILIES[1]),
        (VK_MENU, FAMILIES[2]),
        (VK_LWIN, FAMILIES[3]),
    ]
    .iter()
    .any(|(generic, family)| {
        // AltGr layouts: the system injects a Left Ctrl around every Right Alt, so a binding that names
        // Right Alt (or Alt in general) does not count Ctrl as foreign (NEW-C).
        let altgr_ctrl = altgr_ctrl_ok
            && alt_held
            && *generic == VK_CTRL
            && (keys.contains(&VK_RMENU) || keys.contains(&VK_MENU));
        !altgr_ctrl
            && !family.iter().any(|k| keys.contains(k))
            && (is_down(*generic) || (*generic == VK_LWIN && is_down(VK_RWIN)))
    })
}

fn ctrl_held(s: &HookState) -> bool {
    s.down.contains(&VK_LCTRL) || s.down.contains(&VK_RCTRL)
}

/// The pure body of Prism Terminal's `Cb`. Returns the event to send (a binding down carries `front: None`;
/// the callback fills in the front window's process), whether to swallow the key, and whether to send the
/// Start-menu mask (a Win up after Ctrl+Win, with masking on).
pub fn decide(
    vk: u16,
    down: bool,
    s: &mut HookState,
    keys: &HashSet<u16>,
    pick: bool,
    mask: bool,
) -> (Option<HookEvent>, bool, bool) {
    decide_with(
        vk,
        down,
        s,
        keys,
        Flags {
            pick,
            rec: false,
            mask,
        },
        &|_| false,
    )
}

/// `decide` with every switch and the system's view of the modifiers (`is_down`, a virtual key in, true when
/// physically held out: `GetAsyncKeyState` in the hook, a closure in a test).
pub fn decide_with(
    vk: u16,
    down: bool,
    s: &mut HookState,
    keys: &HashSet<u16>,
    flags: Flags,
    is_down: &dyn Fn(u16) -> bool,
) -> (Option<HookEvent>, bool, bool) {
    let Flags { pick, rec, mask } = flags;
    if vk == MASK_VK {
        return (None, false, false);
    }
    let mut send_mask = false;
    if is_win(vk) {
        if down && !s.win_down {
            s.win_down = true;
            s.ctrl_with_win = ctrl_held(s);
        } else if !down {
            let used = s.ctrl_with_win || ctrl_held(s);
            s.win_down = false;
            if mask && used {
                send_mask = true;
            }
        }
    } else if is_ctrl(vk) && down && s.win_down {
        s.ctrl_with_win = true;
    }
    // Alt let go after the binding named it: the window menu must not open on that up, unless another key
    // went down in between (then the menu was never going to open).
    if is_alt(vk) && keys.contains(&vk) {
        if down {
            if !s.down.contains(&vk) {
                s.alt_alone = true;
            }
        } else if std::mem::take(&mut s.alt_alone) {
            send_mask = true;
        }
    } else if down && !keys.contains(&vk) {
        s.alt_alone = false;
    }
    if keys.contains(&vk) {
        // The binding's own non-modifier key (F9, the D of Ctrl+Shift+D) is the app's no more while the
        // whole binding is held: it must not reach the shell (^D) or the app in front. Its repeats and
        // its up go with it.
        let mut swallow = false;
        if down {
            let first = s.down.insert(vk);
            if is_plain_binding_key(vk) && (binding_held(s, keys) || s.swallowed.contains(&vk)) {
                swallow = true;
                s.swallowed.insert(vk);
            }
            if first {
                if let Some(code) = code_of_vk(vk) {
                    return (
                        Some(HookEvent::Key {
                            down: true,
                            code,
                            front: None,
                        }),
                        swallow,
                        send_mask,
                    );
                }
            }
        } else {
            s.down.remove(&vk);
            swallow = s.swallowed.remove(&vk);
            if let Some(code) = code_of_vk(vk) {
                return (
                    Some(HookEvent::Key {
                        down: false,
                        code,
                        front: None,
                    }),
                    swallow,
                    send_mask,
                );
            }
        }
        return (None, swallow, send_mask);
    }
    // A modifier the binding does not name, physically down: the key is part of a chord or a typed
    // character (AltGr+2 is '@') in whatever app is in front, not the picker's.
    let alt_held = s.down.iter().any(|k| matches!(*k, VK_RMENU | VK_MENU));
    let foreign = |for_esc: bool| foreign_modifier_down(keys, is_down, for_esc, alt_held);
    if down {
        if pick && is_digit_key(vk) && !foreign(false) {
            let n = if vk >= 0x61 { vk - 0x60 } else { vk - 0x30 };
            s.swallowed.insert(vk);
            return (Some(HookEvent::Digit(n as u8)), true, send_mask);
        }
        if (pick || rec) && vk == VK_ESC && !foreign(true) {
            s.swallowed.insert(vk);
            return (Some(HookEvent::Esc), true, send_mask);
        }
        if !s.down.is_empty() {
            // Shift or Alt added to a held Ctrl+Win is a modifier, said as one (never which).
            let ev = if is_plain_binding_key(vk) {
                HookEvent::Other
            } else {
                HookEvent::Extra
            };
            return (Some(ev), false, send_mask);
        }
    } else {
        let was = s.swallowed.remove(&vk);
        if was
            || ((pick && is_digit_key(vk) && !foreign(false))
                || ((pick || rec) && vk == VK_ESC && !foreign(true)))
        {
            return (None, true, send_mask);
        }
    }
    (None, false, send_mask)
}

/// The line a binding of modifiers only needs right after one of its keys' first down: `Extra` when a modifier the
/// binding does not name is already physically down (Shift held, then Ctrl+Win), so the chord is not alone. The
/// hook sends it after the down; `decide_with` has already updated `s`.
pub fn extra_after(
    ev: &Option<HookEvent>,
    s: &HookState,
    keys: &HashSet<u16>,
    is_down: &dyn Fn(u16) -> bool,
) -> Option<HookEvent> {
    let Some(HookEvent::Key {
        down: true, code, ..
    }) = ev
    else {
        return None;
    };
    if keys.iter().any(|k| is_plain_binding_key(*k)) || !keys.contains(&vk_of_code(code)?) {
        return None;
    }
    let alt_held = s.down.iter().any(|k| matches!(*k, VK_RMENU | VK_MENU));
    foreign_modifier_down(keys, is_down, true, alt_held).then_some(HookEvent::Extra)
}

/// The keys the hook holds down although the system says they are up: a key-up an elevated window or the
/// UAC prompt swallowed (L34). Each is forgotten and answered with the up the hook never saw.
pub fn lost_ups(s: &mut HookState, is_down: impl Fn(u16) -> bool) -> Vec<HookEvent> {
    let gone: Vec<u16> = s.down.iter().copied().filter(|vk| !is_down(*vk)).collect();
    let mut out = Vec::new();
    for vk in gone {
        s.down.remove(&vk);
        s.swallowed.remove(&vk);
        if let Some(code) = code_of_vk(vk) {
            out.push(HookEvent::Key {
                down: false,
                code,
                front: None,
            });
        }
    }
    out
}

/// True when the system reports the virtual key physically down right now.
#[cfg(windows)]
fn system_key_down(vk: u16) -> bool {
    // SAFETY: GetAsyncKeyState takes a plain virtual-key value and keeps nothing.
    (unsafe { GetAsyncKeyState(vk as i32) } as u16) & 0x8000 != 0
}

/// How often the hook thread re-checks the keys it holds.
#[cfg(windows)]
const SWEEP_MS: u32 = 250;
/// Open the lock file with no sharing. Held until the returned file drops (or the process ends).
#[cfg(windows)]
pub fn take_lock(dir: &Path) -> io::Result<File> {
    let _ = std::fs::create_dir_all(dir);
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join(LOCK_NAME))
}

/// True when the error means another holder has the lock (a sharing or lock violation).
#[cfg(windows)]
fn is_busy(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32) | Some(33))
}

/// What the owner sets from outside the hook thread.
#[derive(Default)]
#[cfg(windows)]
struct Shared {
    keys: Mutex<HashSet<u16>>,
    mask: AtomicBool,
    pick: AtomicBool,
    rec: AtomicBool,
}

/// The state the hook callback reads: one hook per process (the lock file guarantees it).
#[cfg(windows)]
struct Active {
    shared: Arc<Shared>,
    state: HookState,
    tx: Sender<HookEvent>,
    watch: Watch,
}

#[cfg(windows)]
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

#[cfg(windows)]
fn lock_active() -> MutexGuard<'static, Option<Active>> {
    ACTIVE.lock().unwrap_or_else(|p| p.into_inner())
}

/// The process in front, from the foreground window or (when Windows names none, as it can for a moment
/// while the shell's own windows take the keys) the foreground thread's active window. `root_pid` resolves a
/// window to its root owner's process, so a popup, a child or an owned window counts as the app that owns it.
/// `None` when neither names a window, or the window names no process.
#[cfg_attr(not(windows), allow(dead_code))]
fn front_of<W: Copy>(
    foreground: Option<W>,
    active: Option<W>,
    root_pid: impl Fn(W) -> u32,
) -> Option<u32> {
    let w = foreground.or(active)?;
    let pid = root_pid(w);
    (pid != 0).then_some(pid)
}

#[cfg(windows)]
fn front_pid() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetGUIThreadInfo, GA_ROOTOWNER, GUITHREADINFO,
    };
    let some = |w: windows_sys::Win32::Foundation::HWND| (!w.is_null()).then_some(w);
    // SAFETY: GetForegroundWindow takes nothing and returns a plain handle value.
    let foreground = some(unsafe { GetForegroundWindow() });
    let active = if foreground.is_some() {
        None
    } else {
        // SAFETY: `info` is a local, zeroed and sized as the call requires; thread 0 is the foreground one.
        unsafe {
            let mut info: GUITHREADINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
            if GetGUIThreadInfo(0, &mut info) != 0 {
                some(info.hwndActive)
            } else {
                None
            }
        }
    };
    front_of(foreground, active, |w| {
        // SAFETY: both calls take a window handle value and an out pointer to a local; no handle is kept.
        unsafe {
            let root = GetAncestor(w, GA_ROOTOWNER);
            let w = if root.is_null() { w } else { root };
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(w, &mut pid);
            pid
        }
    })
}

#[cfg(windows)]
fn send_mask_keys() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: MASK_VK,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [key(0), key(KEYEVENTF_KEYUP)];
    // SAFETY: `inputs` is two fully initialised INPUT structs and the size passed is their type's.
    unsafe {
        SendInput(2, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(windows)]
unsafe extern "system" fn hook_proc(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n >= 0 && l != 0 {
        // SAFETY: for WH_KEYBOARD_LL with n >= 0, `l` points to a KBDLLHOOKSTRUCT valid for this call.
        let vk = unsafe { (*(l as *const KBDLLHOOKSTRUCT)).vkCode } as u16;
        let msg = w as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let verdict = std::panic::catch_unwind(|| {
            let mut guard = lock_active();
            let Some(a) = guard.as_mut() else {
                return (false, false);
            };
            let keys = a.shared.keys.lock().unwrap_or_else(|p| p.into_inner());
            a.watch.on_key(vk, down, keys.contains(&vk), tick());
            let (ev, swallow, send_mask) = decide_with(
                vk,
                down,
                &mut a.state,
                &keys,
                Flags {
                    pick: a.shared.pick.load(Ordering::Relaxed),
                    rec: a.shared.rec.load(Ordering::Relaxed),
                    mask: a.shared.mask.load(Ordering::Relaxed),
                },
                &system_key_down,
            );
            let extra = extra_after(&ev, &a.state, &keys, &system_key_down);
            drop(keys);
            if let Some(mut ev) = ev {
                if let HookEvent::Key {
                    down: true, front, ..
                } = &mut ev
                {
                    *front = front_pid();
                }
                let _ = a.tx.send(ev);
            }
            if let Some(extra) = extra {
                let _ = a.tx.send(extra);
            }
            (swallow, send_mask)
        });
        if let Ok((swallow, send_mask)) = verdict {
            if send_mask {
                send_mask_keys();
            }
            if swallow {
                return 1;
            }
        }
    }
    // SAFETY: the hook handle argument is ignored by the system; the rest are this callback's own arguments.
    unsafe { CallNextHookEx(std::ptr::null_mut(), n, w, l) }
}

/// What the thread does once it holds the lock.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
#[cfg(windows)]
enum Mode {
    Install,
    WaitOnly,
    FailInstall,
}

/// How long the lock wait sleeps between looks at `wanted`, so `stop` never waits out a whole poll.
#[cfg(windows)]
const WAIT_SLICE: Duration = Duration::from_millis(20);
/// The lock poll (PT: 500 ms), made of `WAIT_SLICE`s.
#[cfg(windows)]
const WAIT_SLICES: u32 = 25;

/// The running hook: a thread that takes the lock, installs the hook and pumps messages.
#[cfg(windows)]
pub struct KeyHook {
    thread: Option<JoinHandle<()>>,
    tid: Arc<AtomicU32>,
    wanted: Arc<AtomicBool>,
    shared: Arc<Shared>,
}

#[cfg(windows)]
impl KeyHook {
    /// Start the thread: take the lock (a 500 ms poll, `Waiting` while another copy holds it), install
    /// `WH_KEYBOARD_LL`, say `Ready` or `Failed`, then pump messages until stopped.
    pub fn start(lock_dir: PathBuf, tx: Sender<HookEvent>) -> Self {
        Self::spawn(lock_dir, tx, Mode::Install)
    }

    /// Test seam: take the lock like `start` but never install the hook (so a test can watch the wait).
    #[cfg(test)]
    fn start_waiting_only(lock_dir: PathBuf, tx: Sender<HookEvent>) -> Self {
        Self::spawn(lock_dir, tx, Mode::WaitOnly)
    }

    /// Test seam: take the lock and act as if `SetWindowsHookExW` failed (nothing is installed).
    #[cfg(test)]
    fn start_failing_install(lock_dir: PathBuf, tx: Sender<HookEvent>) -> Self {
        Self::spawn(lock_dir, tx, Mode::FailInstall)
    }

    fn spawn(lock_dir: PathBuf, tx: Sender<HookEvent>, mode: Mode) -> Self {
        let tid = Arc::new(AtomicU32::new(0));
        let wanted = Arc::new(AtomicBool::new(true));
        let shared = Arc::new(Shared::default());
        let t = {
            let (tid, wanted, shared) = (tid.clone(), wanted.clone(), shared.clone());
            std::thread::Builder::new()
                .name("flare-keyhook".into())
                .spawn(move || run(lock_dir, tx, mode, &tid, &wanted, shared))
                .ok()
        };
        KeyHook {
            thread: t,
            tid,
            wanted,
            shared,
        }
    }

    /// The binding's virtual keys (either side of a modifier).
    pub fn keys(&self, vks: Vec<u16>) {
        *self.shared.keys.lock().unwrap_or_else(|p| p.into_inner()) = vks.into_iter().collect();
    }

    /// Mask the Start menu on a Win up after Ctrl+Win.
    pub fn mask(&self, on: bool) {
        self.shared.mask.store(on, Ordering::Relaxed);
    }

    /// Report and swallow digits 1 to 9 and Esc (the session picker is open).
    pub fn pick(&self, on: bool) {
        self.shared.pick.store(on, Ordering::Relaxed);
    }

    /// Report and swallow Esc while a recording is live, so Esc cancels it from any app.
    pub fn rec(&self, on: bool) {
        self.shared.rec.store(on, Ordering::Relaxed);
    }

    /// True while the thread runs. A thread that died is the owner's cue to report `Failed` and re-arm.
    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Remove the hook, let the lock go and end the thread: `WM_QUIT` is posted until it ends (40 x 50 ms),
    /// because its queue may not exist the first moment.
    pub fn stop(mut self) {
        self.wanted.store(false, Ordering::SeqCst);
        let Some(t) = self.thread.take() else { return };
        for _ in 0..40 {
            if t.is_finished() {
                break;
            }
            let tid = self.tid.load(Ordering::SeqCst);
            if tid != 0 {
                // SAFETY: posting a message to a thread id by value; a stale id only fails.
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if t.is_finished() {
            let _ = t.join();
        }
    }
}

#[cfg(windows)]
impl Drop for KeyHook {
    fn drop(&mut self) {
        // A hook dropped without `stop` still ends its thread (the thread checks `wanted` while waiting
        // and the quit below ends the pump); it never blocks the dropper.
        self.wanted.store(false, Ordering::SeqCst);
        let tid = self.tid.load(Ordering::SeqCst);
        if tid != 0 {
            // SAFETY: as in `stop`.
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
    }
}

#[cfg(windows)]
fn run(
    lock_dir: PathBuf,
    tx: Sender<HookEvent>,
    mode: Mode,
    tid: &AtomicU32,
    wanted: &AtomicBool,
    shared: Arc<Shared>,
) {
    // A message queue must exist before anyone can post to this thread.
    // SAFETY: PeekMessageW with a zeroed MSG out parameter creates the queue; nothing is removed.
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        tid.store(GetCurrentThreadId(), Ordering::SeqCst);
        // Windows skips a hook that answers late and in the end takes it out: a PC busy with a build must not hold
        // this thread back. It sleeps between keys.
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    if mode == Mode::Install && !has_keyboard() {
        // A hook here goes in and hears nothing, and the lock would keep the key from the copy on the screen.
        let _ = tx.send(HookEvent::NoDesktop);
        let _ = tx.send(HookEvent::Waiting);
        while wanted.load(Ordering::SeqCst) {
            std::thread::sleep(WAIT_SLICE);
        }
        tid.store(0, Ordering::SeqCst);
        return;
    }
    let mut told = false;
    let lock = loop {
        if !wanted.load(Ordering::SeqCst) {
            tid.store(0, Ordering::SeqCst);
            return;
        }
        match take_lock(&lock_dir) {
            Ok(f) => break f,
            Err(e) if is_busy(&e) => {
                if !told {
                    told = true;
                    let _ = tx.send(HookEvent::Waiting);
                }
                // The 500 ms poll, in slices that look at `wanted`: a stop never waits out a whole poll.
                for _ in 0..WAIT_SLICES {
                    if !wanted.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(WAIT_SLICE);
                }
            }
            Err(_) => {
                let _ = tx.send(HookEvent::Failed);
                tid.store(0, Ordering::SeqCst);
                return;
            }
        }
    };
    if !wanted.load(Ordering::SeqCst) || mode == Mode::WaitOnly {
        // Stopped while waiting for the lock, or the wait-only test seam: nothing to install.
        if mode != Mode::WaitOnly {
            drop(lock);
            tid.store(0, Ordering::SeqCst);
            return;
        }
        while wanted.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(lock);
        tid.store(0, Ordering::SeqCst);
        return;
    }
    *lock_active() = Some(Active {
        shared,
        state: HookState::default(),
        tx: tx.clone(),
        watch: Watch::new(tick()),
    });
    let hook = if mode == Mode::Install {
        install_hook()
    } else {
        // Only the FailInstall test seam gets here (WaitOnly returned above).
        std::ptr::null_mut()
    };
    if hook.is_null() {
        // SAFETY: reads the calling thread's last error.
        log::warn!("keyboard hook failed: error {}", unsafe { GetLastError() });
        // Failed is said once: the owner re-arms on it, so nothing trails it.
        let _ = tx.send(HookEvent::Failed);
        *lock_active() = None;
        drop(lock);
        tid.store(0, Ordering::SeqCst);
        return;
    }
    let _ = tx.send(HookEvent::Ready);
    let mut sys = Windows {
        hook,
        rights: std::cell::Cell::new(None),
    };
    // SAFETY: a plain message pump on this thread; a WM_QUIT (0) or an error (-1) ends it.
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        SetTimer(std::ptr::null_mut(), 0, SWEEP_MS, None);
        while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            if m.message == WM_TIMER {
                sweep_lost_ups();
                if !tend(&ACTIVE, &mut sys) {
                    break;
                }
            }
        }
    }
    if !sys.hook.is_null() {
        // SAFETY: the handle of the hook that is in; one Windows took out only makes the call fail.
        unsafe {
            UnhookWindowsHookEx(sys.hook);
        }
    }
    *lock_active() = None;
    drop(lock);
    tid.store(0, Ordering::SeqCst);
    if wanted.load(Ordering::SeqCst) {
        // The pump ended while the owner still wants the hook: say so (it re-arms after 1000 ms).
        let _ = tx.send(HookEvent::Failed);
    }
}

/// Runs on the hook thread's timer: sends the ups the system never delivered.
#[cfg(windows)]
fn sweep_lost_ups() {
    let mut guard = lock_active();
    let Some(a) = guard.as_mut() else { return };
    for ev in lost_ups(&mut a.state, system_key_down) {
        let _ = a.tx.send(ev);
    }
}

/// One look at whether the hook hears the binding's keys, putting it in again when it does not. False when the new
/// hook could not be put in. The state is free while the hook is changed: Windows may call the hook meanwhile.
#[cfg(windows)]
fn tend(active: &Mutex<Option<Active>>, sys: &mut dyn Sys) -> bool {
    let lock = || active.lock().unwrap_or_else(|p| p.into_inner());
    let verdict = {
        let mut guard = lock();
        let Some(a) = guard.as_mut() else { return true };
        let keys = a.shared.keys.lock().unwrap_or_else(|p| p.into_inner());
        a.watch.look(&keys, &a.state.down, SWEEP_MS, sys)
    };
    let (say, alive) = match verdict {
        Verdict::Fine => return true,
        Verdict::Say(ev) => (ev, true),
        Verdict::Again(mut miss) => {
            let removed = sys.put_in_again();
            miss.removed = removed == Some(true);
            (HookEvent::Miss(miss), removed.is_some())
        }
    };
    if let Some(a) = lock().as_mut() {
        if matches!(say, HookEvent::Miss(m) if m.again > 0) {
            a.watch.put_in(sys.now());
        }
        let _ = a.tx.send(say);
    }
    alive
}

/// Windows' own side of the watch, with the hook that is in.
#[cfg(windows)]
struct Windows {
    hook: HHOOK,
    /// The process last asked about its rights, and the answer: every look asks, a process keeps its rights.
    rights: std::cell::Cell<Option<(u32, bool)>>,
}

#[cfg(windows)]
impl Sys for Windows {
    fn now(&self) -> u32 {
        tick()
    }

    fn last_input(&self) -> Option<u32> {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: an out pointer to a local whose size is set as the call requires.
        (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
    }

    fn key(&self, vk: u16) -> (bool, bool) {
        // SAFETY: GetAsyncKeyState takes a plain virtual-key value and keeps nothing.
        let s = unsafe { GetAsyncKeyState(vk as i32) } as u16;
        (s & 0x8000 != 0, s & 1 != 0)
    }

    fn front(&self) -> Front {
        match front_pid() {
            None => Front::Nobody,
            Some(pid) if pid == std::process::id() => Front::Own,
            Some(_) => Front::Other,
        }
    }

    fn front_higher(&self) -> bool {
        let Some(pid) = front_pid().filter(|p| *p != std::process::id()) else {
            return false;
        };
        if let Some((_, higher)) = self.rights.get().filter(|(p, _)| *p == pid) {
            return higher;
        }
        let higher = more_rights(pid);
        self.rights.set(Some((pid, higher)));
        higher
    }

    fn put_in_again(&mut self) -> Option<bool> {
        // SAFETY: the handle this thread put in; the call fails when Windows took the hook out already.
        let removed = unsafe { UnhookWindowsHookEx(self.hook) } == 0;
        self.hook = install_hook();
        (!self.hook.is_null()).then_some(removed)
    }
}

/// Whether process `pid` runs with administrator rights and this one does not.
#[cfg(windows)]
fn more_rights(pid: u32) -> bool {
    // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
    if elevated(unsafe { GetCurrentProcess() }) == Some(true) {
        return false;
    }
    // SAFETY: opens a process by id for its public facts; the handle is closed below, once.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        // A token this process may not read belongs to one with more rights.
        let higher = elevated(p).unwrap_or(true);
        CloseHandle(p);
        higher
    }
}

/// Whether a process runs with administrator rights, or None when its token cannot be read.
#[cfg(windows)]
fn elevated(process: HANDLE) -> Option<bool> {
    // SAFETY: the token is opened for reading, read into a local of its own size, and closed once.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut e as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        (ok != 0).then_some(e.TokenIsElevated != 0)
    }
}

/// Milliseconds since the system started, the clock of `GetLastInputInfo`.
#[cfg(windows)]
fn tick() -> u32 {
    // SAFETY: takes nothing, returns a number.
    unsafe { GetTickCount() }
}

/// Whether a keyboard's keys can reach this thread: not in session 0 (services, a start over SSH), and only on the
/// desktop people see. What cannot be read counts as yes.
#[cfg(windows)]
fn has_keyboard() -> bool {
    // SAFETY: out pointers to locals only; the desktop handle is this thread's own and needs no closing.
    unsafe {
        let mut session = u32::MAX;
        let session =
            (ProcessIdToSessionId(GetCurrentProcessId(), &mut session) != 0).then_some(session);
        let mut name = [0u16; 64];
        let mut len = 0u32;
        let ok = GetUserObjectInformationW(
            GetThreadDesktop(GetCurrentThreadId()),
            UOI_NAME,
            name.as_mut_ptr().cast(),
            std::mem::size_of_val(&name) as u32,
            &mut len,
        );
        let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        let desktop = (ok != 0).then(|| String::from_utf16_lossy(&name[..end]));
        keyboard_at(session, desktop.as_deref())
    }
}

#[cfg(windows)]
fn keyboard_at(session: Option<u32>, desktop: Option<&str>) -> bool {
    session != Some(0) && desktop.is_none_or(|d| d.eq_ignore_ascii_case("Default"))
}

#[cfg(windows)]
const UOI_NAME: i32 = 2;

// Two calls whose windows-sys feature nothing else needs.
#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn GetThreadDesktop(thread: u32) -> HANDLE;
    fn GetUserObjectInformationW(
        object: HANDLE,
        index: i32,
        info: *mut std::ffi::c_void,
        len: u32,
        needed: *mut u32,
    ) -> i32;
}

/// winit asks for the keyboard's raw input for every process that uses it, and a process that does is reported not
/// to get its own low-level hook's calls while its window is in front. Flare reads no raw keyboard, so it is let go
/// before a hook goes in. Nothing to let go only makes the call fail.
#[cfg(windows)]
fn let_raw_keyboard_go() {
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: std::ptr::null_mut(),
    };
    // SAFETY: one fully initialised struct and its type's size; removal needs no window.
    unsafe {
        RegisterRawInputDevices(&keyboard, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
    }
}

#[cfg(windows)]
fn install_hook() -> HHOOK {
    let_raw_keyboard_go();
    // SAFETY: `hook_proc` has the HOOKPROC signature; the module handle is this process's own.
    unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(hook_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        )
    }
}

#[cfg(all(windows, test))]
fn send_key(vk: u16, up: bool) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: one fully initialised INPUT and its type's size.
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}
/// The dictation key from any app on macOS (port phase 7): Carbon hot keys for a chord, a listen-only event tap
/// for a modifier key behind Input Monitoring. See `macos/keyhook.rs`.
#[cfg(not(windows))]
#[path = "macos/keyhook.rs"]
pub mod mac;
#[cfg(not(windows))]
pub use mac::{is_busy, take_lock, KeyHook};
/// The one call that asks macOS for Input Monitoring (rule 1137); the hook never asks by itself (rule 1077).
#[cfg(not(windows))]
#[path = "macos/listen_ask.rs"]
mod listen_ask;

/// Settings' words while dictating from any app waits on Input Monitoring (macOS only).
#[cfg(not(windows))]
pub use mac::INPUT_MONITORING;

/// Asks the system for what "Dictate from any app" needs with this binding, once per run, when it is missing.
/// Call it only on the person's own act (switching dictation on, pressing the key). Windows: never asks (the hook
/// needs nothing). macOS: a modifier binding without Input Monitoring asks for it (the system's dialog, once).
/// True when it asked now.
pub fn ask_for_anywhere(h: &crate::hotkey::Hotkey) -> bool {
    needs_input_monitoring(anywhere_problem(h)) && ask_now()
}

/// Whether `problem` (from [`anywhere_problem`]) is the missing Input Monitoring.
pub fn needs_input_monitoring(problem: Option<&str>) -> bool {
    #[cfg(windows)]
    {
        let _ = problem;
        false
    }
    #[cfg(not(windows))]
    {
        problem == Some(mac::INPUT_MONITORING)
    }
}

#[cfg(windows)]
fn ask_now() -> bool {
    false
}

#[cfg(not(windows))]
fn ask_now() -> bool {
    listen_ask::ask_once()
}

/// What stops "Dictate from any app" for this binding on this system, in Settings' words, or None. Windows: always
/// None (the hook needs no permission). macOS: a modifier key without Input Monitoring, or a key a Mac lacks.
/// Reads the permission without asking.
pub fn anywhere_problem(h: &crate::hotkey::Hotkey) -> Option<&'static str> {
    #[cfg(windows)]
    {
        let _ = h;
        None
    }
    #[cfg(not(windows))]
    {
        let keys = crate::keyfeed::keys_for(h);
        let listen = keys.is_some() && mac::listen_allowed();
        mac::problem_for(keys.as_deref(), listen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LCTRL: u16 = 0xa2;
    const RALT: u16 = 0xa5;
    const LWIN: u16 = 0x5b;

    fn keys(v: &[u16]) -> HashSet<u16> {
        v.iter().copied().collect()
    }

    fn key_ev(down: bool, code: &str) -> HookEvent {
        HookEvent::Key {
            down,
            code: code.to_string(),
            front: None,
        }
    }

    #[test]
    fn the_front_names_the_app_that_owns_the_window_even_with_no_foreground_window() {
        // Windows: 1 is Flare's main window, 2 a child (a web view) in it, 3 a popup it owns, 9 another app's.
        const FLARE: u32 = 4242;
        let root_pid = |w: u32| match w {
            1..=3 => FLARE,
            9 => 77,
            _ => 0,
        };
        assert_eq!(front_of(Some(1), None, root_pid), Some(FLARE));
        assert_eq!(front_of(Some(2), None, root_pid), Some(FLARE));
        assert_eq!(front_of(Some(3), None, root_pid), Some(FLARE));
        assert_eq!(front_of(Some(9), Some(1), root_pid), Some(77));
        // No foreground window for a moment (the shell took the Win key): the active window still counts.
        assert_eq!(front_of(None, Some(1), root_pid), Some(FLARE));
        assert_eq!(front_of::<u32>(None, None, root_pid), None);
        // A window that names no process is nobody in front.
        assert_eq!(front_of(Some(5), None, root_pid), None);
    }

    #[test]
    fn a_lost_key_up_is_found_when_the_system_says_the_key_is_up() {
        // UAC or an elevated window ate the up: the hook still holds F9 down.
        let mut s = HookState::default();
        let ks = keys(&[0x78, 0xa2]);
        decide(0x78, true, &mut s, &ks, false, false);
        decide(0xa2, true, &mut s, &ks, false, false);
        // F9 is still physically down, Ctrl was released unseen.
        let evs = lost_ups(&mut s, |vk| vk == 0x78);
        assert_eq!(evs.len(), 1);
        assert!(
            matches!(&evs[0], HookEvent::Key { down: false, code, .. } if code == "ControlLeft")
        );
        // Nothing left to find, and a later real up of F9 is still reported once.
        assert!(lost_ups(&mut s, |vk| vk == 0x78).is_empty());
        let (ev, _, _) = decide(0x78, false, &mut s, &ks, false, false);
        assert!(ev.is_some());
        // Once it is up for good, "another key" is no longer reported as a chord.
        let (ev, _, _) = decide(0x41, true, &mut s, &ks, false, false);
        assert!(ev.is_none());
    }

    #[test]
    fn a_key_the_system_still_holds_is_never_released_by_the_sweep() {
        let mut s = HookState::default();
        let ks = keys(&[0x78]);
        decide(0x78, true, &mut s, &ks, false, false);
        assert!(lost_ups(&mut s, |_| true).is_empty());
    }
    #[test]
    fn a_binding_down_is_reported_once_and_passes_through() {
        let mut s = HookState::default();
        let k = keys(&[RALT]);
        let (e, swallow, mask) = decide(RALT, true, &mut s, &k, false, false);
        assert_eq!(e, Some(key_ev(true, "AltRight")));
        assert!(!swallow && !mask);
    }

    #[test]
    fn a_held_binding_key_repeating_is_silent() {
        let mut s = HookState::default();
        let k = keys(&[RALT]);
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide(RALT, true, &mut s, &k, false, false);
        assert_eq!(e, None);
        assert!(!swallow);
    }

    #[test]
    fn a_binding_up_is_reported_and_forgets_the_key() {
        let mut s = HookState::default();
        let k = keys(&[RALT]);
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide(RALT, false, &mut s, &k, false, false);
        assert_eq!(e, Some(key_ev(false, "AltRight")));
        assert!(!swallow);
        // down again is a fresh down
        let (e, _, _) = decide(RALT, true, &mut s, &k, false, false);
        assert_eq!(e, Some(key_ev(true, "AltRight")));
    }

    #[test]
    fn another_key_while_a_binding_key_is_held_says_other_only() {
        let mut s = HookState::default();
        let k = keys(&[RALT]);
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide(0x41, true, &mut s, &k, false, false);
        assert_eq!(e, Some(HookEvent::Other));
        assert!(!swallow);
    }

    #[test]
    fn another_key_with_no_binding_key_held_is_not_read() {
        let mut s = HookState::default();
        let k = keys(&[RALT]);
        for vk in [0x41u16, 0x20, 0x0d, 0x1b] {
            let (e, swallow, mask) = decide(vk, true, &mut s, &k, false, false);
            assert_eq!((e, swallow, mask), (None, false, false), "vk {vk:#x}");
        }
    }

    #[test]
    fn an_up_of_another_key_says_nothing() {
        let mut s = HookState::default();
        let k = keys(&[RALT]);
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide(0x41, false, &mut s, &k, false, false);
        assert_eq!((e, swallow), (None, false));
    }

    #[test]
    fn digits_one_to_nine_are_swallowed_and_reported_only_while_picking() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        let (e, swallow, _) = decide(0x31, true, &mut s, &k, true, false);
        assert_eq!((e, swallow), (Some(HookEvent::Digit(1)), true));
        let (e, swallow, _) = decide(0x39, true, &mut s, &k, true, false);
        assert_eq!((e, swallow), (Some(HookEvent::Digit(9)), true));
        // not picking: untouched
        let (e, swallow, _) = decide(0x31, true, &mut s, &k, false, false);
        assert_eq!((e, swallow), (None, false));
    }

    #[test]
    fn the_numpad_digits_count_as_digits() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        let (e, swallow, _) = decide(0x61, true, &mut s, &k, true, false);
        assert_eq!((e, swallow), (Some(HookEvent::Digit(1)), true));
        let (e, swallow, _) = decide(0x69, true, &mut s, &k, true, false);
        assert_eq!((e, swallow), (Some(HookEvent::Digit(9)), true));
    }

    #[test]
    fn zero_and_the_keys_beside_the_digits_are_never_taken() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        for vk in [0x30u16, 0x60, 0x6a, 0x40] {
            let (e, swallow, _) = decide(vk, true, &mut s, &k, true, false);
            assert_eq!((e, swallow), (None, false), "vk {vk:#x}");
        }
    }

    #[test]
    fn escape_is_swallowed_and_reported_only_while_picking() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        let (e, swallow, _) = decide(0x1b, true, &mut s, &k, true, false);
        assert_eq!((e, swallow), (Some(HookEvent::Esc), true));
        let (e, swallow, _) = decide(0x1b, true, &mut s, &k, false, false);
        assert_eq!((e, swallow), (None, false));
    }

    #[test]
    fn while_picking_the_up_of_a_digit_or_escape_is_swallowed_silently() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        for vk in [0x31u16, 0x39, 0x61, 0x69, 0x1b] {
            let (e, swallow, _) = decide(vk, false, &mut s, &k, true, false);
            assert_eq!((e, swallow), (None, true), "vk {vk:#x}");
            let (e, swallow, _) = decide(vk, false, &mut s, &k, false, false);
            assert_eq!((e, swallow), (None, false), "vk {vk:#x}");
        }
    }

    #[test]
    fn a_binding_key_that_is_also_a_picker_key_is_a_binding_key_first() {
        let k = keys(&[0x31]);
        let mut s = HookState::default();
        let (e, swallow, _) = decide(0x31, true, &mut s, &k, true, false);
        // A plain binding key is Flare's while the binding is held, even one that is also a picker key.
        assert_eq!((e, swallow), (Some(key_ev(true, "Digit1")), true));
    }

    #[test]
    fn ctrl_win_with_shift_already_held_or_added_says_a_modifier_and_never_dictates() {
        use crate::hotkey::{default_hotkey, DictMode, KeyAction, KeyConfig};
        use crate::keyfeed::{keys_for, KeyFeed};
        let k: HashSet<u16> = keys_for(&default_hotkey()).unwrap().into_iter().collect();
        let shift = |vk| vk == VK_SHIFT || vk == VK_LSHIFT;
        let none = |_| false;
        // Win+Shift+S with Ctrl: Win down, Shift down (a modifier while Win is held), Ctrl down (Shift already
        // held), then S (another key).
        let mut s = HookState::default();
        let mut lines = Vec::new();
        for (vk, held) in [
            (LWIN, &none as &dyn Fn(u16) -> bool),
            (VK_LSHIFT, &shift),
            (LCTRL, &shift),
            (0x53, &shift),
        ] {
            let (e, _, _) = decide_with(vk, true, &mut s, &k, flags(false, false), held);
            let extra = extra_after(&e, &s, &k, held);
            lines.extend(e);
            lines.extend(extra);
        }
        assert_eq!(
            lines,
            vec![
                key_ev(true, "MetaLeft"),
                HookEvent::Extra,
                key_ev(true, "ControlLeft"),
                HookEvent::Extra,
                HookEvent::Other,
            ]
        );
        for mode in [DictMode::Hold, DictMode::Toggle] {
            let c = KeyConfig {
                hotkey: default_hotkey(),
                mode,
                hold_ms: None,
            };
            let mut f = KeyFeed::new();
            let mut acts: Vec<KeyAction> = Vec::new();
            for (i, l) in lines.iter().enumerate() {
                acts.extend(f.feed(l, i as f64, &c));
            }
            acts.extend(f.tick(250.0, &c));
            acts.extend(f.feed(&key_ev(false, "ControlLeft"), 300.0, &c));
            acts.extend(f.feed(&key_ev(false, "MetaLeft"), 310.0, &c));
            assert!(acts.is_empty(), "{mode:?}: {acts:?}");
        }
        // Ctrl+Win alone: no extra line.
        let mut s = HookState::default();
        let (e, _, _) = decide_with(LCTRL, true, &mut s, &k, flags(false, false), &none);
        assert_eq!(extra_after(&e, &s, &k, &none), None);
        // A plain-key binding (F9) never gets one: its modifiers are matched exactly elsewhere.
        let f9 = keys(&[0x78]);
        let mut s = HookState::default();
        let (e, _, _) = decide_with(0x78, true, &mut s, &f9, flags(false, false), &shift);
        assert_eq!(extra_after(&e, &s, &f9, &shift), None);
        // Right Alt on an AltGr layout: the injected Ctrl is the Alt's, not an extra modifier.
        let ralt = keys(&[RALT]);
        let altgr = |vk| vk == VK_CTRL || vk == VK_LCTRL;
        let mut s = HookState::default();
        let (e, _, _) = decide_with(RALT, true, &mut s, &ralt, flags(false, false), &altgr);
        assert_eq!(extra_after(&e, &s, &ralt, &altgr), None);
    }

    fn flags(pick: bool, rec: bool) -> Flags {
        Flags {
            pick,
            rec,
            mask: false,
        }
    }

    #[test]
    fn a_plain_binding_key_such_as_f9_is_swallowed_with_its_repeats_and_its_up() {
        let k = keys(&[0x78]);
        let mut s = HookState::default();
        let none = |_| false;
        let (e, swallow, _) = decide_with(0x78, true, &mut s, &k, flags(false, false), &none);
        assert_eq!(e, Some(key_ev(true, "F9")));
        assert!(swallow, "the F9 down must not reach the app in front");
        let (e, swallow, _) = decide_with(0x78, true, &mut s, &k, flags(false, false), &none);
        assert_eq!((e, swallow), (None, true), "a repeat goes with it");
        let (e, swallow, _) = decide_with(0x78, false, &mut s, &k, flags(false, false), &none);
        assert_eq!(e, Some(key_ev(false, "F9")));
        assert!(swallow, "and so does the up");
        let (_, swallow, _) = decide_with(0x78, false, &mut s, &k, flags(false, false), &none);
        assert!(!swallow, "an up with no swallowed down is the app's");
    }

    #[test]
    fn the_d_of_ctrl_shift_d_is_swallowed_only_while_ctrl_and_shift_are_held() {
        const D: u16 = 0x44;
        let k = keys(&[LCTRL, 0xa3, 0xa0, 0xa1, D]);
        let none = |_| false;
        // A plain d, or Ctrl+D alone, is the shell's.
        let mut s = HookState::default();
        let (_, swallow, _) = decide_with(D, true, &mut s, &k, flags(false, false), &none);
        assert!(!swallow, "a plain d must reach the shell");
        let mut s = HookState::default();
        decide_with(LCTRL, true, &mut s, &k, flags(false, false), &none);
        let (_, swallow, _) = decide_with(D, true, &mut s, &k, flags(false, false), &none);
        assert!(!swallow, "Ctrl+D alone is the shell's end of input");
        // The whole chord is Flare's.
        let mut s = HookState::default();
        decide_with(LCTRL, true, &mut s, &k, flags(false, false), &none);
        decide_with(0xa0, true, &mut s, &k, flags(false, false), &none);
        let (e, swallow, _) = decide_with(D, true, &mut s, &k, flags(false, false), &none);
        assert_eq!(e, Some(key_ev(true, "KeyD")));
        assert!(swallow, "Ctrl+Shift+D must not reach the shell as ^D");
    }

    #[test]
    fn a_bare_alt_release_masks_the_window_menu() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        let (_, _, mask) = decide(RALT, false, &mut s, &k, false, false);
        assert!(mask, "an Alt up after the binding must not open the menu");
    }

    #[test]
    fn an_alt_that_typed_or_chorded_masks_nothing() {
        const LALT: u16 = 0xa4;
        // AltGr+2 ('@'): the digit goes down between the Alt's down and up.
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        decide(0x32, true, &mut s, &k, false, false);
        decide(0x32, false, &mut s, &k, false, false);
        let (_, _, mask) = decide(RALT, false, &mut s, &k, false, false);
        assert!(!mask, "an AltGr character needs no mask");
        // Alt+Tab with a Left Alt binding.
        let k = keys(&[LALT]);
        let mut s = HookState::default();
        decide(LALT, true, &mut s, &k, false, false);
        decide(0x09, true, &mut s, &k, false, false);
        decide(0x09, false, &mut s, &k, false, false);
        let (_, _, mask) = decide(LALT, false, &mut s, &k, false, false);
        assert!(!mask, "Alt+Tab needs no mask");
        // The next bare press and release masks again.
        decide(LALT, true, &mut s, &k, false, false);
        let (_, _, mask) = decide(LALT, false, &mut s, &k, false, false);
        assert!(mask);
        // Key repeat of the held Alt does not re-arm after another key.
        let mut s = HookState::default();
        decide(LALT, true, &mut s, &k, false, false);
        decide(0x09, true, &mut s, &k, false, false);
        decide(LALT, true, &mut s, &k, false, false);
        let (_, _, mask) = decide(LALT, false, &mut s, &k, false, false);
        assert!(!mask);
    }

    #[test]
    fn esc_cancels_while_the_altgr_ctrl_is_down_on_a_right_alt_binding() {
        // AltGr layouts inject Left Ctrl with Right Alt: the system says Ctrl is down, but it is the Alt's.
        let k = keys(&[RALT]);
        let altgr = |vk| vk == 0x11 || vk == 0x12;
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide_with(0x1b, true, &mut s, &k, flags(false, true), &altgr);
        assert_eq!((e, swallow), (Some(HookEvent::Esc), true));
        // A Left Alt binding is not AltGr: a held Ctrl is still the app's.
        let k = keys(&[0xa4]);
        let ctrl = |vk| vk == 0x11;
        let mut s = HookState::default();
        decide(0xa4, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide_with(0x1b, true, &mut s, &k, flags(false, true), &ctrl);
        assert_eq!((e, swallow), (Some(HookEvent::Other), false));
    }

    /// R1: the AltGr excuse is for Esc while the Alt is held, never for picker digits.
    #[test]
    fn a_picker_digit_with_ctrl_is_the_apps_even_on_a_right_alt_binding() {
        let k = keys(&[RALT]);
        // Binding released, picker open, a real Ctrl+2 (browser tab switch).
        let ctrl = |vk| vk == 0x11;
        let mut s = HookState::default();
        let (e, swallow, _) = decide_with(0x32, true, &mut s, &k, flags(true, false), &ctrl);
        assert_eq!((e, swallow), (None, false));
        // AltGr+2 ('@'): Right Alt held with its injected Ctrl.
        let altgr = |vk| vk == 0x11 || vk == 0x12;
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide_with(0x32, true, &mut s, &k, flags(true, false), &altgr);
        assert!(!matches!(e, Some(HookEvent::Digit(_))), "{e:?}");
        assert!(!swallow);
        // Esc with a Ctrl down and the Alt NOT held is the app's.
        let mut s = HookState::default();
        let (e, swallow, _) = decide_with(0x1b, true, &mut s, &k, flags(true, false), &ctrl);
        assert_eq!((e, swallow), (None, false));
    }

    #[test]
    fn escape_is_reported_and_swallowed_while_a_recording_is_live() {
        let k = keys(&[RALT]);
        let none = |_| false;
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide_with(0x1b, true, &mut s, &k, flags(false, true), &none);
        assert_eq!((e, swallow), (Some(HookEvent::Esc), true));
        let (e, swallow, _) = decide_with(0x1b, false, &mut s, &k, flags(false, true), &none);
        assert_eq!((e, swallow), (None, true));
        // Not recording and not picking: Esc is the app's, and the binding held says only "another key".
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        let (e, swallow, _) = decide_with(0x1b, true, &mut s, &k, flags(false, false), &none);
        assert_eq!((e, swallow), (Some(HookEvent::Other), false));
    }

    #[test]
    fn a_digit_with_shift_ctrl_alt_or_altgr_down_is_the_apps_not_the_pickers() {
        let k = keys(&[0x78]);
        for held in [0x10u16, 0x11, 0x12, 0x5b] {
            let mut s = HookState::default();
            let down = move |vk| vk == held;
            let (e, swallow, _) = decide_with(0x32, true, &mut s, &k, flags(true, false), &down);
            assert_eq!((e, swallow), (None, false), "held {held:#x}");
        }
        // AltGr reads as Ctrl and Alt together.
        let mut s = HookState::default();
        let altgr = |vk| vk == 0x11 || vk == 0x12;
        let (e, swallow, _) = decide_with(0x32, true, &mut s, &k, flags(true, false), &altgr);
        assert_eq!((e, swallow), (None, false));
        // Nothing held: the picker's.
        let mut s = HookState::default();
        let (e, swallow, _) = decide_with(0x32, true, &mut s, &k, flags(true, false), &|_| false);
        assert_eq!((e, swallow), (Some(HookEvent::Digit(2)), true));
    }

    #[test]
    fn the_mask_key_is_ignored_whatever_state_the_hook_is_in() {
        let k = keys(&[RALT, 0xe8]);
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, true, true);
        let (e, swallow, mask) = decide(0xe8, true, &mut s, &k, true, true);
        assert_eq!((e, swallow, mask), (None, false, false));
        let (e, swallow, mask) = decide(0xe8, false, &mut s, &k, true, true);
        assert_eq!((e, swallow, mask), (None, false, false));
    }

    #[test]
    fn ctrl_then_win_then_win_up_sends_the_mask_when_masking_is_on() {
        let k = keys(&[LCTRL, LWIN]);
        let mut s = HookState::default();
        decide(LCTRL, true, &mut s, &k, false, true);
        decide(LWIN, true, &mut s, &k, false, true);
        let (e, swallow, mask) = decide(LWIN, false, &mut s, &k, false, true);
        assert_eq!(e, Some(key_ev(false, "MetaLeft")));
        assert!(!swallow);
        assert!(mask, "Win up after Ctrl+Win must mask the Start menu");
    }

    #[test]
    fn win_then_ctrl_then_win_up_also_masks() {
        let k = keys(&[LCTRL, LWIN]);
        let mut s = HookState::default();
        decide(LWIN, true, &mut s, &k, false, true);
        decide(LCTRL, true, &mut s, &k, false, true);
        decide(LCTRL, false, &mut s, &k, false, true);
        let (_, _, mask) = decide(LWIN, false, &mut s, &k, false, true);
        assert!(mask);
    }

    #[test]
    fn win_alone_never_masks() {
        let k = keys(&[LCTRL, LWIN]);
        let mut s = HookState::default();
        decide(LWIN, true, &mut s, &k, false, true);
        let (_, _, mask) = decide(LWIN, false, &mut s, &k, false, true);
        assert!(!mask);
    }

    #[test]
    fn masking_off_never_masks_even_after_ctrl_win() {
        let k = keys(&[LCTRL, LWIN]);
        let mut s = HookState::default();
        decide(LCTRL, true, &mut s, &k, false, false);
        decide(LWIN, true, &mut s, &k, false, false);
        let (_, _, mask) = decide(LWIN, false, &mut s, &k, false, false);
        assert!(!mask);
    }

    #[test]
    fn a_second_win_use_does_not_inherit_the_first_ctrl() {
        let k = keys(&[LCTRL, LWIN]);
        let mut s = HookState::default();
        decide(LCTRL, true, &mut s, &k, false, true);
        decide(LWIN, true, &mut s, &k, false, true);
        decide(LWIN, false, &mut s, &k, false, true);
        decide(LCTRL, false, &mut s, &k, false, true);
        decide(LWIN, true, &mut s, &k, false, true);
        let (_, _, mask) = decide(LWIN, false, &mut s, &k, false, true);
        assert!(!mask);
    }

    #[test]
    fn a_win_down_repeat_does_not_reset_the_ctrl_flag() {
        let k = keys(&[LCTRL, LWIN]);
        let mut s = HookState::default();
        decide(LCTRL, true, &mut s, &k, false, true);
        decide(LWIN, true, &mut s, &k, false, true);
        decide(LCTRL, false, &mut s, &k, false, true);
        decide(LWIN, true, &mut s, &k, false, true); // auto-repeat
        let (_, _, mask) = decide(LWIN, false, &mut s, &k, false, true);
        assert!(mask);
    }

    #[test]
    fn the_generic_ctrl_key_counts_for_the_win_rule_only_when_it_goes_down_with_win() {
        let k = keys(&[LWIN]);
        let mut s = HookState::default();
        decide(LWIN, true, &mut s, &k, false, true);
        decide(0x11, true, &mut s, &k, false, true);
        let (_, _, mask) = decide(LWIN, false, &mut s, &k, false, true);
        assert!(mask);
    }

    #[test]
    fn the_hook_state_resets_clean() {
        let k = keys(&[RALT]);
        let mut s = HookState::default();
        decide(RALT, true, &mut s, &k, false, false);
        s.reset();
        let (e, _, _) = decide(0x41, true, &mut s, &k, false, false);
        assert_eq!(e, None, "nothing is held after a reset");
    }

    #[cfg(windows)]
    #[test]
    fn the_lock_is_held_by_one_hook_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = take_lock(dir.path()).expect("the first takes the lock");
        let second = take_lock(dir.path());
        assert!(
            second.is_err(),
            "the second must not get it while the first holds"
        );
        assert!(is_busy(&second.unwrap_err()));
        drop(first);
        assert!(take_lock(dir.path()).is_ok(), "let go, it is free again");
    }

    /// Windows' side for `tend`: Ctrl goes down at every second look and the hook never hears it.
    #[cfg(windows)]
    struct Unheard {
        now: u32,
        /// What putting it in again answers.
        answer: Option<bool>,
        put_in: u32,
    }

    #[cfg(windows)]
    impl Sys for Unheard {
        fn now(&self) -> u32 {
            self.now
        }
        fn last_input(&self) -> Option<u32> {
            Some(self.now)
        }
        fn key(&self, vk: u16) -> (bool, bool) {
            (vk == LCTRL && self.now / SWEEP_MS % 2 == 1, false)
        }
        fn front(&self) -> Front {
            Front::Own
        }
        fn front_higher(&self) -> bool {
            false
        }
        fn put_in_again(&mut self) -> Option<bool> {
            self.put_in += 1;
            self.answer
        }
    }

    #[cfg(windows)]
    fn unheard(
        answer: Option<bool>,
    ) -> (
        Mutex<Option<Active>>,
        Unheard,
        std::sync::mpsc::Receiver<HookEvent>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::default());
        *shared.keys.lock().unwrap() = keys(&[LCTRL, LWIN]);
        let active = Mutex::new(Some(Active {
            shared,
            state: HookState::default(),
            tx,
            watch: Watch::new(0),
        }));
        let sys = Unheard {
            now: 0,
            answer,
            put_in: 0,
        };
        (active, sys, rx)
    }

    #[cfg(windows)]
    #[test]
    fn a_hook_that_hears_nothing_is_put_in_again_a_few_times_and_then_said_to_be_deaf() {
        let (active, mut sys, rx) = unheard(Some(true));
        for _ in 0..200 {
            assert!(tend(&active, &mut sys));
            sys.now += SWEEP_MS;
        }
        assert_eq!(sys.put_in, u32::from(crate::keywatch::MAX_AGAIN));
        let said: Vec<(u8, bool, bool)> = rx
            .try_iter()
            .map(|e| match e {
                HookEvent::Miss(m) => (m.again, m.removed, m.deaf),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            said,
            vec![
                (1, true, false),
                (2, true, false),
                (3, true, false),
                (0, false, true)
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_hook_that_cannot_be_put_in_again_ends_the_pump() {
        let (active, mut sys, rx) = unheard(None);
        let mut alive = true;
        for _ in 0..4 {
            alive = alive && tend(&active, &mut sys);
            sys.now += SWEEP_MS;
        }
        assert!(!alive);
        assert!(matches!(rx.try_recv(), Ok(HookEvent::Miss(_))));
    }

    #[cfg(windows)]
    #[test]
    fn no_hook_goes_in_where_no_keyboard_is() {
        assert!(keyboard_at(Some(1), Some("Default")));
        assert!(!keyboard_at(Some(0), Some("Default")), "services and SSH");
        assert!(
            !keyboard_at(Some(1), Some("FlareTests")),
            "a hidden desktop"
        );
        assert!(keyboard_at(None, None), "unknown never switches it off");
    }

    #[test]
    fn the_lock_file_is_named_for_flare() {
        assert_eq!(LOCK_NAME, "Flare-dictation-key.lock");
    }

    /// Wait until the hook thread holds the lock (our own probe fails busy), up to 5 s.
    #[cfg(windows)]
    fn wait_until_held(dir: &Path) {
        for _ in 0..500 {
            let probe = take_lock(dir);
            if matches!(&probe, Err(e) if is_busy(e)) {
                return;
            }
            // We got it ourselves: let go at once so the hook can have it, then look again.
            drop(probe);
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the hook never took the lock");
    }

    #[cfg(windows)]
    #[test]
    fn stop_lets_the_lock_go() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        // No other holder: this hook takes the lock and sits in its install=false loop.
        let hook = KeyHook::start_waiting_only(dir.path().to_path_buf(), tx);
        wait_until_held(dir.path());
        assert!(
            take_lock(dir.path()).is_err(),
            "the hook holds the lock while it runs"
        );
        hook.stop();
        assert!(take_lock(dir.path()).is_ok(), "stop let the lock go");
    }

    #[cfg(windows)]
    #[test]
    fn stop_does_not_wait_out_the_lock_poll() {
        let dir = tempfile::tempdir().unwrap();
        let _held = take_lock(dir.path()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let hook = KeyHook::start_waiting_only(dir.path().to_path_buf(), tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Waiting)
        );
        // Waiting is sent right before the poll sleeps: a stop now used to wait out up to 500 ms.
        let t = std::time::Instant::now();
        hook.stop();
        assert!(
            t.elapsed() < Duration::from_millis(250),
            "stop took {:?} while the hook waited for the lock",
            t.elapsed()
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_install_says_failed_once_and_lets_the_lock_go() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let hook = KeyHook::start_failing_install(dir.path().to_path_buf(), tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Failed)
        );
        assert!(
            rx.recv_timeout(Duration::from_millis(700)).is_err(),
            "Failed must not be said a second time"
        );
        // Failed is sent just before the thread returns, so give a slow machine time to finish it.
        let ends = std::time::Instant::now() + Duration::from_secs(5);
        while hook.alive() && std::time::Instant::now() < ends {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!hook.alive(), "the thread ended");
        assert!(take_lock(dir.path()).is_ok(), "the lock was let go");
        hook.stop();
    }

    #[cfg(windows)]
    #[test]
    fn a_hook_that_failed_can_be_started_afresh_in_the_same_lock_dir() {
        // The owner's re-arm (N15): drop the dead hook, start a new one; the lock was let go, so it runs.
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let first = KeyHook::start_failing_install(dir.path().to_path_buf(), tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Failed)
        );
        first.stop();
        let (tx, rx) = std::sync::mpsc::channel();
        let second = KeyHook::start_failing_install(dir.path().to_path_buf(), tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Failed),
            "the fresh hook took the lock and ran"
        );
        second.stop();
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "by hand: SendInput reaches the desktop in front (docs/dictation-by-hand.md)"]
    fn reports_the_binding_key_down_and_up_and_stops_when_told() {
        // PT: the real hook on F24 (0x87), a key no application uses; nothing is typed anywhere.
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let hook = KeyHook::start(dir.path().to_path_buf(), tx);
        hook.keys(vec![0x87]);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Ready)
        );
        send_key(0x87, false);
        send_key(0x87, true);
        std::thread::sleep(Duration::from_millis(400));
        hook.stop();
        // `front` depends on where the suite runs from: not this test's business.
        let seen: Vec<(bool, String)> = rx
            .try_iter()
            .map(|e| match e {
                HookEvent::Key { down, code, .. } => (down, code),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            seen,
            vec![(true, "F24".to_string()), (false, "F24".to_string())]
        );
    }

    #[test]
    #[ignore = "by hand: installs the real hook (docs/dictation-by-hand.md)"]
    fn hooks_again_after_it_was_turned_off_the_lock_was_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let first = KeyHook::start(dir.path().to_path_buf(), tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Ready)
        );
        first.stop();
        let (tx, rx) = std::sync::mpsc::channel();
        let again = KeyHook::start(dir.path().to_path_buf(), tx);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Ready),
            "Ready, not Waiting"
        );
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        again.stop();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "by hand: SendInput reaches the desktop in front (docs/dictation-by-hand.md)"]
    fn the_hook_says_other_for_a_key_pressed_while_a_binding_key_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let hook = KeyHook::start(dir.path().to_path_buf(), tx);
        hook.keys(vec![0x87]);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(HookEvent::Ready)
        );
        send_key(0x87, false);
        send_key(0x41, false);
        send_key(0x41, true);
        send_key(0x87, true);
        let mut seen = Vec::new();
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(1)) {
            seen.push(e);
        }
        assert!(seen.contains(&HookEvent::Other));
        hook.stop();
    }
}
