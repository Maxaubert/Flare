//! The chat's page as the browser shows it (the chat in a tab, plan 2.1): one view for the window, in a browser
//! and a private profile of its own, with no network. Its document is a text Flare holds: the host answers the one
//! address below from memory and refuses every other request, so there is no folder and no file behind it.
//!
//! The rules both hosts and the stand-in share are here: which address is the page, which message is taken and what
//! the document is served with.

use std::path::{Path, PathBuf};

use crate::app::AppSpec;

/// The host name the chat's page is served on. No mini-app and no plugin gets it (theirs start with
/// `flare-app-` and `flare-mod-`).
pub const HOST: &str = "flare-chat.local";
/// The one address the view may show.
pub const URL: &str = "https://flare-chat.local/index.html";
/// One message of the page is at most this many bytes; a longer one is dropped.
pub const MESSAGE_MAX: usize = 1024 * 1024;

/// The chat's view as the host's walls read it: a page of its own host with no network and no folder.
pub fn spec() -> AppSpec {
    AppSpec {
        host: HOST.to_string(),
        folder: PathBuf::new(),
        url: URL.to_string(),
        allow_network: false,
        module: None,
        source: None,
    }
}

/// Is this view the chat's?
pub fn is_chat(app: &AppSpec) -> bool {
    app.module.is_none() && app.host == HOST
}

/// The folder of the chat's own browser, beside the web panel's.
pub fn env_folder(data_dir: &Path) -> PathBuf {
    crate::app::sibling_folder(data_dir, "chat")
}

/// Is this request the chat's document? Everything else is refused, also on its own host.
pub fn is_document(uri: &str) -> bool {
    uri == URL
}

/// Is a message taken: from the chat's own page, not empty and within the limit.
pub fn message_ok(source: &str, text: &str) -> bool {
    crate::app::nav_allowed(source, URL) && !text.is_empty() && text.len() <= MESSAGE_MAX
}

/// The response headers of the document. The policy lets nothing in but the page's own inline code and `data:` and
/// `blob:` pictures and fonts, and nothing out; the page's own `<meta>` policy (a nonce) narrows it further.
pub fn headers() -> String {
    "Content-Type: text/html; charset=utf-8\r\n\
     Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
     img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'none'; \
     object-src 'none'; base-uri 'none'; form-action 'none'\r\n\
     X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\n\
     Cross-Origin-Resource-Policy: same-origin"
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_document_itself_is_served() {
        assert!(is_document(URL));
        for bad in [
            "https://flare-chat.local/",
            "https://flare-chat.local/other.js",
            "https://flare-chat.local/index.html?x=1",
            "http://flare-chat.local/index.html",
            "https://example.com/index.html",
            "data:text/html,x",
            "file:///C:/index.html",
        ] {
            assert!(!is_document(bad), "{bad}");
        }
    }

    #[test]
    fn a_message_is_taken_from_the_chats_page_up_to_one_megabyte() {
        assert!(message_ok(URL, "{}"));
        assert!(!message_ok(URL, ""));
        assert!(!message_ok("https://example.com/index.html", "{}"));
        assert!(!message_ok("about:blank", "{}"));
        assert!(message_ok(URL, &"a".repeat(MESSAGE_MAX)));
        assert!(!message_ok(URL, &"a".repeat(MESSAGE_MAX + 1)));
        // Bytes, not letters.
        assert!(!message_ok(URL, &"\u{e6}".repeat(MESSAGE_MAX / 2 + 1)));
    }

    #[test]
    fn the_chat_has_a_browser_folder_of_its_own_and_no_network() {
        let data = Path::new("C:/x/WebView2");
        let own = env_folder(data);
        assert_ne!(own, data);
        for other in [
            crate::app::env_folder(data, false),
            crate::app::env_folder(data, true),
            crate::modview::env_folder(data),
            crate::modview::net_env_folder(data),
        ] {
            assert_ne!(own, other);
        }
        let s = spec();
        assert!(is_chat(&s) && !s.allow_network);
        assert!(!is_chat(&AppSpec {
            host: "flare-app-1.local".into(),
            ..s
        }));
    }

    #[test]
    fn the_documents_headers_are_one_block_that_lets_nothing_out() {
        let h = headers();
        assert!(h.contains("default-src 'none'") && h.contains("connect-src 'none'"));
        assert!(!h.contains("https:") && !h.contains("'self'") && !h.contains("'unsafe-eval'"));
        for line in h.split("\r\n") {
            assert!(line.contains(": ") && !line.starts_with(' '), "{line}");
            assert!(!line.contains('\n'));
        }
    }
}
