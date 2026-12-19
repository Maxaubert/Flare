//! A page's dialog on Flare's own dialog (rule 1781): the words a browser gives them ("example.com says", "Leave
//! site?"), OK and Cancel, and a line of text for a `prompt`. The browser's own dialog is never shown; the hold and the
//! agent's side are `web_ctl::dialogs`.

use flare_web::DialogKind;

use crate::web_ctl::PageDialog;

/// What Flare's dialog shows for a page's dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageDialogView {
    pub title: String,
    /// The page's message, plain text (never read as markdown).
    pub body: String,
    pub primary: &'static str,
    /// Cancel is in the row (not for an `alert`, which has OK only).
    pub cancel: bool,
    /// The prompt's line of text and what it starts with (None: no field).
    pub field: Option<String>,
    /// Cancel has the focus at first (a confirm and the leave question): an Enter meant elsewhere says no.
    pub default_cancel: bool,
    /// A second, hidden line for a password under the first (a site's sign-in).
    pub password: bool,
}

/// The heading of a script dialog, as a browser words it: "example.com says", or "This page says" with no site.
pub fn heading(site: &str) -> String {
    if site.is_empty() {
        "This page says".to_string()
    } else {
        format!("{site} says")
    }
}

/// The dialog for `d`.
pub fn page_dialog_view(d: &PageDialog) -> PageDialogView {
    match d.kind {
        DialogKind::Leave => PageDialogView {
            title: "Leave site?".to_string(),
            body: "Changes you made may not be saved.".to_string(),
            primary: "Leave",
            cancel: true,
            field: None,
            default_cancel: true,
            password: false,
        },
        // The browser's own sign-in window is never shown (rule 1781): Flare asks for the user name and password, for
        // this site only, and Cancel is the default.
        DialogKind::SignIn => PageDialogView {
            title: if d.site.is_empty() {
                "Sign in".to_string()
            } else {
                format!("Sign in to {}", d.site)
            },
            body: "The site asks for a user name and password. Flare sends them to this site only and keeps neither."
                .to_string(),
            primary: "Sign in",
            cancel: true,
            field: Some(String::new()),
            default_cancel: true,
            password: true,
        },
        kind => PageDialogView {
            title: heading(&d.site),
            body: d.message.clone(),
            primary: "OK",
            cancel: kind != DialogKind::Alert,
            field: (kind == DialogKind::Prompt).then(|| d.default.clone()),
            default_cancel: kind == DialogKind::Confirm,
            password: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(kind: DialogKind) -> PageDialog {
        PageDialog {
            id: 1,
            kind,
            message: "Sure?".into(),
            default: "Max".into(),
            site: "example.com".into(),
            agent: false,
            until: 0,
            text: None,
            label: String::new(),
        }
    }

    #[test]
    fn each_kind_has_a_browsers_words_and_buttons() {
        let v = page_dialog_view(&d(DialogKind::Alert));
        assert_eq!(
            (
                v.title.as_str(),
                v.body.as_str(),
                v.primary,
                v.cancel,
                v.field
            ),
            ("example.com says", "Sure?", "OK", false, None)
        );
        assert!(!v.default_cancel);
        let v = page_dialog_view(&d(DialogKind::Confirm));
        assert!(v.cancel && v.field.is_none() && v.primary == "OK" && v.default_cancel);
        let v = page_dialog_view(&d(DialogKind::Prompt));
        assert_eq!(v.field.as_deref(), Some("Max"));
        assert!(v.cancel && !v.default_cancel);
        let v = page_dialog_view(&d(DialogKind::Leave));
        assert_eq!((v.title.as_str(), v.primary), ("Leave site?", "Leave"));
        assert!(v.cancel && v.default_cancel);
        assert_eq!(heading(""), "This page says");
        assert!(!v.password);
    }

    #[test]
    fn a_sign_in_asks_for_a_name_and_a_password_with_cancel_first() {
        let v = page_dialog_view(&d(DialogKind::SignIn));
        assert_eq!(
            (v.title.as_str(), v.primary, v.field.as_deref()),
            ("Sign in to example.com", "Sign in", Some(""))
        );
        assert!(v.cancel && v.default_cancel && v.password);
        // The server's own words (its realm) are never shown as Flare's.
        assert!(!v.body.contains("Sure?"));
    }
}
