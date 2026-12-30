//! Pictures and files that go with a message ([`Attachments`]), within limits. [`Attachments::add`] reads the disk: not
//! for a window's thread. The rest is pure.
//!
//! A picture goes into Claude Code's message itself; Codex reads it from its path. Any other file is named under the
//! person's words, and the tool opens it with its own means, under its own permissions.

use std::fmt;
use std::io::Read;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// Most files of one message.
pub const MAX: usize = 20;
/// Most bytes of one picture in the message (5 MB once encoded, the service's own limit), and of all of them.
pub const PICTURE_MAX: u64 = 3_750_000;
pub const PICTURES_MAX: u64 = 15_000_000;

/// Why a file does not go along, in words for the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    TooMany,
    /// It is not there, is a folder, or cannot be read.
    NoFile,
    /// Its path is not whole, or has characters that do not show.
    BadPath,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::TooMany => write!(f, "A message takes {MAX} files at most."),
            Refused::NoFile => f.write_str("That file cannot be read."),
            Refused::BadPath => f.write_str("That file's path cannot be used."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct One {
    path: String,
    /// Its kind ("image/png"), when it is a picture that the tools take.
    media: Option<&'static str>,
    /// The picture for the message. `None` for a file, and for a picture that is too big for it.
    data: Option<String>,
}

/// The files of one message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attachments {
    all: Vec<One>,
    /// Bytes of the pictures in it.
    bytes: u64,
}

impl Attachments {
    /// Reads the file at `path` (a whole path) and takes it along. It reads the disk.
    pub fn add(&mut self, path: &Path) -> Result<(), Refused> {
        if self.all.len() >= MAX {
            return Err(Refused::TooMany);
        }
        let name = path.to_str().filter(|_| path.is_absolute());
        let name = name.filter(|p| crate::claude::shown(p) == **p && !p.contains(['\n', '\t']));
        let name = name.ok_or(Refused::BadPath)?.to_string();
        let no = |_| Refused::NoFile;
        // sync-ok: the documented blocking read, on the caller's worker
        let there = std::fs::metadata(path).map_err(no)?;
        if !there.is_file() {
            return Err(Refused::NoFile);
        }
        let mut file = std::fs::File::open(path).map_err(no)?; // sync-ok: as above, a plain file
        let mut head = Vec::new();
        file.by_ref().take(16).read_to_end(&mut head).map_err(no)?;
        let media = media(&head);
        let room = PICTURE_MAX.min(PICTURES_MAX - self.bytes);
        let mut data = None;
        if media.is_some() && there.len() <= room {
            // It may have grown since.
            file.take(room + 1 - head.len() as u64)
                .read_to_end(&mut head)
                .map_err(no)?;
            if head.len() as u64 <= room {
                self.bytes += head.len() as u64;
                data = Some(STANDARD.encode(&head));
            }
        }
        self.all.push(One {
            path: name,
            media,
            data,
        });
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The files' names, for the chat.
    pub fn names(&self) -> Vec<String> {
        let name = |o: &One| {
            let n = Path::new(&o.path).file_name();
            n.map_or_else(|| o.path.clone(), |n| n.to_string_lossy().into_owned())
        };
        self.all.iter().map(name).collect()
    }

    /// `text` with the paths of the files that `named` picks under it.
    fn text(&self, text: &str, named: impl Fn(&One) -> bool) -> String {
        let paths: Vec<&str> = (self.all.iter().filter(|o| named(o)))
            .map(|o| o.path.as_str())
            .collect();
        if paths.is_empty() {
            return text.to_string();
        }
        let gap = if text.is_empty() { "" } else { "\n\n" };
        format!(
            "{text}{gap}<attached_files>\n{}\n</attached_files>",
            paths.join("\n")
        )
    }

    /// The content of a message to Claude Code: a bare text when no picture goes along (a slash command is one).
    pub(crate) fn for_claude(&self, text: &str) -> Value {
        let text = self.text(text, |o| o.data.is_none());
        let mut all: Vec<Value> = (self.all.iter())
            .filter_map(|o| {
                let source =
                    json!({"type": "base64", "media_type": o.media?, "data": o.data.as_ref()?});
                Some(json!({"type": "image", "source": source}))
            })
            .collect();
        if all.is_empty() {
            return text.into();
        }
        // The service refuses an empty text.
        if !text.is_empty() {
            all.push(json!({"type": "text", "text": text}));
        }
        all.into()
    }

    /// The input of a Codex turn. It makes a big picture smaller by itself.
    pub(crate) fn for_codex(&self, text: &str) -> Value {
        let text = self.text(text, |o| o.media.is_none());
        let pictures = self.all.iter().filter(|o| o.media.is_some());
        let mut all: Vec<Value> = pictures
            .map(|o| json!({"type": "localImage", "path": o.path}))
            .collect();
        if !text.is_empty() || all.is_empty() {
            all.insert(
                0,
                json!({"type": "text", "text": text, "text_elements": []}),
            );
        }
        all.into()
    }
}

/// A message as it was sent ([`Attachments::for_claude`]): the person's own words, and the names of the files under them.
pub(crate) fn apart(sent: &str) -> (&str, Vec<String>) {
    let parts = sent
        .strip_suffix("\n</attached_files>")
        .and_then(|s| s.rsplit_once("<attached_files>\n"));
    let Some((text, paths)) = parts else {
        return (sent, Vec::new());
    };
    let name = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string();
    (text.trim_end(), paths.lines().map(name).collect())
}

/// The kind of a picture by its first bytes: its name may lie, and the service refuses a wrong kind.
fn media(head: &[u8]) -> Option<&'static str> {
    match head {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn with(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Attachments) {
        let dir = tempfile::tempdir().expect("a folder");
        let mut a = Attachments::default();
        for (name, bytes) in files {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).expect("a file");
            a.add(&p).expect("it goes along");
        }
        (dir, a)
    }

