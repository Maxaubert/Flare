//! The "/" menu: which commands and skills of a tool are of use in a chat, and a message as its tool wants it. Pure. The
//! lists come from [`crate::run::claude_commands`] and [`crate::run::codex_skills`] before the first message, and from a
//! Claude Code that runs ([`crate::Event::Commands`]). All of them went through [`useful`].

use crate::claude::{cut, shown};
use crate::event::Command;
use crate::page::Agent;

const NAME_MAX: usize = 100;
const ABOUT_MAX: usize = 160;

/// Claude Code's own that do nothing in a chat: they are about its terminal, or change the session or the model behind the
/// app's back. A plugin's or a project's own command has another name.
const HIDDEN: [&str; 34] = [
    "add-dir",
    "agents",
    "auto-mode-setup",
    "autocompact",
    "color",
    "config",
    "doctor",
    "effort",
    "exit",
    "extra-usage",
    "fast",
    "focus",
    "heapdump",
    "hooks",
    "ide",
    "import",
    "keybindings-help",
    "list-agents",
    "login",
    "logout",
    "mcp",
    "model",
    "output-style",
    "permissions",
    "plugin-authoring",
    "reload-plugins",
    "reload-skills",
    "rename",
    "resume",
    "statusline",
    "terminal-setup",
    "theme",
    "usage-credits",
    "workflow-launch-exec",
];

/// The ones that are of use in the chat, each once. A name is put into a message, so it must be one word.
pub fn useful(agent: Agent, all: Vec<Command>) -> Vec<Command> {
    let word = |n: &str| {
        !n.is_empty()
            && n.len() <= NAME_MAX
            && !n.starts_with("__")
            && n.chars().all(|c| c.is_alphanumeric() || ":_-.".contains(c))
    };
    let line = |t: &str| {
        let one: Vec<&str> = t.split_whitespace().collect();
        cut(&shown(&one.join(" ")), ABOUT_MAX)
    };
    let mut out: Vec<Command> = Vec::new();
    for c in all {
        let hidden = agent == Agent::Claude && HIDDEN.contains(&c.name.as_str());
        if hidden || !word(&c.name) || out.iter().any(|o| o.name == c.name) {
            continue;
        }
        out.push(Command {
            about: line(&c.about),
            args: line(&c.args),
            name: c.name,
        });
    }
    out
}

/// A message as its tool wants it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    /// It is a command of Claude Code's: with anything before it (a copy of another chat, a note) it would be plain text.
    pub alone: bool,
}

/// The person's `text` for the tool, with what it offers (`Chat::commands`). Codex names a skill with `$`. The chat keeps
/// what the person typed.
pub fn said(agent: Agent, known: &[Command], text: &str) -> Said {
    let own = text.trim_start();
    let word = own
        .strip_prefix('/')
        .and_then(|t| t.split(char::is_whitespace).next());
    let is = word.is_some_and(|w| known.iter().any(|c| c.name == w));
    match (is, agent) {
        (true, Agent::Codex) => Said {
            text: format!("${}", &own[1..]),
            alone: false,
        },
        (true, Agent::Claude) => Said {
            text: own.to_string(),
            alone: true,
        },
        (false, _) => Said {
            text: text.to_string(),
            alone: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(names: &[&str]) -> Vec<Command> {
        let one = |n: &&str| Command {
            name: n.to_string(),
            about: "Does\n\u{202e}it".into(),
            args: String::new(),
        };
        names.iter().map(one).collect()
    }

    fn names(agent: Agent, of: &[&str]) -> Vec<String> {
        let all = useful(agent, all(of));
        all.into_iter().map(|c| c.name).collect()
    }

    #[test]
    fn the_menu_has_only_what_is_of_use_here() {
        let of = [
            "model",
            "__x",
            "compact",
            "compact",
            "two words",
            "",
            "clear",
            "init",
            "own:model",
        ];
        assert_eq!(
            names(Agent::Claude, &of),
            ["compact", "clear", "init", "own:model"]
        );
        // A skill of Codex's may have such a name.
        assert_eq!(names(Agent::Codex, &["model", "a b"]), ["model"]);
        let long = all(&["x"]).into_iter().map(|c| Command {
            about: "word ".repeat(ABOUT_MAX),
            ..c
        });
        let long = useful(Agent::Claude, long.collect());
        assert_eq!(long[0].about.chars().count(), ABOUT_MAX);
        let one = useful(Agent::Claude, all(&["x"]));
        assert_eq!(one[0].about, "Does \\u{202e}it");
    }

    #[test]
    fn a_command_goes_alone_and_codex_gets_its_own_mark() {
        let known = all(&["compact", "a:b"]);
        let of = |agent, t: &str| {
            let s = said(agent, &known, t);
            (s.text, s.alone)
        };
        let claude = |t: &str| of(Agent::Claude, t);
        assert_eq!(claude(" /compact now"), ("/compact now".into(), true));
        assert_eq!(claude("/a:b"), ("/a:b".into(), true));
        for plain in [
            "/compactor",
            "/",
            "/ compact",
            "see /compact",
            "/usr/bin",
            "!ls",
        ] {
            assert_eq!(claude(plain), (plain.into(), false));
            assert_eq!(of(Agent::Codex, plain), (plain.into(), false));
        }
        assert_eq!(
            of(Agent::Codex, "/a:b read\nthis"),
            ("$a:b read\nthis".into(), false)
        );
    }
}
