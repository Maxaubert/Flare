//! The web panel inside the window controller (Surfaces stage 3): the address bar's buttons, the
//! browser's answers, the keys the page hands back, the two channel methods that wait for a page to
//! load, and the numbers the e2e reads.
//!
//! The browser itself is `WebCtl`; this file is the part that needs `AppCtl`'s private state (the
//! panels, the front tab, the chords, the channel's events).

use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use flare_ctl::{CtlError, code};
use flare_surfaces::PanelKind;
use flare_surfaces::page_look::{PageLook, PageSize};
use flare_web::Nav;
use serde_json::{Value, json};

use super::{AppCtl, SharedString};
use crate::ctl_app::NavTo;
use crate::web_ctl::{Settled, WebFactory, WebMsg, WebOut, key_event_for};

type Reply = Sender<Result<Value, CtlError>>;

impl AppCtl {
    /// Flare's own window is the foreground window of Windows (the keyboard may be in the page's child
    /// window, which is still this window being in use). macOS: Flare is the active app.
    pub(super) fn window_is_foreground(&self) -> bool {
        let Some(hwnd) = self.app().and_then(|a| crate::window::native_view_of(&a)) else {
            return false;
        };
        flare_win::taskbar_flash::is_foreground(hwnd)
    }

    /// The linked computers' browsers (startup): how their ssh opens and where their folders are.
    pub fn set_remote_browsers(
        &mut self,
        opener: crate::host_tunnels::DoorOpener,
        folders: crate::remote_browser::Folders,
    ) {
        self.web.set_remote(opener, folders);
    }

    /// Turns the switch on for a test (`WebCtl::turn_remote_on`).
    #[cfg(test)]
    pub(crate) fn turn_remote_browsers_on(
        &mut self,
        opener: crate::host_tunnels::DoorOpener,
        folders: Option<crate::remote_browser::Folders>,
        times: crate::host_tunnels::Times,
    ) {
        self.web.turn_remote_on(opener, folders, times);
    }

    /// How the browser is made (startup; tests hand a stand-in).
    pub fn set_web_factory(&mut self, f: WebFactory) {
        self.web.set_factory(f);
    }

    /// What draws the agent's cursor over the page: the real window once Flare's has a handle (a
    /// recording stand-in until then, and always under `--e2e` and in the tests).
    pub fn set_agent_cursor(&mut self, shell: Box<dyn flare_win::agent_cursor::CursorShell>) {
        self.web.set_cursor_shell(shell);
    }

    /// What draws the border round the page while the agent uses it (as [`AppCtl::set_agent_cursor`]).
    pub fn set_agent_border(&mut self, shell: Box<dyn flare_win::agent_cursor::GlowShell>) {
        self.web.set_border_shell(shell);
    }

    /// What draws the agent's arrow, the person's arrow and the pad the person draws on (as
    /// [`AppCtl::set_agent_cursor`]).
    pub fn set_agent_arrows(
        &mut self,
        agent: Box<dyn flare_win::agent_cursor::CursorShell>,
        mark: Box<dyn flare_win::agent_cursor::CursorShell>,
        pad: Box<dyn flare_win::agent_cursor::PadShell>,
    ) {
        self.web.set_arrow_shells(agent, mark, pad);
    }

    /// Whether "Draw arrow" is offered at all (off on macOS, rule 1124).
    pub fn set_draw_offered(&mut self, on: bool) {
        self.web.set_draw_offered(on);
    }

    /// The browser's controllers now (0 while no web panel is open).
    pub fn web_controllers(&self) -> usize {
        self.web.controllers()
    }

    /// The download question of the first waiting download is on the dialog (unless the close question
    /// has it: that one is answered first and this is asked after).
    pub(super) fn show_download_ask(&mut self) {
        // The busy Claude sessions question keeps the dialog until it is answered (rule 1382).
        if self.ask.is_some() || self.claude_ask_up() {
            return;
        }
        let Some(app) = self.app() else { return };
        match self.downloads.current() {
            Some(a) => {
                let v = crate::download_ask::download_view(a, &crate::chrome_apply::text_ink());
                let body = slint::StyledText::from_markdown(&v.body)
                    .unwrap_or_else(|_| slint::StyledText::from_plain_text(&v.body));
                self.clear_tip();
                self.close_menu_quietly();
                app.set_dialog_title(v.title.into());
                app.set_dialog_body(body);
                app.set_dialog_primary(v.primary.into());
                app.set_dialog_danger(false);
                app.set_dialog_default_cancel(false);
                // An app link's question waiting under it shows again later, with its guard from then.
                self.app_asks.unshown();
                // The question has the keys: the page that may hold them (a click in it started the download)
                // gives them back, or Enter and Escape would go to the page.
                self.web.release_focus(crate::window::hwnd_of(&app));
                app.set_dialog_open(true);
            }
            // An app link waiting behind the downloads is asked now.
            None if self.app_asks.current().is_some() => {
                self.show_app_ask();
                return;
            }
            None => app.set_dialog_open(false),
        }
        self.refresh();
    }

    /// The person answered the download question.
    pub(super) fn answer_download(&mut self, save: bool) {
        let Some(a) = self.downloads.answered() else {
            return;
        };
        self.web.answer_download(a.id, save);
        if self.downloads.current().is_some() || self.app_asks.current().is_some() {
            self.show_download_ask();
        } else {
            if let Some(app) = self.app() {
                app.set_dialog_open(false);
            }
            self.refresh();
            self.focus_terminal();
        }
    }

    /// A download whose page is gone is not asked about (the browser cancelled it when it closed).
    pub(super) fn prune_downloads(&mut self) {
        if self.downloads.is_empty() {
            return;
        }
        let head = self.downloads.current().map(|a| a.id);
        self.downloads.retain(|a| self.web.has_tab(&a.tab));
        if self.downloads.current().map(|a| a.id) != head && self.ask.is_none() {
            self.show_download_ask();
        }
    }

