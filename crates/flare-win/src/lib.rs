//! flare-win: the Windows glue of the window: command-line folders, window state, monitors, the
//! single-instance lock and hand-off, the session-end watcher, the cursor at the edge, the
//! clipboard write and read, the folder picker, the shell open, the path openers and the
//! double-click metrics. `paths` and `tcp_owner` live in flare-base.

pub use flare_base::{paths, tcp_owner};

pub mod agent_cursor;
pub mod app_nap;
pub mod argv;
pub mod ax_caret;
#[cfg(target_os = "macos")]
#[path = "macos/ax_terminal.rs"]
pub mod ax_terminal;
#[cfg(target_os = "macos")]
#[path = "macos/chrome.rs"]
pub mod chrome;
pub mod clipboard;
pub mod clipboard_port;
pub mod dblclick;
#[cfg(target_os = "macos")]
#[path = "macos/dock.rs"]
pub mod dock;
pub mod dwm;
pub mod edge_watch;
pub mod eyedrop;
pub mod eyedrop_math;
#[cfg(target_os = "macos")]
#[path = "macos/float_panel.rs"]
pub mod float_panel;
pub mod keep_awake;
#[cfg(target_os = "macos")]
#[path = "macos/menu_bar.rs"]
pub mod menu_bar;
pub mod menu_spec;
#[cfg(target_os = "macos")]
#[path = "macos/metal_layer.rs"]
pub mod metal_layer;
pub mod monitors;
pub mod motion;
#[cfg(target_os = "macos")]
#[path = "macos/notify.rs"]
pub mod notify;
#[cfg(target_os = "macos")]
#[path = "macos/open_in.rs"]
pub mod open_in;
pub mod openers;
pub mod os_build;
#[cfg(target_os = "macos")]
#[path = "macos/page_overlay.rs"]
pub mod page_overlay;
#[cfg(target_os = "macos")]
#[path = "macos/pasteboard.rs"]
pub mod pasteboard;
pub mod pick;
pub mod private_file;
pub mod procs;
pub mod scroll_phase;
#[cfg(windows)]
pub mod session_end;
#[cfg(not(windows))]
#[path = "macos/session_end.rs"]
pub mod session_end;
pub mod shell_link;
pub mod shell_open;
pub mod shell_restart;
pub mod side_places;
pub mod single_instance;
#[cfg(windows)]
pub mod size_again;
#[cfg(windows)]
pub mod still_picture;
#[cfg(windows)]
pub mod sysmenu;
#[cfg(not(windows))]
#[path = "macos/sysmenu.rs"]
pub mod sysmenu;
pub mod system_caret;
pub mod taskbar;
pub mod taskbar_flash;
pub mod toast;
pub mod window_app_id;
pub mod window_edge;
#[cfg(windows)]
pub mod window_park;
#[cfg(not(windows))]
#[path = "macos/window_park.rs"]
pub mod window_park;
pub mod window_state;
#[cfg(target_os = "macos")]
#[path = "macos/workspace.rs"]
pub mod workspace;

pub mod names;
#[cfg(target_os = "macos")]
#[path = "macos/ns_window.rs"]
pub mod ns_window;
pub mod packaged;
pub mod registry;
#[cfg(windows)]
pub mod resize_edges;
#[cfg(not(windows))]
#[path = "macos/resize_edges.rs"]
pub mod resize_edges;
pub mod seam;
#[cfg(not(target_os = "macos"))]
pub mod thread_stack;
#[cfg(target_os = "macos")]
#[path = "macos/thread_stack.rs"]
pub mod thread_stack;
#[cfg(windows)]
pub mod uia_terminal;
pub mod uia_text;
pub mod verb;
pub mod verb_keys;
pub mod verb_switch;
