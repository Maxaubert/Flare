//! The folders of a computer as a list and as a path (rule 1282): what a linked computer's `remote.ls` answers, read and
//! never trusted, and paths cut and joined by the rules of the computer they are on, whatever this one is. The folder
//! window (`crate::folder_window`) stands on it.
//!
//! The host's path must be a safe path (`remote_status::host_folder`), at most `LS_MAX` names are taken, and a name that
//! holds a separator, a control or invisible character, or is `.` or `..`, is left out. `remote.ls` is the viewer's own:
//! the agent's grant never reaches the `remote` namespace (rule S3, `grant.rs`).

use std::path::Path;
use std::time::Duration;

use flare_ctl::remote::LS_MAX;
use flare_tabs::sidebar_rows::PathRules;
use serde_json::Value;

use crate::remote_link::LinkError;

/// How long the window waits for one ask before it says the machine cannot be reached and offers Try
/// again (rule 1373). Long enough for the link to look for a machine that moved (`machine_follow`: a few short checks)
/// and for a host that answers at once; a slower answer that still comes is taken when it comes.
pub const LIST_LIMIT: Duration = Duration::from_secs(20);

/// Pure: the dialog's line for a machine that cannot be reached: nothing answered, its name was not found, or no
/// answer came within [`LIST_LIMIT`] (rule 1373).
pub fn unreachable_line(name: &str) -> String {
    format!("Cannot reach {name}. Check that it is on and on this network.")
}

/// The longest name the list takes (a longer one is no file name on any host Flare runs on).
const NAME_MAX: usize = 255;

/// One name in a host folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
}

/// A host folder as `remote.ls` named it: its path on the host, its names (folders first, then by name), and whether
/// the host left names out (`LS_MAX`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

/// Pure: whether a name from the host is one the list shows: no separator, no control or invisible character, not `.`
/// or `..`, not empty, not overlong.
fn plain_name(n: &str) -> bool {
    !n.is_empty()
        && n != "."
        && n != ".."
        && n.chars().count() <= NAME_MAX
        && !n.contains(['/', '\\'])
        && !n
            .chars()
            .any(|c| c.is_control() || flare_ctl::text::invisible(c))
}

/// Pure: the host's `remote.ls` answer read (rule 1282): its path a safe path, at most `LS_MAX` names, each a plain
/// name; a name that is not is left out. The line that says why not, for an answer that is no folder list.
pub fn parse_listing(v: &Value) -> Result<Listing, String> {
    let bad = || "the host's answer is no folder list".to_string();
    let path = v["path"].as_str().ok_or_else(bad)?;
    if !crate::remote_status::host_folder(path) {
        return Err(bad());
    }
    let all = v["entries"].as_array().ok_or_else(bad)?;
    let entries: Vec<Entry> = all
        .iter()
        .take(LS_MAX)
        .filter_map(|e| {
            let name = e["name"].as_str()?;
            plain_name(name).then(|| Entry {
                name: name.to_string(),
                dir: e["dir"].as_bool() == Some(true),
            })
        })
        .collect();
    Ok(Listing {
        path: path.to_string(),
        entries,
        truncated: v["truncated"].as_bool() == Some(true) || all.len() > LS_MAX,
    })
}

/// BLOCKING (a worker): a folder of this computer, by the same rules a linked one is answered with. Its path stays as it
/// was asked for, so a pinned folder on a server lists too.
pub fn listing_here(dir: &str) -> Result<Listing, String> {
    let v = crate::ctl_app::list_folder(Path::new(dir)).map_err(|e| e.message)?;
    let entries = v["entries"].as_array().into_iter().flatten();
    Ok(Listing {
        path: dir.to_string(),
        entries: entries
            .filter_map(|e| {
                Some(Entry {
                    name: e["name"].as_str()?.to_string(),
                    dir: e["dir"].as_bool() == Some(true),
                })
            })
            .collect(),
        truncated: v["truncated"].as_bool() == Some(true),
    })
}

/// One crumb of a path: its words and the folder it goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub label: String,
    pub path: String,
}

/// Pure: a host path's crumbs by the host's rules, root first. A PC's root is its drive (`C:`, going to `C:\`); a Mac's
/// or Linux's is `/`; a folder on a server starts at its share. `C:\Users\Admin` is `C:`, `Users`, `Admin`; `/Users/max` is `/`, `Users`, `max`.
pub fn crumbs(path: &str, rules: PathRules) -> Vec<Crumb> {
    let mut out = Vec::new();
    match rules {
        PathRules::Windows => {
            let p = path.replace('/', "\\");
            let b = p.as_bytes();
            let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
            let (root_label, root_path, rest) = if drive {
                (p[..2].to_string(), format!("{}\\", &p[..2]), &p[2..])
            } else if let Some(share) = share_of(&p) {
                (share.to_string(), share.to_string(), &p[share.len()..])
            } else {
                ("\\".to_string(), "\\".to_string(), p.as_str())
            };
            out.push(Crumb {
                label: root_label,
                path: root_path.clone(),
            });
            let mut at = root_path;
            for seg in rest.split('\\').filter(|s| !s.is_empty()) {
                if !at.ends_with('\\') {
                    at.push('\\');
                }
                at.push_str(seg);
                out.push(Crumb {
                    label: seg.to_string(),
                    path: at.clone(),
                });
            }
        }
        PathRules::Posix => {
            out.push(Crumb {
                label: "/".into(),
                path: "/".into(),
            });
            let mut at = String::new();
            for seg in path.split('/').filter(|s| !s.is_empty()) {
                at.push('/');
                at.push_str(seg);
                out.push(Crumb {
                    label: seg.to_string(),
                    path: at.clone(),
                });
            }
        }
    }
    out
}