    /// What opens an app link after the person's Open (startup hands in the shell; the tests keep the recorder).
    pub fn set_app_launcher(&mut self, l: Rc<dyn crate::app_ask::AppLauncher>) {
        self.app_launcher = l;
    }

    /// A page of `tab` on `site` went to the app link `uri` (rule 252). The agent's case was settled in `WebCtl`, so
    /// this is the person's page: an app nothing on the PC opens is said in the bar, a held one too, and the rest is
    /// asked about (now, or after the question on the screen).
    fn offer_app_link(&mut self, tab: &str, uri: &str, scheme: &str, site: &str) {
        if !self.app_launcher.has_handler(scheme) {
            self.web
                .notice(tab, &crate::app_ask::no_handler_notice(scheme));
            self.refresh();
            return;
        }
        let now = self.now();
        match self.app_asks.offer(tab, uri, scheme, site, now) {
            crate::app_ask::Offered::Held => {
                self.web.notice(tab, crate::app_ask::APP_LINK_HELD);
                self.refresh();
            }
            crate::app_ask::Offered::Now | crate::app_ask::Offered::Waits => self.sync_app_ask(),
        }
    }

    /// The app-link question is put on the dialog when nothing else has it (the close question and the downloads go
    /// first) and it is not on the screen already.
    pub(super) fn sync_app_ask(&mut self) {
        if self.ask.is_none()
            && !self.claude_ask_up()
            && self.downloads.current().is_none()
            && self.app_asks.current().is_some()
            && !self.app_asks.is_shown()
        {
            self.show_app_ask();
        }
    }

    /// Shows the first waiting app link: "Open an app?", Cancel the default, Open unarmed for 0.3 s.
    pub(super) fn show_app_ask(&mut self) {
        if self.ask.is_some() || self.downloads.current().is_some() || self.claude_ask_up() {
            return;
        }
        let Some(app) = self.app() else { return };
        match self.app_asks.current() {
            Some(a) => {
                let v = crate::app_ask::app_view(a, &crate::chrome_apply::text_ink());
                let body = slint::StyledText::from_markdown(&v.body)
                    .unwrap_or_else(|_| slint::StyledText::from_plain_text(&v.body));
                self.clear_tip();
                self.close_menu_quietly();
                app.set_dialog_title(v.title.into());
                app.set_dialog_body(body);
                app.set_dialog_primary(v.primary.into());
                app.set_dialog_danger(false);
                app.set_dialog_default_cancel(true);
                // A new question each time: one shown after another in the open dialog starts on Cancel again.
                app.set_dialog_question(app.get_dialog_question().wrapping_add(1));
                self.web.release_focus(crate::window::hwnd_of(&app));
                app.set_dialog_open(true);
                let now = self.now();
                self.app_asks.shown(now);
            }
            None => app.set_dialog_open(false),
        }
        self.refresh();
    }

    /// The person answered the app-link question. An Open inside the guard does nothing. On Open the link is checked
    /// again and handed to the launcher (the shell on the bare link, rule 188); a Cancel mutes it on that site.
    pub(super) fn answer_app(&mut self, open: bool) {
        let a = if open {
            let now = self.now();
            match self.app_asks.open(now) {
                Some(a) => a,
                None => return,
            }
        } else {
            match self.app_asks.cancel() {
                Some(a) => a,
                None => return,
            }
        };
        if open {
            let still = flare_surfaces::web::external_scheme(&a.uri)
                == flare_surfaces::web::ExternalScheme::Offer(a.scheme.clone());
            if !still {
                self.web.notice(&a.tab, "App link not opened");
            } else if !self.app_launcher.has_handler(&a.scheme) {
                self.web
                    .notice(&a.tab, &crate::app_ask::no_handler_notice(&a.scheme));
            } else {
                // The shell runs on the launcher's worker (rule 34); a failure comes back as a message.
                let post = std::sync::Arc::clone(&self.deps.post);
                let (tab, scheme) = (a.tab.clone(), a.scheme.clone());
                self.app_launcher.open(
                    &a.uri,
                    Box::new(move |r| {
                        if let Err(error) = r {
                            post(crate::appctl::UiMsg::AppLinkFailed { tab, scheme, error });
                        }
                    }),
                );
            }
        }
        if self.app_asks.current().is_some() {
            self.show_app_ask();
        } else {
            if let Some(app) = self.app() {
                app.set_dialog_open(false);
                app.set_dialog_default_cancel(false);
            }
            self.refresh();
            self.focus_terminal();
        }
    }

    /// The launcher's worker could not open the link the person allowed: said in that tab's bar.
    pub(super) fn app_link_failed(&mut self, tab: &str, scheme: &str, error: &str) {
        log::warn!("an app link ({scheme}) did not open: {error}");
        self.web.notice(tab, crate::app_ask::APP_NOT_OPENED);
        self.refresh();
    }

