//! Whether a web link clicked in the terminal may open in the tab's browser panel ("Open web links in"). The panel
//! takes only an address it may open anyway (`web::normalize_url`), and never a sign-in: that belongs in the system
//! browser, where the person is signed in already. A page wrongly read as a sign-in only opens there too.

use url::Url;

use crate::web;

/// Whole path segments that say sign-in.
const SIGN_IN_SEGMENTS: &[&str] = &[
    "oauth",
    "oauth2",
    "authorize",
    "login",
    "signin",
    "sign-in",
    "devicelogin",
    "sso",
];

/// Whole labels of a host that say sign-in (`login.example.com`, `device.sso.eu-west-1.example.com`).
const SIGN_IN_LABELS: &[&str] = &["login", "auth", "accounts", "signin", "sso", "oauth"];

/// The address the browser panel opens for the link `url`, in its normal form. None when the link is the system
/// browser's: no http or https scheme, an address no panel may open, or a sign-in.
pub fn panel_address(url: &str) -> Option<String> {
    // `normalize_url` gives text with no scheme one of its own; a link must have it already.
    let lower = url.trim().to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return None;
    }
    web::normalize_url(url).ok().filter(|a| !is_sign_in(a))
}

/// True when the address reads as a sign-in: a path segment or a host label from the lists above, or a query that
/// asks for an OAuth grant.
pub fn is_sign_in(url: &str) -> bool {
    let Ok(u) = Url::parse(url) else {
        return false;
    };
    let segment = u.path_segments().is_some_and(|mut all| {
        all.any(|s| SIGN_IN_SEGMENTS.contains(&s.to_ascii_lowercase().as_str()))
    });
    // The parser gave the host in lower case already.
    let label = u
        .host_str()
        .is_some_and(|h| h.split('.').any(|l| SIGN_IN_LABELS.contains(&l)));
    let asks = |name: &str| u.query_pairs().any(|(k, _)| k == name);
    segment || label || (asks("client_id") && (asks("redirect_uri") || asks("response_type")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_takes_only_http_and_https_addresses_it_may_open() {
        for (link, want) in [
            ("https://a.example/x", "https://a.example/x"),
            ("HTTP://A.example", "http://a.example/"),
            ("http://localhost:5173/app", "http://localhost:5173/app"),
        ] {
            assert_eq!(panel_address(link).as_deref(), Some(want), "{link}");
        }
        let long = format!("https://a.example/{}", "x".repeat(2048));
        for bad in [
            "https://me:pw@a.example/",
            "https://github.com@evil.example/",
            "https://a.example/a b",
            "file:///C:/x",
            "javascript:alert(1)",
            "mailto:me@a.example",
            "about:blank",
            "a.example",
            "localhost:3000",
            "https://",
            "",
            long.as_str(),
        ] {
            assert_eq!(panel_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_sign_in_link_is_never_the_panels() {
        for link in [
            "https://claude.ai/oauth/authorize?code=true",
            "https://claude.ai/Login",
            "https://auth.openai.com/codex/device",
            "https://accounts.google.com/o/x",
            "https://github.com/login/device",
            "https://microsoft.com/devicelogin",
            "https://device.sso.eu-west-1.example.com/?user_code=A",
            "https://id.example/go?client_id=a&redirect_uri=http%3A%2F%2Flocalhost%2F",
            "https://id.example/go?response_type=code&client_id=a",
        ] {
            assert!(is_sign_in(link), "{link}");
            assert_eq!(panel_address(link), None, "{link}");
        }
        for link in [
            "https://blog.example/how-to-login",
            "https://authors.example/",
            "https://a.example/?client_id=a",
            "https://a.example/?redirect_uri=b",
            "https://a.example/docs#login",
            "https://a.example/x?next=/login",
        ] {
            assert!(!is_sign_in(link), "{link}");
            assert!(panel_address(link).is_some(), "{link}");
        }
    }
}
