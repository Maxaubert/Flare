//! Claude Code's full screen stays the person's choice in a tab (rule 2218).
//!
//! Claude counts a full-screen start that ended within 10 seconds as a failed one. After two of them it turns full
//! screen off on that computer until its next update, and says so once. A restart of Flare or of the computer right
//! after the tabs came back ends every Claude that early, and without full screen Claude never asks for the mouse: no
//! option of a question can be clicked. `CLAUDE_CODE_NO_FLICKER=1` is Claude's own word for "full screen, and do not
//! count this start" (code.claude.com/docs/en/fullscreen, read 2026-12-31).

use std::path::PathBuf;

const FULLSCREEN: &str = "CLAUDE_CODE_NO_FLICKER";
const CLASSIC: &str = "CLAUDE_CODE_DISABLE_ALTERNATE_SCREEN";

/// The variable a tab's shell gets on top of `env`: only when the person's Claude settings say `"tui": "fullscreen"`,
/// and never over a word of their own in the environment. BLOCKING (reads one small file): for a worker thread.
pub fn keep_fullscreen(env: &[(String, String)]) -> Option<(String, String)> {
    let get = |name: &str| {
        (env.iter())
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.trim().is_empty())
    };
    if get(FULLSCREEN).is_some() || get(CLASSIC).is_some() {
        return None;
    }
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let dir = match get("CLAUDE_CONFIG_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(get(home)?).join(".claude"),
    };
    // sync-ok: a shell is started on a worker thread, and this is one small file of this PC
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    says_fullscreen(&text).then(|| (FULLSCREEN.to_string(), "1".to_string()))
}

/// Pure: whether the text of a Claude `settings.json` asks for full screen.
fn says_fullscreen(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
        .is_ok_and(|v| v["tui"].as_str() == Some("fullscreen"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        (pairs.iter())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Rule 2218: the settings of the account the tab runs under decide, and a word in the environment stands.
    #[test]
    fn a_tab_keeps_the_full_screen_the_person_chose() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().to_str().unwrap();
        let other = d.path().join("other");
        std::fs::create_dir_all(d.path().join(".claude")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let other = other.to_str().unwrap();
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let set = Some((FULLSCREEN.to_string(), "1".to_string()));
        assert_eq!(keep_fullscreen(&env(&[(var, home)])), None, "no settings");
        let file = d.path().join(".claude").join("settings.json");
        std::fs::write(&file, "\u{feff}{\"tui\": \"fullscreen\"}").unwrap();
        assert_eq!(keep_fullscreen(&env(&[(var, home)])), set);
        assert_eq!(
            keep_fullscreen(&env(&[(var, home), ("CLAUDE_CONFIG_DIR", other)])),
            None,
            "another account's settings"
        );
        for own in [(FULLSCREEN, "0"), (CLASSIC, "1")] {
            assert_eq!(keep_fullscreen(&env(&[(var, home), own])), None);
        }
        assert_eq!(keep_fullscreen(&[]), None);
    }

    #[test]
    fn only_the_word_fullscreen_counts() {
        for t in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"tui":"default"}"#,
            r#"{"tui":true}"#,
        ] {
            assert!(!says_fullscreen(t), "{t}");
        }
    }
}