    /// A page's dialog for the person is on Flare's dialog while nothing else has it (the close question, the busy
    /// Claude sessions question, a download and an app link go first), and comes down once the page's dialog is over
    /// (rule 1781). Never the browser's own window.
    pub(super) fn sync_page_dialog(&mut self) {
        let other = self.ask.is_some()
            || self.claude_ask_up()
            || self.downloads.current().is_some()
            || self.app_asks.current().is_some();
        let want = self.web.person_dialog();
        let Some(app) = self.app() else { return };
        if other {
            // Another question has the dialog: the page's comes back after it.
            if self.page_dialog_shown.take().is_some() {
                app.set_dialog_default_cancel(false);
                app.set_dialog_field_shown(false);
                app.set_dialog_password_shown(false);
                app.set_dialog_password_text("".into());
                app.set_dialog_cancel_shown(true);
            }
            return;
        }
        let same = match (&self.page_dialog_shown, &want) {
            (Some((t, id)), Some((wt, d))) => t == wt && *id == d.id,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        match want {
            Some((tab, d)) => {
                let v = crate::page_dialog::page_dialog_view(&d);
                self.clear_tip();
                self.close_menu_quietly();
                app.set_dialog_title(v.title.into());
                // The page's words are plain text: never read as markdown.
                app.set_dialog_body(slint::StyledText::from_plain_text(&v.body));
                app.set_dialog_primary(v.primary.into());
                app.set_dialog_cancel_shown(v.cancel);
                app.set_dialog_danger(false);
                // A confirm and the leave question start on Cancel (as the app-link question, rule 252): an Enter
                // meant for the terminal never says yes to a page.
                app.set_dialog_default_cancel(v.default_cancel);
                app.set_dialog_field_text(v.field.clone().unwrap_or_default().into());
                app.set_dialog_field_placeholder(if v.password { "User name" } else { "" }.into());
                app.set_dialog_password_text("".into());
                app.set_dialog_password_shown(v.password);
                app.set_dialog_field_shown(v.field.is_some());
                app.set_dialog_question(app.get_dialog_question().wrapping_add(1));
                self.web.release_focus(crate::window::hwnd_of(&app));
                app.set_dialog_open(true);
                self.page_dialog_shown = Some((tab, d.id));
                self.refresh();
            }
            None => {
                self.page_dialog_shown = None;
                app.set_dialog_default_cancel(false);
                app.set_dialog_field_shown(false);
                app.set_dialog_password_shown(false);
                app.set_dialog_password_text("".into());
                app.set_dialog_cancel_shown(true);
                app.set_dialog_open(false);
                self.refresh();
            }
        }
    }

    /// The person answered a page's dialog on Flare's dialog: OK (Leave) or Cancel (Stay), with the prompt's text. The
    /// page has the keys again, and the next page dialog waiting is asked.
    pub(super) fn answer_page_dialog(&mut self, accept: bool) {
        let Some((tab, id)) = self.page_dialog_shown.take() else {
            return;
        };
        let Some(app) = self.app() else { return };
        let text = app.get_dialog_field_text().to_string();
        if app.get_dialog_password_shown() {
            // A site's sign-in: the name and password go to the browser for this one answer and are not kept.
            let password = app.get_dialog_password_text().to_string();
            let (user, password) = if accept {
                (text.as_str(), password.as_str())
            } else {
                ("", "")
            };
            self.web.answer_person_sign_in(&tab, id, user, password);
        } else {
            self.web.answer_person_dialog(&tab, id, accept, &text);
        }
        app.set_dialog_default_cancel(false);
        app.set_dialog_field_shown(false);
        app.set_dialog_password_shown(false);
        app.set_dialog_password_text("".into());
        app.set_dialog_field_text("".into());
        app.set_dialog_cancel_shown(true);
        app.set_dialog_open(false);
        self.refresh();
        if self.page_dialog_shown.is_none() && !self.web.focus_page(&tab) {
            self.focus_terminal();
        }
    }

    /// An app link whose tab is gone is not asked about, and a tab's page on another site forgets its Cancels.
    pub(super) fn prune_app_asks(&mut self) {
        let changed = self.app_asks.prune(|t| self.web.has_tab(t));
        if changed
            && self.ask.is_none()
            && self.downloads.current().is_none()
            && !self.claude_ask_up()
        {
            if self.app_asks.current().is_some() {
                self.show_app_ask();
            } else if let Some(app) = self.app() {
                app.set_dialog_open(false);
                app.set_dialog_default_cancel(false);
            }
        } else {
            self.sync_app_ask();
        }
    }

    /// The page moved or resized in the window, or an overlay opened or closed: the browser window
    /// follows (the same sync a refresh runs).
    pub(super) fn web_moved(&mut self) {
        let Some(app) = self.app() else { return };
        self.sync_places();
        let front = self.model.active_shell().map(|t| t.id.clone());
        let ctx = self.key_context();
        self.web.sync(&app, &self.panels, front.as_deref(), ctx);
        self.push_draw_arrow(&app, front.as_deref());
        self.md_page_fallback(&app);
        self.sync_bar_views(&app);
        self.sync_web_full();
        self.prune_downloads();
        self.prune_app_asks();
        self.sync_page_dialog();
        self.chat_sync();
    }

    /// The window follows a page in full screen (a video's full-screen button): full screen while the page covers
    /// it, and back as it was when the page leaves full screen or its tab goes behind. A window the person had made
    /// full screen already stays so.
    pub(super) fn sync_web_full(&mut self) {
        let Some(app) = self.app() else { return };
        let want = self.web.covers_window();
        let w = slint::ComponentHandle::window(&app);
        match (want, self.web_full_was) {
            (true, None) => {
                let was = w.is_fullscreen();
                self.web_full_was = Some(was);
                self.web.set_window_follows(!was);
                if !was {
                    w.set_fullscreen(true);
                }
            }
            (false, Some(was)) => {
                self.web_full_was = None;
                if !was && w.is_fullscreen() {
                    w.set_fullscreen(false);
                }
            }
            _ => {}
        }
    }

    /// The button of the missing-runtime note: Microsoft's page, in the browser the user has.
    pub(super) fn web_download(&mut self) {
        (self.deps.open_url)(crate::web_ctl::RUNTIME_URL);
    }

    /// A button of the browser bar.
    pub(super) fn web_nav(&mut self, nav: Nav) {
        let Some(id) = self.front_id() else { return };
        if self.panels.web_target(&id).is_some()
            && !self.panels.is_app(&id)
            && self.web.can_go(&id, nav)
        {
            // The page is hidden behind a pop-up that links back to it (rule 251): it stays as it is.
            if self.web.popup_open(&id) {
                self.web.notice(&id, crate::web_ctl::POPUP_FIRST);
                self.refresh();
                return;
            }
            // The person's step: a dialog up on the page is theirs and answered first, and one the step raises is
            // theirs too (rule 1781).
            if self.web.person_steps(&id) {
                self.sync_page_dialog();
                return;
            }
            // Reload on a page whose renderer died makes the page again; any other step has nothing to step.
            if self.web.failure(&id).is_some() {
                if nav == Nav::Reload && self.web.recover(&id) {
                    self.refresh();
                }
                return;
            }
            self.web.nav(&id, nav);
            // No browser says so when the page was still waiting for its computer.
            if self.web.is_remote(&id) {
                self.refresh();
            }
        }
    }

    /// The Close button of the strip over a pop-up (rule 249): the pop-up on top of the front page closes.
    pub(super) fn web_popup_close(&mut self) {
        let Some(id) = self.front_id() else { return };
        self.web.close_popup(&id);
        self.refresh();
    }

    /// Enter in the address field.
    pub(super) fn web_submit(&mut self, text: &SharedString) {
        let Some(id) = self.front_id() else { return };
        if self.panels.web_target(&id).is_none() || self.panels.is_app(&id) {
            return;
        }
        // The page is hidden behind a pop-up that links back to it (rule 251): it stays where it is.
        if self.web.popup_open(&id) {
            self.web.notice(&id, crate::web_ctl::POPUP_FIRST);
            self.refresh();
            return;
        }
        // The person's address: a dialog up on the page is theirs and answered first, and one it raises is theirs
        // too (rule 1781).
        if !text.trim().is_empty() && self.web.person_steps(&id) {
            self.sync_page_dialog();
            return;
        }
        // A page whose renderer died starts again at what is typed (the refresh below makes it).
        self.web.recover(&id);
        match self.web.submit(&id, text) {
            Ok(url) => {
                self.panels.set_web_url(&id, &url);
                // As in a browser, the keys go to the page once an address is sent to it.
                if self.web.focus_page(&id) {
                    self.panel_focus_seen = false;
                }
                self.refresh();
                self.panel_changed(&id);
            }
            // Enter in an empty field does nothing.
            Err(flare_surfaces::web::UrlError::Empty) => {}
            Err(e) => {
                self.web.notice(&id, &e.to_string());
                self.refresh();
            }
        }
    }

    /// macOS: the input method's text while the page has the keys: being composed (`cursor` a byte offset in it) or
    /// chosen (`commit`). False when the page does not have the keys.
    pub(crate) fn page_ime(&mut self, text: &str, cursor: Option<usize>, commit: bool) -> bool {
        if !self.page_has_keys() {
            return false;
        }
        self.web.page_ime(text, cursor, commit);
        true
    }

    /// macOS: the find bar over the page: its text changed (a new search).
    pub(super) fn page_find_edited(&mut self, q: &str) {
        if let Some(app) = self.app() {
            self.web.page_find(&app, q, true, false);
        }
    }

    /// macOS: the find bar's next (Enter) or previous (Shift+Enter) match.
    pub(super) fn page_find_step(&mut self, forward: bool) {
        if let Some(app) = self.app() {
            let q = app.get_panel_web_find_query().to_string();
            self.web.page_find(&app, &q, forward, true);
        }
    }

    /// macOS: the find bar closes (its button or Escape): the page has the keys again.
    pub(super) fn page_find_close(&mut self) {
        if let Some(app) = self.app() {
            self.web.close_page_find(&app, true);
        }
    }

    /// What the browser told the window.
    pub(super) fn apply_web(&mut self, outs: Vec<WebOut>) {
        for out in outs {
            match out {
                WebOut::Settle { reply, tab, result } => {
                    let answer = result.map(|s| self.web_answer(&tab, &s));
                    let _ = reply.send(answer);
                }
                WebOut::Address { tab, url } => {
                    // A Cancel of an app link holds until the page is on another site (rule 252).
                    self.app_asks
                        .page_at(&tab, &flare_surfaces::web::site_of(&url));
                    if self.panels.set_web_url(&tab, &url) {
                        self.panel_changed(&tab);
                        // "Open in browser" follows the page the panel is on now (rule 1388).
                        if let Some(app) = self.app() {
                            self.sync_launcher(&app);
                        }
                    }
                }
                WebOut::Title { tab, title } => {
                    if self.panels.set_web_title(&tab, &title) {
                        self.panel_changed(&tab);
                    }
                }
                WebOut::Key(k) => {
                    if k.vk == 0x1B {
                        // The second Escape: the keys go back to the terminal.
                        self.panel_escape();
                    } else if let Some(ev) = key_event_for(&k, &self.key_context()) {
                        // The page still holds the Windows keyboard focus while the chord runs. A chord that moves
                        // the keys into a field of the window (find, the tab list, help) would type into the
                        // page, so the window takes the focus back first. The chords that decide about the page
                        // themselves (the panel's focus and toggle, closing the tab) keep it: they hand it back.
                        use flare_tabs::keymap::ChordId;
                        let ctx = self.key_context();
                        let chord = flare_tabs::keymap::chord_of(&ev, &ctx);
                        // macOS: Cmd+F in the page opens Flare's find bar over it (the page has none of its own).
                        if chord == Some(ChordId::Find)
                            && ctx.os.is_mac()
                            && !ev.shift
                            && let Some(app) = self.app()
                            && self.web.open_page_find(&app)
                        {
                            continue;
                        }
                        // The zoom keys (macOS) zoom the page that has the keys: they leave them there.
                        if chord.is_some_and(|c| {
                            !matches!(
                                c,
                                ChordId::PanelFocus
                                    | ChordId::Panel
                                    | ChordId::CloseTab
                                    | ChordId::ZoomIn
                                    | ChordId::ZoomOut
                                    | ChordId::ZoomReset
                            )
                        }) {
                            let hwnd = self.app().and_then(|a| crate::window::hwnd_of(&a));
                            self.web.release_focus(hwnd);
                        }
                        let _ = self.on_key_from_page(&ev);
                    }
                }
                // The page is part of the window: its taking the keyboard is not the window losing it.
                WebOut::PageFocus(true) => self.on_focus(true),
                WebOut::PageFocus(false) => {
                    if !self.window_is_foreground() {
                        self.on_focus_lost();
                    }
                }
                #[cfg(any(test, feature = "chat"))]
                WebOut::ChatKey(k) => self.chat_chord(&k),
                #[cfg(any(test, feature = "chat"))]
                WebOut::ChatClicked => self.chat_clicked(),
                WebOut::Changed => self.refresh(),
                WebOut::LinkFailed { url } => (self.deps.open_url)(&url),
                o @ (WebOut::ModMessage { .. }
                | WebOut::ModPage { .. }
                | WebOut::ModLost { .. }
                | WebOut::BgMessage { .. }
                | WebOut::BgPage { .. }
                | WebOut::BgLost { .. }
                | WebOut::BarMessage { .. }
                | WebOut::BarPage { .. }
                | WebOut::BarLost { .. }) => {
                    self.on_mod_web(o);
                }
                WebOut::Download {
                    tab,
                    id,
                    file,
                    host,
                } => {
                    // The agent's own goes straight to Downloads; the panel's bar names it.
                    if self.web.agent_downloads(&tab) {
                        self.web.answer_download(id, true);
                        self.web
                            .notice(&tab, &crate::download_ask::saving_line(&file));
                        self.refresh();
                        continue;
                    }
                    let ask = crate::download_ask::DownloadAsk {
                        id,
                        tab,
                        file,
                        host,
                    };
                    if self.downloads.push(ask) {
                        self.show_download_ask();
                    }
                }
                WebOut::AppLink {
                    tab,
                    uri,
                    scheme,
                    site,
                } => self.offer_app_link(&tab, &uri, &scheme, &site),
                WebOut::PageDialog => self.sync_page_dialog(),
                WebOut::Filled { id, result } => self.fill_done(id, result),
                WebOut::AskSelection {
                    id,
                    file,
                    page,
                    result,
                } => self.quiet_selection_read(id, file.as_deref(), page.as_ref(), result),
                WebOut::ArrowDrawn { tab, text } => self.arrow_drawn(&tab, &text),
            }
        }
    }

    /// `{name, width, height, rotated, chosen_by}`: the size the tab's plain web page is laid out at, for the agent. A
    /// page that fits the panel has no width and height of its own. None for a mini-app, a mod's page or no page: they
    /// are never sized.
    pub(super) fn page_size_info(&self, tab: &str) -> Option<Value> {
        if self.panels.web_target(tab).is_none() || self.panels.is_app(tab) {
            return None;
        }
        let look = self.panels.page_look(tab);
        let by = match (look.person, look.size) {
            (true, _) => "person",
            (false, PageSize::Fit) => "default",
            (false, _) => "agent",
        };
        let mut v = json!({
            "name": look.size.name(),
            "rotated": look.rotated,
            "chosen_by": by,
        });
        if let Some((w, h)) = look.size.css(look.rotated) {
            v["width"] = json!(w);
            v["height"] = json!(h);
        }
        Some(v)
    }

    /// `{panel, url, title, loaded, status, page_size}`: what a call that waited for a page answers.
    fn web_answer(&self, tab: &str, s: &Settled) -> Value {
        let mut v = json!({
            "url": s.url,
            "title": s.title,
            "loaded": s.loaded,
        });
        if !s.status.is_empty() {
            v["status"] = json!(s.status);
        }
        if let Some(snap) = self.panels.snap(tab) {
            v["panel"] = Self::panel_info(&snap);
        }
        if let Some(size) = self.page_size_info(tab) {
            v["page_size"] = size;
        }
        v
    }

    /// `browser.open` and `browser.navigate`: the answer waits for the page to finish loading (or
    /// fail), so it is sent from the browser's message, not from here. A tab that is behind gets its page made
    /// hidden and is waited for too; only a tab whose page could not be made answers at once with what is stored.
    pub(super) fn ctl_browser(
        &mut self,
        op: crate::ctl_app::CtlOp,
        reply: Reply,
        deadline: Instant,
    ) {
        // The address the call sends the page to (none for back, forward and reload): the load that
        // answers it is the one for this address.
        let wanted = match &op {
            crate::ctl_app::CtlOp::BrowserOpen { url, .. } => url.clone(),
            crate::ctl_app::CtlOp::BrowserNavigate {
                to: NavTo::Url(url),
                ..
            } => url.clone(),
            _ => String::new(),
        };
        let (r, agent) = match op {
            crate::ctl_app::CtlOp::BrowserOpen { tab, url, agent } => {
                let r = self.browser_open(&tab, &url);
                if r.is_ok() {
                    self.mark_agent_panel(&tab);
                }
                (r, agent)
            }
            crate::ctl_app::CtlOp::BrowserNavigate { tab, to, agent } => {
                (self.browser_navigate(&tab, to), agent)
            }
            _ => (
                Err(CtlError::new(code::INTERNAL, "not a browser call")),
                false,
            ),
        };
        // The agent's instant browser call is part of its turn: the glow pulses (Flare Browser's `PULSE_S`). A mod's
        // or a plugin's open or navigate is not the agent working, and leaves the glow as it is.
        if agent && let Ok((tab, _)) = &r {
            self.web.agent_pulse(tab);
        }
        match r {
            Err(e) => {
                let _ = reply.send(Err(e));
            }
            Ok((tab, true)) => {
                let by = agent.then(|| crate::web_ctl::agent_label(self.agent_named(&tab)));
                self.web.wait_for_load(&tab, reply, deadline, &wanted, by);
            }
            Ok((tab, false)) => {
                let s = self.web.snapshot(&tab);
                let s = Settled {
                    url: self.panels.web_target(&tab).unwrap_or(s.url),
                    ..s
                };
                let answer = self.web_answer(&tab, &s);
                let _ = reply.send(Ok(answer));
            }
        }
    }

    /// `browser.look` and the calls that use the page (stage 4). The agent's own tab only (the dispatcher
    /// names it from the token); the answer is sent by the browser's messages, or by the person taking
    /// over. The glow and the cursor go up with the call. `browser.point` (rule 254) is checked the same way and puts the
    /// agent's arrow over the page; it is not a job.
    pub(super) fn ctl_browser_agent(&mut self, op: crate::ctl_app::CtlOp, reply: Reply) {
        let (tab, what, cancel) = match op {
            crate::ctl_app::CtlOp::BrowserAgent { tab, op, cancel } => (tab, Ok(op), cancel),
            crate::ctl_app::CtlOp::BrowserPoint { tab, req } => {
                (tab, Err(req), flare_ctl::CancelFlag::default())
            }
            _ => {
                let _ = reply.send(Err(CtlError::new(
                    code::INTERNAL,
                    "not an agent browser call",
                )));
                return;
            }
        };
        // The caller went away while this waited for the UI thread: nothing is started on the page.
        if cancel.is_set() {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the caller went away",
            )));
            return;
        }
        if !self.is_shell_tab(&tab) {
            let _ = reply.send(Err(CtlError::new(code::NO_TAB, "that tab is closed")));
            return;
        }
        // A mod's page is the mod's own: the browser tools do not look at it or click in it.
        if self.panels.mod_of(&tab).is_some() {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "the panel in this tab belongs to a mod; the browser tools drive a web page (open_page opens one)",
            )));
            return;
        }
        let Some(url) = self.panels.web_target(&tab) else {
            let _ = reply.send(Err(CtlError::new(
                code::UNAVAILABLE,
                "no web page is open in this tab; open_page (browser.open) opens one",
            )));
            return;
        };
        // A tab that is behind has no browser yet; the agent's call makes one, hidden.
        let app = self.panels.app_spec(&tab).cloned();
        self.sync_places();
        self.web.ensure_hidden(&tab, &url, app);
        match what {
            Ok(op) => {
                let label = crate::web_ctl::agent_label(self.agent_named(&tab));
                self.web.start_agent(&tab, op, &label, reply, cancel);
            }
            Err(req) => self.web.start_point(&tab, req, reply),
        }
        self.web_moved();
    }

    /// `view.html` and `view.diagram` (stage 5): the page is already written; the tab's panel shows it as
    /// a mini-app (the folder is the panel's from here on). The answer is sent when the page has loaded,
    /// and for a diagram when it has drawn (or said why not), by the browser's message.
    pub(super) fn ctl_show_app(
        &mut self,
        op: crate::ctl_app::CtlOp,
        reply: Reply,
        deadline: Instant,
    ) {
        let crate::ctl_app::CtlOp::ShowApp {
            tab,
            spec,
            title,
            diagram,
        } = op
        else {
            let _ = reply.send(Err(CtlError::new(code::INTERNAL, "not a mini-app call")));
            return;
        };
        if !self.is_shell_tab(&tab) {
            self.panels.remove_folder(spec);
            let _ = reply.send(Err(CtlError::new(code::NO_TAB, "that tab is closed")));
            return;
        }
        let url = spec.url.clone();
        if !self.panels.show_app(&tab, spec.clone(), &title) {
            let _ = reply.send(Err(CtlError::new(
                code::INTERNAL,
                "the mini-app could not be shown",
            )));
            return;
        }
        self.mark_agent_panel(&tab);
        self.refresh();
        // A tab that is behind (or whose slot has no place yet) gets its page made hidden, so the page
        // loads and a diagram draws whether or not anyone is looking.
        self.web.ensure_hidden(&tab, &url, Some(spec));
        self.panel_changed(&tab);
        if let Some((why, missing)) = self.web.failure(&tab) {
            let msg = if missing {
                format!(
                    "the WebView2 Runtime is not installed ({})",
                    crate::web_ctl::RUNTIME_URL
                )
            } else {
                format!("the web view could not be made: {why}")
            };
            let _ = reply.send(Err(CtlError::new(code::UNAVAILABLE, msg)));
            return;
        }
        self.web
            .wait_for_load_then(&tab, reply, deadline, &url, diagram, None);
        self.web_moved();
    }

    /// The apps' folder (startup): a folder is removed from here only.
    pub fn set_apps_root(&mut self, root: std::path::PathBuf) {
        self.panels.set_apps_root(root);
    }

    /// The person took over the front page (the e2e's stand-in for their click or key).
    pub fn web_user_input(&mut self) {
        let Some(app) = self.app() else { return };
        let outs = self.web.on_msg(&app, WebMsg::UserInput);
        self.apply_web(outs);
        self.web_moved();
    }

    /// A web link the person clicked, for the tab's browser panel ("Open web links in"). The system browser gets it in
    /// an account's sign-in tab, for an address `panel_address` refuses, and when the panel cannot show it; never a page
    /// that only the tab's linked computer has.
    pub(super) fn open_web_link(&mut self, tab: &str, url: &str) {
        if !flare_term::web_url::is_web_url(url) {
            return;
        }
        let sign_in = self
            .accounts
            .as_ref()
            .is_some_and(|h| h.borrow().is_sign_in_tab(tab));
        // A page that only the tab's computer has is the panel's, a sign-in too: nobody is signed in to it elsewhere.
        let address = if self.web.only_there(tab, url) {
            let Ok(address) = flare_surfaces::web::normalize_url(url) else {
                self.say_in_panel(
                    tab,
                    "Flare cannot open this address in the panel. It may hold a login, or be too long.",
                    "Cannot open that address here",
                    "Cannot open this address",
                );
                return;
            };
            Some(address)
        } else {
            flare_surfaces::link_place::panel_address(url)
        }
        .filter(|_| !sign_in);
        let for_panel = address.is_some();
        if address.is_some_and(|a| self.link_in_panel(tab, &a)) {
            self.web.link_sent(tab, url);
        } else if for_panel && self.web.is_remote(tab) {
            // Never the person's own browser: the panel says why it did not go there, or asks the question that is up.
            if self.web.popup_open(tab) {
                self.web.notice(tab, crate::web_ctl::POPUP_FIRST);
                self.refresh();
            }
        } else {
            (self.deps.open_url)(url);
        }
    }

    /// False when the panel does not take the person's link: a pop-up or a dialog is up on its page, or there is no
    /// browser.
    fn link_in_panel(&mut self, tab: &str, address: &str) -> bool {
        // The person's step, as an address in the bar (rule 1781): the page is theirs from now on, and a dialog up on
        // it is answered first. A mini-app's dialogs are held for the person too.
        if self.panels.web_target(tab).is_some()
            && !self.web.popup_open(tab)
            && self.web.person_steps(tab)
        {
            self.sync_page_dialog();
            return false;
        }
        self.browser_open(tab, address).is_ok()
    }

    /// Shows the page in the tab's panel. The bool: a browser is up for the tab, so the call waits.
    pub(super) fn browser_open(
        &mut self,
        tab: &str,
        url: &str,
    ) -> Result<(String, bool), CtlError> {
        if !self.is_shell_tab(tab) {
            return Err(CtlError::new(code::NO_TAB, "that tab is closed"));
        }
        // A pop-up over the page is the person's to finish (rule 250): the page behind it is not replaced.
        if self.web.popup_open(tab) {
            return Err(CtlError::new(code::UNAVAILABLE, crate::web_ctl::POPUP_OPEN));
        }
        // The agent sends the page somewhere: a dialog up on it is answered for that (rule 1781).
        self.web.leave_dialogs(tab);
        // A page whose renderer died is made again for the address (the refresh below opens it).
        self.web.recover(tab);
        // A tab that showed a mini-app gets a fresh view for the page (the app's view is its own kind).
        let had = self.web.has_tab(tab)
            && self.panels.web_target(tab).is_some()
            && !self.panels.is_app(tab);
        if !self.panels.show(tab, PanelKind::Web, url) {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "that address cannot be opened",
            ));
        }
        self.refresh();
        if had {
            // The tab already had a page: send it to the new address.
            self.web.go_to(tab, url);
            // No browser says that it loads while the page waits for its computer's ssh.
            if self.web.is_remote(tab) {
                self.refresh();
            }
        }
        // A tab that is behind gets its page made hidden, and the call waits for it to load (rule 1789), as an agent's
        // look there does: answering "not loaded" at once only sent the agent round again.
        if !self.web.has_tab(tab) {
            self.web.ensure_hidden(tab, url, None);
        }
        self.panel_changed(tab);
        if let Some((why, missing)) = self.web.failure(tab) {
            let msg = if missing {
                format!(
                    "the WebView2 Runtime is not installed ({})",
                    crate::web_ctl::RUNTIME_URL
                )
            } else {
                format!("{}: {why}", self.web.not_shown(tab))
            };
            return Err(CtlError::new(code::UNAVAILABLE, msg));
        }
        Ok((tab.to_string(), self.web.has_tab(tab)))
    }

    fn browser_navigate(&mut self, tab: &str, to: NavTo) -> Result<(String, bool), CtlError> {
        if !self.is_shell_tab(tab) {
            return Err(CtlError::new(code::NO_TAB, "that tab is closed"));
        }
        if self.panels.web_target(tab).is_none() {
            return Err(CtlError::new(
                code::UNAVAILABLE,
                "no web page is open in this tab; browser.open opens one",
            ));
        }
        // A pop-up over the page is the person's to finish (rule 250).
        if self.web.popup_open(tab) {
            return Err(CtlError::new(code::UNAVAILABLE, crate::web_ctl::POPUP_OPEN));
        }
        // A new size sends the page nowhere: it answers no dialog and waits for no load.
        if let NavTo::Size { size, rotated } = to {
            return self.browser_size(tab, size, rotated);
        }
        // The agent sends the page somewhere: a dialog up on it is answered for that (rule 1781).
        self.web.leave_dialogs(tab);
        // A page whose renderer died: an address starts it again, a step through its history cannot.
        if !matches!(to, NavTo::Url(_))
            && let Some((why, _)) = self.web.failure(tab)
        {
            return Err(CtlError::new(
                code::UNAVAILABLE,
                format!("{why}; browser.open opens the page again"),
            ));
        }
        if matches!(to, NavTo::Url(_)) && !self.panels.is_app(tab) {
            self.web.recover(tab);
        }
        let up = self.web.has_tab(tab);
        match to {
            NavTo::Url(url) => {
                if self.panels.is_app(tab) {
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        "a mini-app is one page and cannot go anywhere; open_page replaces it",
                    ));
                }
                if !self.panels.set_web_url(tab, &url) {
                    return Err(CtlError::new(
                        code::BAD_PARAMS,
                        "that address cannot be opened",
                    ));
                }
                if up {
                    self.web.go_to(tab, &url);
                }
                self.refresh();
                // A tab that is behind gets its page made hidden for the address, and the call waits (rule 1789).
                if !self.web.has_tab(tab) {
                    self.web.ensure_hidden(tab, &url, None);
                }
                self.panel_changed(tab);
            }
            NavTo::Back | NavTo::Forward | NavTo::Reload => {
                let nav = match to {
                    NavTo::Back => Nav::Back,
                    NavTo::Forward => Nav::Forward,
                    _ => Nav::Reload,
                };
                if !up {
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        "the page is not loaded yet; its tab is behind",
                    ));
                }
                if !self.web.can_go(tab, nav) {
                    return Err(CtlError::new(
                        code::UNAVAILABLE,
                        if nav == Nav::Back {
                            "there is no earlier page"
                        } else {
                            "there is no later page"
                        },
                    ));
                }
                self.web.nav(tab, nav);
            }
            // Answered above.
            NavTo::Size { .. } => {}
        }
        if let Some((why, _)) = self.web.failure(tab) {
            return Err(CtlError::new(code::UNAVAILABLE, why));
        }
        Ok((tab.to_string(), self.web.has_tab(tab)))
    }

    /// The agent lays its tab's page out at a size (`browser.navigate` with `size`; the tab, its page and the pop-up are
    /// checked). Once the person has picked a size it is theirs, the panel's own size too, and the agent is told so. The
    /// page's colours stay as they are.
    fn browser_size(
        &mut self,
        tab: &str,
        size: PageSize,
        rotated: bool,
    ) -> Result<(String, bool), CtlError> {
        let no = |why: String| Err(CtlError::new(code::UNAVAILABLE, why));
        if self.panels.is_app(tab) {
            return no(
                "only a web page has a size; the panel in this tab shows a mini-app or a mod"
                    .into(),
            );
        }
        if let Some((why, _)) = self.web.failure(tab) {
            return no(format!("{why}; browser.open opens the page again"));
        }
        if let Some(why) = self.web.dialog_refusal(tab) {
            return no(why);
        }
        if self.web.agent_op(tab).is_some() {
            return no(crate::web_ctl::AGENT_RUNS.into());
        }
        let old = self.panels.page_look(tab);
        if old.person {
            return no(format!(
                "the person chose the page size ({}); leave it",
                old.words()
            ));
        }
        let look = PageLook {
            size,
            rotated,
            ..old
        };
        if self.panels.set_page_look(tab, look) {
            self.refresh();
            self.panel_changed(tab);
        }
        Ok((tab.to_string(), false))
    }

    // ---- the e2e's reads ---------------------------------------------------------------------------

    /// Sets the browser zoom of the front tab's page (the e2e's seam).
    pub fn web_zoom(&mut self, factor: f64) -> bool {
        let Some(id) = self.front_id() else {
            return false;
        };
        let up = self.web.has_tab(&id);
        if up {
            self.web.set_zoom(&id, factor);
        }
        up
    }

    /// Starts a script in the front tab's page (the e2e's seam; the answer comes from `web_script_result`).
    pub fn web_script(&mut self, js: &str) -> Option<u64> {
        let id = self.front_id()?;
        self.web
            .has_tab(&id)
            .then(|| self.web.start_script(&id, js))
    }

    /// The answer of the latest script started (None while it runs).
    pub fn web_script_latest(&self) -> Option<Result<String, String>> {
        self.web.script_latest()
    }

    /// What the web panel is, for the `web.state` probe.
    pub fn web_probe(&self) -> Value {
        let front = self.front_id();
        let tab = front.as_deref().filter(|t| self.web.has_tab(t));
        let probe = tab.and_then(|t| self.web.probe(t));
        let views: Vec<Value> = self
            .web
            .tab_ids()
            .iter()
            .map(|t| {
                let p = self.web.probe(t);
                json!({
                    "tab": t,
                    "visible": p.as_ref().map(|p| p.visible),
                    "bounds": p.as_ref().map(|p| json!({"x": p.bounds.x, "y": p.bounds.y, "w": p.bounds.w, "h": p.bounds.h})),
                    "url": self.web.tab_url(t),
                })
            })
            .collect();
        json!({
            "views": views,
            "controllers": self.web.controllers(),
            "backend": self.web.has_backend(),
            "front": front,
            "has_tab": tab.is_some(),
            "phase": self.web.phase_name(),
            "shown_tab": self.web.shown_tab(),
            "has_still": self.web.has_still(),
            "page_focus": self.web.has_focus(),
            "popup_open": tab.is_some_and(|t| self.web.popup_open(t)),
            // The page's dialogs held for an answer (rule 1781), and the one on Flare's dialog.
            "dialogs": tab.map(|t| self.web.dialogs_of(t).iter().map(|d| json!({
                "kind": d.kind.word(),
                "agent": d.agent,
                "message": d.message,
            })).collect::<Vec<_>>()),
            "page_dialog_shown": self.page_dialog_shown.is_some(),
            // The browser's own file picker is allowed on the page now (the person's page on screen, rule 1781).
            "native_ui": tab.is_some_and(|t| self.web.native_ok(t)),
            "agent": front.as_deref().map(|t| json!({
                "op": self.web.agent_op(t),
                "refs": self.web.agent_refs(t),
                "using": self.web.using_text(t),
                "keys_heard": self.web.agent_keys_heard(),
            })),
            "cursor": self.web.cursor_probe(),
            "arrows": self.web.arrow_probe(),
            "url": tab.and_then(|t| self.web.tab_url(t)),
            "controller": probe.map(|p| json!({
                "bounds": {"x": p.bounds.x, "y": p.bounds.y, "w": p.bounds.w, "h": p.bounds.h},
                "visible": p.visible,
                "url": p.url,
                "title": p.title,
                "browser_pid": p.browser_pid,
                "profile": p.profile,
                "private": p.private,
                "autofill": p.autofill,
                "popups": p.popups.iter().map(|q| json!({
                    "bounds": {"x": q.bounds.x, "y": q.bounds.y, "w": q.bounds.w, "h": q.bounds.h},
                    "visible": q.visible,
                    "url": q.url,
                    "autofill": q.autofill,
                })).collect::<Vec<_>>(),
                "children": p.child_windows.iter().map(|(c, r)| json!({
                    "class": c,
                    "x": r.x, "y": r.y, "w": r.w, "h": r.h,
                })).collect::<Vec<_>>(),
            })),
            // The size and the colours chosen for the page, and how far it is scaled down to fit.
            "page": tab.map(|t| {
                let look = self.panels.page_look(t);
                json!({
                    "size": look.size.name(),
                    "rotated": look.rotated,
                    "scheme": look.scheme.name(),
                    "person": look.person,
                    "k": self.web.page_scale(t),
                })
            }),
        })
    }
}