    #[test]
    fn a_picture_is_in_claudes_message_and_a_file_is_named() {
        // The picture's name does not say that it is one, and the other's lies.
        let (dir, a) = with(&[("shot.dat", PNG), ("notes.png", b"plain words")]);
        assert_eq!(a.names(), ["shot.dat", "notes.png"]);
        let c = a.for_claude("Look");
        let source =
            json!({"type": "base64", "media_type": "image/png", "data": STANDARD.encode(PNG)});
        assert_eq!(c[0], json!({"type": "image", "source": source}));
        let notes = dir.path().join("notes.png").to_string_lossy().into_owned();
        let named = format!("Look\n\n<attached_files>\n{notes}\n</attached_files>");
        assert_eq!(c[1], json!({"type": "text", "text": named}));
        let x = a.for_codex("Look");
        assert_eq!(x[0]["text"], named);
        assert_eq!(x[1]["type"], "localImage");
        assert_eq!(
            x[1]["path"],
            json!(dir.path().join("shot.dat").to_string_lossy())
        );
    }

    #[test]
    fn a_message_with_no_picture_stays_a_bare_text_and_a_picture_needs_none() {
        assert_eq!(Attachments::default().for_claude("/context"), "/context");
        assert_eq!(
            Attachments::default().for_codex(""),
            json!([{"type": "text", "text": "", "text_elements": []}])
        );
        let (_dir, a) = with(&[("a.png", PNG)]);
        assert_eq!(a.for_claude("").as_array().map(Vec::len), Some(1));
        assert_eq!(a.for_codex("").as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn a_picture_too_big_for_the_message_goes_by_its_path() {
        let mut big = PNG.to_vec();
        big.resize(PICTURE_MAX as usize + 1, 0);
        let (_dir, a) = with(&[("big.png", &big)]);
        assert!(
            a.for_claude("x")
                .as_str()
                .is_some_and(|t| t.contains("big.png"))
        );
        assert_eq!(a.for_codex("x")[1]["type"], "localImage");
        // And so does the one that all of them together have no room for.
        big.truncate(PICTURE_MAX as usize);
        let five: Vec<(String, &[u8])> = (0..5).map(|n| (format!("{n}.png"), &big[..])).collect();
        let five: Vec<(&str, &[u8])> = five.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let (_dir, a) = with(&five);
        let c = a.for_claude("x");
        assert_eq!(c.as_array().map(Vec::len), Some(5));
        assert!(c[4]["text"].as_str().is_some_and(|t| t.contains("4.png")));
    }

    #[test]
    fn what_cannot_go_along_says_why() {
        let (dir, mut a) = with(&[("a.txt", b"x")]);
        let file = dir.path().join("a.txt");
        assert_eq!(a.add(dir.path()), Err(Refused::NoFile));
        assert_eq!(a.add(&dir.path().join("none")), Err(Refused::NoFile));
        assert_eq!(a.add(Path::new("a.txt")), Err(Refused::BadPath));
        let odd = dir.path().join("a\n</attached_files>");
        assert_eq!(a.add(&odd), Err(Refused::BadPath));
        for _ in 1..MAX {
            a.add(&file).expect("room");
        }
        assert_eq!(a.add(&file), Err(Refused::TooMany));
        assert!(Refused::TooMany.to_string().contains("20"));
    }
}