/// `\\server\share` of a Windows path on a server.
fn share_of(p: &str) -> Option<&str> {
    let mut parts = p.strip_prefix("\\\\")?.splitn(3, '\\');
    let (server, share) = (parts.next()?, parts.next()?);
    (!server.is_empty() && !share.is_empty()).then(|| &p[..3 + server.len() + share.len()])
}

/// Pure: the folder `name` inside `path`, by the host's rules.
pub fn child(path: &str, name: &str, rules: PathRules) -> String {
    let sep = match rules {
        PathRules::Windows => '\\',
        PathRules::Posix => '/',
    };
    // A root (`C:\`, `/`) loses its separator here and gets it back below.
    let base = path.trim_end_matches(['/', '\\']);
    format!("{base}{sep}{name}")
}

/// Pure: what of `path` lies inside `base`, by the host's rules: "" for the folder itself, `None` when it is elsewhere.
pub fn below<'a>(path: &'a str, base: &str, rules: PathRules) -> Option<&'a str> {
    let seps: &[char] = match rules {
        PathRules::Windows => &['/', '\\'],
        PathRules::Posix => &['/'],
    };
    let base = base.trim_end_matches(seps);
    let (start, rest) = (path.get(..base.len())?, path.get(base.len()..)?);
    let same = match rules {
        PathRules::Windows => start
            .chars()
            .zip(base.chars())
            .all(|(a, b)| a.eq_ignore_ascii_case(&b) || (seps.contains(&a) && seps.contains(&b))),
        PathRules::Posix => start == base,
    };
    let inside = rest.trim_matches(seps);
    (same && (inside.is_empty() || rest.starts_with(seps))).then_some(inside)
}

