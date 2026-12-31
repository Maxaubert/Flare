//! The chat's place in the window: what hides its page, what only pushes its edge, and where the page is.

use flare_surfaces::overlay::Overlay;

use super::panel::{set_overlay, window};

/// What an overlay does to the chat's page. A new overlay has to say it here.
fn hides_the_chat(o: Overlay) -> bool {
    match o {
        // The small notices push the page's top edge down, so it keeps the keyboard.
        Overlay::UpdateNotice
        | Overlay::StagedToast
        | Overlay::AccountToast
        | Overlay::PluginNotice => false,
        Overlay::Menu
        | Overlay::PluginsDropdown
        | Overlay::Dialog
        | Overlay::PluginAsk
        | Overlay::RemoteFolder
        | Overlay::SessionSearch
        | Overlay::WorktreeSheet
        | Overlay::UpdateWindow
        | Overlay::Settings
        | Overlay::SettingsSelect
        | Overlay::SettingsRowMenu
        | Overlay::DictationAsk
        | Overlay::MachineAdd
        | Overlay::WordEdit
        | Overlay::VoiceDrawer
        | Overlay::SharingAsk
        | Overlay::PairCode
        | Overlay::SettingsNotice
        | Overlay::PluginSheet
        | Overlay::TempHelperSheet
        | Overlay::HotkeySheet
        | Overlay::ColourPicker
        | Overlay::Help
        | Overlay::Find
        | Overlay::Diagnostics
        | Overlay::TabDrag
        | Overlay::SidebarOverSlot
        | Overlay::QuickView
        | Overlay::QuickAccount => true,
    }
}

#[test]
fn every_overlay_but_the_small_notices_hides_the_chat() {
    for which in Overlay::ALL {
        let h = window(1.0);
        h.comp.set_chat_on(true);
        h.advance(0);
        assert!(!h.comp.get_chat_covered());
        set_overlay(&h.comp, which, true);
        h.advance(0);
        assert_eq!(
            h.comp.get_chat_covered(),
            hides_the_chat(which),
            "{which:?}"
        );
        set_overlay(&h.comp, which, false);
        h.advance(0);
        assert!(!h.comp.get_chat_covered(), "{which:?} closed");
    }
}

#[test]
fn a_small_notice_stands_above_the_chats_page_and_never_over_it() {
    for which in [
        Overlay::UpdateNotice,
        Overlay::StagedToast,
        Overlay::AccountToast,
        Overlay::PluginNotice,
    ] {
        let h = window(1.0);
        h.comp.set_chat_on(true);
        h.advance(0);
        let c = &h.comp;
        let (y, bottom) = (c.get_chat_y(), c.get_chat_y() + c.get_chat_h());
        set_overlay(c, which, true);
        h.advance(0);
        let moved = c.get_chat_y();
        // Every one of them is at least a line of text under the title bar.
        assert!(moved > y + 20.0, "{which:?}: {y} to {moved}");
        assert_eq!(c.get_chat_y() + c.get_chat_h(), bottom, "{which:?}");
        set_overlay(c, which, false);
        h.advance(0);
        assert_eq!(c.get_chat_y(), y, "{which:?} gone");
    }
    // The note over the terminal is no overlay at all: it would lie under the page.
    let h = window(1.0);
    h.comp.set_chat_on(true);
    h.advance(0);
    let y = h.comp.get_chat_y();
    h.comp.set_ask_note("Nothing is selected".into());
    h.advance(0);
    assert!(h.comp.get_chat_y() > y + 20.0);
}

#[test]
fn the_chat_leaves_the_edges_to_the_window() {
    let h = window(1.0);
    let c = &h.comp;
    c.set_chat_on(true);
    c.set_has_tabs(true);
    c.set_sidebar_collapsed(true);
    h.advance(0);
    // The strip that brings the collapsed sidebar out stays the window's.
    let zone = flare_win::edge_watch::REVEAL_ZONE.left as f32;
    assert!(c.get_chat_x() > zone, "{}", c.get_chat_x());
    // The sidebar comes out over the page.
    c.set_sidebar_revealed(true);
    h.advance(0);
    assert!(c.get_chat_covered());
    c.set_sidebar_revealed(false);
    // Half of the panel's drag edge stays free, also while it is dragged.
    c.set_panel_open(true);
    h.advance(0);
    let slot = c.get_grid_left() + c.get_panel_slot_x();
    assert!(c.get_chat_x() + c.get_chat_w() <= slot - 4.0);
    // Dictation's words stand under the page.
    let foot = c.get_chat_y() + c.get_chat_h();
    c.set_dict_note("No words were heard".into());
    h.advance(0);
    assert!(c.get_chat_y() + c.get_chat_h() < foot - 20.0);
}