/// The one line for a machine named `name` that gave no answer.
pub fn failure_words(name: &str, e: &LinkError) -> String {
    use crate::ssh_problem::{SshProblem, sort_down};
    match e {
        LinkError::Down(m)
            if matches!(
                sort_down(m),
                Some(SshProblem::NotAnswering | SshProblem::NotFound)
            ) =>
        {
            unreachable_line(name)
        }
        e => crate::machines::failure_line(name, e, flare_ctl::REMOTE_PROTOCOL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_ctl::{CtlError, code};
    use serde_json::json;

    fn listing(path: &str, names: &[(&str, bool)]) -> Listing {
        Listing {
            path: path.into(),
            entries: names
                .iter()
                .map(|(n, d)| Entry {
                    name: (*n).into(),
                    dir: *d,
                })
                .collect(),
            truncated: false,
        }
    }

    /// Rule 1282: the host's answer is read, never trusted: its path a safe path, a name with a separator, a control or
    /// invisible character, `.` or `..` left out, at most `LS_MAX` names, and anything else no folder list.
    #[test]
    fn a_hosts_listing_is_read_with_only_plain_names_and_a_safe_path() {
        let v = json!({
            "path": r"C:\Users\Admin",
            "entries": [
                {"name": "Documents", "dir": true},
                {"name": "..", "dir": true},
                {"name": ".", "dir": true},
                {"name": r"a\b", "dir": true},
                {"name": "a/b", "dir": false},
                {"name": "evil\u{1b}]0;x\u{7}", "dir": true},
                {"name": "zero\u{200b}width", "dir": true},
                {"name": "", "dir": true},
                {"name": 7, "dir": true},
                {"name": ".gitconfig", "dir": false},
                {"name": "notes.txt"},
            ],
            "truncated": false,
        });
        let l = parse_listing(&v).unwrap();
        assert_eq!(l.path, r"C:\Users\Admin");
        assert_eq!(
            l.entries,
            listing(
                "",
                &[
                    ("Documents", true),
                    (".gitconfig", false),
                    ("notes.txt", false)
                ]
            )
            .entries
        );
        assert!(!l.truncated);
        for bad in [
            json!({"entries": []}),
            json!({"path": r"\\evil\share", "entries": []}),
            json!({"path": "C:\\x\u{7}", "entries": []}),
            json!({"path": "/Users/max"}),
            json!({"path": "/Users/max", "entries": "x"}),
            json!(null),
        ] {
            assert!(parse_listing(&bad).is_err(), "{bad}");
        }
        // More names than LS_MAX: the first LS_MAX, and the list says it was cut.
        let many: Vec<Value> = (0..LS_MAX + 7)
            .map(|i| json!({"name": format!("f{i}"), "dir": false}))
            .collect();
        let l = parse_listing(&json!({"path": "/x", "entries": many})).unwrap();
        assert_eq!(l.entries.len(), LS_MAX);
        assert!(l.truncated);
        let l = parse_listing(&json!({"path": "/x", "entries": [], "truncated": true})).unwrap();
        assert!(l.truncated);
    }

    /// Rule 1282: crumbs, children and parents by the host's rules on any viewer: a PC's drive is its root (`C:`
    /// going to `C:\`), a Mac's `/`.
    #[test]
    fn crumbs_follow_the_hosts_path_rules() {
        let w = |p: &str| -> Vec<(String, String)> {
            crumbs(p, PathRules::Windows)
                .into_iter()
                .map(|c| (c.label, c.path))
                .collect()
        };
        let pairs = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        assert_eq!(
            w(r"C:\Users\Admin"),
            pairs(&[
                ("C:", r"C:\"),
                ("Users", r"C:\Users"),
                ("Admin", r"C:\Users\Admin")
            ])
        );
        assert_eq!(w(r"D:\"), pairs(&[("D:", r"D:\")]));
        assert_eq!(
            w("D:/src/flare/"),
            pairs(&[
                ("D:", r"D:\"),
                ("src", r"D:\src"),
                ("flare", r"D:\src\flare")
            ])
        );
        let p = |p: &str| -> Vec<(String, String)> {
            crumbs(p, PathRules::Posix)
                .into_iter()
                .map(|c| (c.label, c.path))
                .collect()
        };
        assert_eq!(
            p("/Users/max"),
            pairs(&[("/", "/"), ("Users", "/Users"), ("max", "/Users/max")])
        );
        assert_eq!(p("/"), pairs(&[("/", "/")]));
        assert_eq!(
            child(r"C:\Users\Admin", "Documents", PathRules::Windows),
            r"C:\Users\Admin\Documents"
        );
        assert_eq!(child(r"C:\", "Users", PathRules::Windows), r"C:\Users");
        assert_eq!(child("/", "Users", PathRules::Posix), "/Users");
        assert_eq!(child("/Users/max/", "p", PathRules::Posix), "/Users/max/p");
    }

    /// A pinned folder on a server lists and has a way up to its share, never above it.
    #[test]
    fn a_folder_on_a_server_starts_at_its_share() {
        let c = crumbs(r"\\server\share\a\b", PathRules::Windows);
        let paths: Vec<&str> = c.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                r"\\server\share",
                r"\\server\share\a",
                r"\\server\share\a\b"
            ]
        );
        let c = crumbs(r"\\server\share", PathRules::Windows);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn a_folder_is_below_another_only_at_a_separator() {
        use PathRules::{Posix, Windows};
        assert_eq!(below(r"C:\Work\a\b", r"c:\work", Windows), Some(r"a\b"));
        assert_eq!(below(r"C:\work", r"C:\work\", Windows), Some(""));
        assert_eq!(below(r"C:\worker", r"C:\work", Windows), None);
        assert_eq!(below(r"C:\work", r"C:\", Windows), Some("work"));
        assert_eq!(below(r"C:\", r"C:\work", Windows), None);
        assert_eq!(below("/work/a", "/", Posix), Some("work/a"));
        assert_eq!(below("/", "/", Posix), Some(""));
        assert_eq!(below("/Work", "/work", Posix), None);
        assert_eq!(below("/w\u{f8}rk/a", "/w\u{f8}rk", Posix), Some("a"));
    }

    #[test]
    fn a_folder_here_lists_its_folders_first_and_a_missing_one_says_why() {
        let tmp = tempfile::tempdir().expect("tmp");
        std::fs::create_dir(tmp.path().join("inner")).expect("dir");
        std::fs::write(tmp.path().join("a.txt"), "x").expect("file");
        let dir = tmp.path().to_string_lossy().into_owned();
        let l = listing_here(&dir).expect("it lists");
        assert_eq!(l.path, dir);
        assert_eq!(
            l.entries,
            listing("", &[("inner", true), ("a.txt", false)]).entries
        );
        assert!(listing_here(&format!("{dir}/gone")).is_err());
    }

    /// A machine that does not answer says so in full, with what to check (rule 1373); a refusal names the host.
    #[test]
    fn a_failed_ask_is_one_line() {
        let down = |m: &str| failure_words("Mac Mini", &LinkError::Down(m.into()));
        assert_eq!(
            down("the link ended; ssh said: ssh: connect to host mini port 22: Connection refused"),
            "Cannot reach Mac Mini. Check that it is on and on this network."
        );
        assert_eq!(
            down(
                "the link ended; ssh said: ssh: Could not resolve hostname mini: No such host is known."
            ),
            unreachable_line("Mac Mini")
        );
        // Another key there is not "cannot reach": it is the identity line.
        assert_eq!(
            down("the link ended; ssh said: Host key verification failed."),
            "Its identity changed. Pair again"
        );
        let refused = CtlError::new(code::NOT_FOUND, "that folder cannot be read on the host");
        assert_eq!(
            failure_words("Mac Mini", &LinkError::Refused(refused)),
            "Mac Mini said: that folder cannot be read on the host"
        );
    }
}
