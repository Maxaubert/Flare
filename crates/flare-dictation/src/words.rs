//! The person's own words: names and words dictation gets wrong, and the one step that puts them right.
//!
//! The rewrite runs once, on the final text, after `clean_transcript` (which still only removes). It is timid on
//! purpose: text typed into a prompt cannot be taken back, so a missed match is better than a wrong one. No second
//! model and no network: a list, a few exact rules and one narrow guess. An empty list gives the text back as is.
//!
//! THE RULES, strictest first
//! - A match is whole words only: a compound written as one word stays, one with a hyphen works. Anything that looks
//!   like code (a path, an address, a file name, a flag) is never touched.
//! - A spelling from "Sounds like" is always rewritten, whatever its capitals. So is one with 's after it.
//! - The wanted word itself gets its capitals back only when it is not an ordinary word.
//! - The wanted word heard in two, or its two words heard as one: the same letters only.
//! - A bare ending (s, and the Norwegian en, et, er, ene) is kept after a name that is long enough.
//! - A near match: one long word with the same sound and at most a letter or two apart, which is not an ordinary word
//!   and is near one name only.
//! - What was written is never read again, so one entry cannot feed another.
//!
//! The text travels as a bracketed paste, so a stored word must not bring back a control character the cleaner took
//! out: loading and saving both take them (rules 2 and 86). The words are never logged.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;

/// How many words the list holds.
pub const MAX_WORDS: usize = 200;
/// How long a word may be, in characters.
pub const MAX_WORD_CHARS: usize = 60;
/// How many spellings a word may have.
pub const MAX_SOUNDS: usize = 8;
/// How long a spelling may be, in characters.
pub const MAX_SOUND_CHARS: usize = 60;
/// A stored list larger than this is not read at all (a full list is far below it).
pub const MAX_STORED_BYTES: usize = 1_000_000;

const NO_WORD: &str = "Type a word.";
const TAKEN: &str = "This word is already in the list.";
const SPELLING_TAKEN: &str = "Another word has this spelling.";
const TOO_LONG: &str = "This is too long.";
const TOO_MANY: &str = "Use at most 8 spellings.";
const FULL: &str = "The list is full.";

/// How many heard words are tried as one name (more when a stored spelling is longer).
const WINDOW: usize = 4;
/// The least letters of a name heard in two, or of two words heard as one.
const JOINED_MIN: usize = 5;
/// The least letters of a near match, and from where two letters may differ.
const NEAR_MIN: usize = 6;
const NEAR_TWO: usize = 10;

/// Endings a name may carry with no apostrophe: the ending, the least letters before it, Norwegian only.
const ENDINGS: &[(&str, usize, bool)] = &[
    ("s", 4, false),
    ("en", 5, true),
    ("et", 5, true),
    ("er", 5, true),
    ("ene", 5, true),
];

/// Endings that make another form of an ordinary word, in English and Norwegian. Wide on purpose: a word taken for
/// ordinary is only left alone.
const INFLECTIONS: &[&str] = &[
    "s", "es", "ed", "d", "ing", "er", "r", "ers", "est", "ly", "y", "e", "t", "n", "en", "ens",
    "et", "ene", "ne", "a",
];

/// A combining mark and the letters it makes, as pairs of plain and composed.
const MARKS: &[(char, &str)] = &[
    ('\u{300}', "aàeèiìoòuù"),
    ('\u{301}', "aáeéiíoóuúyýæǽøǿ"),
    ('\u{302}', "aâeêiîoôuû"),
    ('\u{303}', "aãnñoõ"),
    ('\u{308}', "aäeëiïoöuüyÿ"),
    ('\u{30a}', "aå"),
    ('\u{30c}', "cčeěrřsšzž"),
    ('\u{327}', "cç"),
];

/// One entry of the list: the word as it must be written, and what it may be heard as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Word {
    pub word: String,
    pub sounds: Vec<String>,
}

// ---- the stored list ----

/// The stored list. Never fails: text that is no list reads as empty, and a bad entry is left out alone.
pub fn read_words(raw: Option<&str>) -> Vec<Word> {
    let Some(raw) = raw.filter(|r| r.len() <= MAX_STORED_BYTES) else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    tidy(items.iter().filter_map(|v| {
        let sounds = v.get("sounds").and_then(Value::as_array);
        Some(Word {
            word: v.get("word")?.as_str()?.to_string(),
            sounds: sounds.map_or_else(Vec::new, |s| {
                s.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            }),
        })
    }))
}

/// The list as it is stored.
pub fn write_words(list: &[Word]) -> String {
    serde_json::to_string(&tidy(list.iter().cloned())).unwrap_or_else(|_| "[]".to_string())
}

/// What the person typed for one entry, as it goes into the list, or the line that says what is wrong with it.
/// `editing` is the index of the entry being changed (`None`: a new one); `sounds_text` is the spellings with commas
/// between them. A spelling may be the word itself, which forces the capitals of an ordinary word.
pub fn check(
    list: &[Word],
    editing: Option<usize>,
    word: &str,
    sounds_text: &str,
) -> Result<Word, &'static str> {
    let word = tidy_text(word);
    if !word.chars().any(is_word) {
        return Err(NO_WORD);
    }
    if word.chars().count() > MAX_WORD_CHARS {
        return Err(TOO_LONG);
    }
    let others = || {
        list.iter()
            .enumerate()
            .filter(move |(i, _)| Some(*i) != editing)
            .map(|(_, w)| w)
    };
    let is_sound = |key: &str| others().any(|w| w.sounds.iter().any(|s| same_key(s) == key));
    let is_name = |key: &str| others().any(|w| same_key(&w.word) == key);
    let key = same_key(&word);
    if is_name(&key) {
        return Err(TAKEN);
    }
    if is_sound(&key) {
        return Err(SPELLING_TAKEN);
    }
    let mut keys = HashSet::new();
    let mut sounds = Vec::new();
    for sound in sounds_text.split(',').map(tidy_text) {
        if !sound.chars().any(is_word) {
            continue;
        }
        if sound.chars().count() > MAX_SOUND_CHARS {
            return Err(TOO_LONG);
        }
        let key = same_key(&sound);
        if is_name(&key) || is_sound(&key) {
            return Err(SPELLING_TAKEN);
        }
        if keys.insert(key) {
            sounds.push(sound);
        }
    }
    if sounds.len() > MAX_SOUNDS {
        return Err(TOO_MANY);
    }
    if editing.is_none() && list.len() >= MAX_WORDS {
        return Err(FULL);
    }
    Ok(Word { word, sounds })
}

/// The entries that can be used, cleaned and within the caps. The first of two entries for one word stays.
fn tidy(items: impl Iterator<Item = Word>) -> Vec<Word> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if out.len() == MAX_WORDS {
            break;
        }
        let Some(word) = tidy_entry(&item.word, MAX_WORD_CHARS) else {
            continue;
        };
        if !seen.insert(same_key(&word)) {
            continue;
        }
        let mut keys = HashSet::new();
        let sounds = item
            .sounds
            .iter()
            .filter_map(|s| tidy_entry(s, MAX_SOUND_CHARS))
            .filter(|s| keys.insert(same_key(s)))
            .take(MAX_SOUNDS)
            .collect();
        out.push(Word { word, sounds });
    }
    out
}

/// One stored text, cleaned, or `None` when nothing that can be said is left or it is too long.
fn tidy_entry(s: &str, max: usize) -> Option<String> {
    let s = tidy_text(s);
    (s.chars().any(is_word) && s.chars().count() <= max).then_some(s)
}

/// No control, no invisible and no direction character, single spaces, and letters in one piece.
fn tidy_text(s: &str) -> String {
    let plain: String = s
        .chars()
        .filter(|c| !is_hidden(*c))
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    composed(&plain.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Characters that draw nothing: zero width, direction marks, the byte order mark, tags.
fn is_hidden(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

// ---- letters ----

fn is_word(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric()
}

fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}')
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}')
}

fn compose(base: char, mark: char) -> Option<char> {
    let low = base.to_lowercase().next()?;
    let mut pairs = MARKS.iter().find(|(m, _)| *m == mark)?.1.chars();
    while let (Some(plain), Some(whole)) = (pairs.next(), pairs.next()) {
        if plain == low {
            return if base.is_uppercase() {
                whole.to_uppercase().next()
            } else {
                Some(whole)
            };
        }
    }
    None
}

/// A letter typed as a base and a combining mark, as the one letter it is (a and a ring: å).
fn composed(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_mark(c) {
            if let Some(whole) = out.chars().next_back().and_then(|b| compose(b, c)) {
                out.pop();
                out.push(whole);
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// How a word is compared: lowercase, letters in one piece, one kind of apostrophe.
fn fold(s: &str) -> String {
    composed(s)
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| if is_apostrophe(c) { '\'' } else { c })
        .collect()
}

/// The folded words of an entry with single spaces between them (a hyphen counts as a space), or `None` when it holds
/// a character no heard word has: such an entry is reached through its spellings only.
fn phrase_of(s: &str) -> Option<String> {
    let folded = fold(s);
    let parts: Vec<&str> = folded.split([' ', '-', '\u{2011}']).collect();
    let whole = |p: &&str| {
        p.starts_with(is_word)
            && !p.ends_with('\'')
            && p.chars().all(|c| is_word(c) || is_mark(c) || c == '\'')
    };
    parts.iter().all(whole).then(|| parts.join(" "))
}

/// A spelling as it is heard: a mark typed around it does not count.
fn sound_phrase(s: &str) -> Option<String> {
    let edge = |c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '"') || c.is_whitespace();
    phrase_of(s.trim_matches(edge))
}

/// Two entries with the same key are the same word.
fn same_key(s: &str) -> String {
    phrase_of(s).unwrap_or_else(|| fold(s))
}

// ---- ordinary words ----

/// Whether the folded word is in the list of ordinary words (`common_words.txt`, written for Flare).
fn listed(word: &str) -> bool {
    static LIST: OnceLock<HashSet<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| {
        include_str!("common_words.txt")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect()
    })
    .contains(word)
}

/// An ordinary word, or another form of one ("running", "bilene").
fn common(word: &str) -> bool {
    listed(word)
        || INFLECTIONS.iter().any(|ending| {
            let Some(stem) = word.strip_suffix(*ending) else {
                return false;
            };
            if stem.chars().count() < 3 {
                return false;
            }
            let mut back = stem.chars().rev();
            let last = back.next();
            let single = (last == back.next())
                .then(|| last.map_or(stem, |c| &stem[..stem.len() - c.len_utf8()]));
            listed(stem) || listed(&format!("{stem}e")) || single.is_some_and(listed)
        })
}

/// Two ordinary words written as one, with or without the s or e Norwegian puts between them.
fn compound(word: &str) -> bool {
    word.char_indices().skip(3).any(|(at, _)| {
        let (left, right) = word.split_at(at);
        let linked = left
            .strip_suffix(['s', 'e'])
            .filter(|l| l.chars().count() >= 3);
        right.chars().count() >= 3 && (listed(left) || linked.is_some_and(listed)) && common(right)
    })
}

/// Whether normal text can hold this phrase: nothing but ordinary words, or other forms of them ("teams").
fn plain(phrase: &str) -> bool {
    phrase.split(' ').all(common)
}

// ---- near matches ----

/// The letters of one word for a near match: aa is å, ae is æ and oe is ø, however they were typed. `None` when the
/// word is too short, too long or has anything but letters (a number is never guessed).
fn near_letters(word: &str) -> Option<Vec<char>> {
    let mut out: Vec<char> = Vec::new();
    for (n, c) in word.chars().enumerate() {
        if n >= MAX_WORD_CHARS || !c.is_alphabetic() {
            return None;
        }
        let joined = match (out.last(), c) {
            (Some('a'), 'a') => Some('å'),
            (Some('a'), 'e') => Some('æ'),
            (Some('o'), 'e') => Some('ø'),
            _ => None,
        };
        if joined.is_some() {
            out.pop();
        }
        out.push(joined.unwrap_or(match c {
            'ä' => 'æ',
            'ö' => 'ø',
            c => c,
        }));
    }
    (out.len() >= NEAR_MIN).then_some(out)
}

/// A simple key of how the letters sound. Two words with different keys are never near.
fn sound_key(letters: &[char]) -> String {
    let mut out = String::new();
    let mut rest = letters.iter().copied().peekable();
    while let Some(c) = rest.next() {
        let s = match c {
            'p' if rest.next_if_eq(&'h').is_some() => 'f',
            'c' | 'q' => 'k',
            'z' => 's',
            'w' => 'v',
            'y' | 'í' | 'ì' | 'î' | 'ï' => 'i',
            'å' | 'ø' | 'ó' | 'ò' | 'ô' | 'õ' => 'o',
            'æ' | 'é' | 'è' | 'ê' | 'ë' => 'e',
            'á' | 'à' | 'â' | 'ã' => 'a',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            c => c,
        };
        // A double letter sounds as one, and so does ck.
        if !out.ends_with(s) {
            out.push(s);
        }
    }
    if out.ends_with('e') {
        out.pop();
    }
    out
}

/// How many letters must be changed, added or taken to get from one to the other.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = change.min(row[j] + 1).min(corner + 1);
        }
    }
    row[b.len()]
}

// ---- the heard text ----

/// One heard word. Its key is folded on its own, so no offset of a folded copy ever meets the text.
struct Token<'a> {
    start: usize,
    end: usize,
    raw: &'a str,
    key: String,
    /// One space or one hyphen stands between this word and the one before it.
    glued: bool,
    /// Part of something that looks like code.
    code: bool,
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let at = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
    let mut out: Vec<Token<'_>> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let from = i;
        while i < chars.len() && !chars[i].1.is_whitespace() {
            i += 1;
        }
        let code = is_code(&chars[from..i]);
        let mut k = from;
        while k < i {
            if !is_word(chars[k].1) {
                k += 1;
                continue;
            }
            let first = k;
            k += 1;
            while k < i {
                let c = chars[k].1;
                let inside = is_apostrophe(c) && k + 1 < i && is_word(chars[k + 1].1);
                if !is_word(c) && !is_mark(c) && !inside {
                    break;
                }
                k += 1;
            }
            let (start, end) = (at(first), at(k));
            let raw = &text[start..end];
            let glued = out
                .last()
                .is_some_and(|p| matches!(&text[p.end..start], " " | "-" | "\u{2011}"));
            out.push(Token {
                start,
                end,
                raw,
                key: fold(raw),
                glued,
                code,
            });
        }
        i += 1;
    }
    out
}

/// Whether the text between two spaces is a path, an address, a file name, a flag or the like.
fn is_code(chunk: &[(usize, char)]) -> bool {
    let next_is_word = |n: usize| chunk.get(n + 1).is_some_and(|c| is_word(c.1));
    (chunk.len() > 1 && chunk[0].1 == '-')
        || chunk.iter().enumerate().any(|(n, (_, c))| match c {
            '_' | '/' | '\\' | '@' | '=' | '$' | '~' | '`' | '#' | '+' => true,
            '.' | ':' => next_is_word(n),
            _ => false,
        })
}

/// Whether what follows `before` starts a sentence.
fn starts_sentence(before: &str) -> bool {
    let open = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '(' | '[' | '\u{201c}' | '\u{2018}' | '\u{ab}'
            )
    };
    let before = before.trim_end_matches(open);
    before.is_empty() || before.ends_with(['.', '!', '?', '\u{2026}'])
}

/// Where the written word ends when the text at `start` already holds all of it ("Yahoo!" heard as "yahoo" and a
/// mark), so nothing of it is written twice. `end` when it does not.
fn already_there(text: &str, start: usize, end: usize, word: &str) -> usize {
    let mut rest = text[start..].char_indices();
    for w in word.chars() {
        match rest.next() {
            Some((_, c)) if c.to_lowercase().eq(w.to_lowercase()) => {}
            _ => return end,
        }
    }
    match rest.next() {
        Some((_, c)) if is_word(c) || is_mark(c) => end,
        Some((at, _)) => end.max(start + at),
        None => text.len(),
    }
}

// ---- the rewrite ----

struct Entry {
    word: String,
    /// All in lowercase: it takes a capital at the start of a sentence.
    lower: bool,
    /// Normal text can hold it, so only its spellings are rewritten.
    plain: bool,
    letters: Vec<char>,
}

#[derive(Clone, Copy)]
struct Language {
    /// The rules that are not an exact spelling work.
    loose: bool,
    norwegian: bool,
}

/// Some heard words that stand together, tried as one name.
struct Heard<'a> {
    tokens: &'a [Token<'a>],
    /// Their keys with single spaces between them, and with nothing between them.
    phrase: &'a str,
    joined: &'a str,
}

enum Found {
    /// This entry's word is written.
    Write(usize),
    /// The heard text is a wanted word that stays as it was heard.
    Keep,
}

/// The list made ready for the text. Built once for a list; `rewrite` only looks up.
#[derive(Default)]
pub struct Rewriter {
    entries: Vec<Entry>,
    sounds: HashMap<String, usize>,
    names: HashMap<String, usize>,
    /// The names with nothing between their words. `None`: two names share these letters.
    joined: HashMap<String, Option<usize>>,
    /// The names a near match may give, by how they sound.
    near: HashMap<String, Vec<usize>>,
    window: usize,
}

impl Rewriter {
    pub fn new(list: &[Word]) -> Self {
        let mut r = Rewriter {
            window: WINDOW,
            ..Rewriter::default()
        };
        // The list is cleaned here too, so what is written can never hold a control character.
        for (i, w) in tidy(list.iter().cloned()).into_iter().enumerate() {
            for sound in w.sounds.iter().filter_map(|s| sound_phrase(s)) {
                r.window = r.window.max(sound.split(' ').count());
                r.sounds.entry(sound).or_insert(i);
            }
            let mut entry = Entry {
                lower: !w.word.chars().any(char::is_uppercase),
                plain: true,
                letters: Vec::new(),
                word: w.word,
            };
            if let Some(phrase) = phrase_of(&entry.word) {
                entry.plain = phrase.chars().count() < 2 || plain(&phrase);
                r.window = r.window.max(phrase.split(' ').count());
                r.joined
                    .entry(phrase.replace(' ', ""))
                    .and_modify(|e| *e = None)
                    .or_insert(Some(i));
                if let Some(letters) = near_letters(&phrase).filter(|_| !entry.plain) {
                    r.near.entry(sound_key(&letters)).or_default().push(i);
                    entry.letters = letters;
                }
                r.names.entry(phrase).or_insert(i);
            }
            r.entries.push(entry);
        }
        r
    }

    /// The text with the list's words put right. `language` is the one the recording was sent with: outside English,
    /// Norwegian, Danish and `auto` only the exact spellings are rewritten.
    pub fn rewrite(&self, text: &str, language: &str) -> String {
        if self.entries.is_empty() {
            return text.to_string();
        }
        let language = Language {
            loose: matches!(language, "auto" | "en" | "no" | "nn" | "da"),
            norwegian: matches!(language, "auto" | "no" | "nn"),
        };
        let tokens = tokens(text);
        let mut out = String::with_capacity(text.len());
        let mut cursor = 0;
        let (mut phrase, mut joined) = (String::new(), String::new());
        let mut ends: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            phrase.clear();
            joined.clear();
            ends.clear();
            for t in tokens[i..].iter().take(self.window) {
                if t.code || (!ends.is_empty() && !t.glued) {
                    break;
                }
                if !ends.is_empty() {
                    phrase.push(' ');
                }
                phrase.push_str(&t.key);
                joined.push_str(&t.key);
                ends.push((phrase.len(), joined.len()));
            }
            let hit = ends.iter().enumerate().rev().find_map(|(n, &(p, j))| {
                let heard = Heard {
                    tokens: &tokens[i..=i + n],
                    phrase: &phrase[..p],
                    joined: &joined[..j],
                };
                self.find(&heard, language).map(|f| (n + 1, f))
            });
            let Some((count, (found, ending))) = hit else {
                i += 1;
                continue;
            };
            let (first, last) = (&tokens[i], &tokens[i + count - 1]);
            i += count;
            let Found::Write(at) = found else {
                continue;
            };
            let entry = &self.entries[at];
            let end = if ending.is_empty() {
                already_there(text, first.start, last.end, &entry.word)
            } else {
                last.end
            };
            out.push_str(&text[cursor..first.start]);
            let mut word = entry.word.chars();
            if entry.lower
                && first.raw.starts_with(char::is_uppercase)
                && starts_sentence(&text[..first.start])
            {
                out.extend(word.next().into_iter().flat_map(char::to_uppercase));
            }
            out.extend(word);
            out.push_str(&ending);
            cursor = end;
            while tokens.get(i).is_some_and(|t| t.start < end) {
                i += 1;
            }
        }
        out.push_str(&text[cursor..]);
        out
    }

    /// What the heard words are, and the ending that stays after them.
    fn find(&self, heard: &Heard<'_>, language: Language) -> Option<(Found, String)> {
        if let Some(found) = self.whole(heard, 0, language.loose) {
            return Some((found, String::new()));
        }
        let last = heard.tokens.last()?;
        let owner = last.key.strip_suffix("'s").map(|_| {
            let mark = last.raw.chars().rev().nth(1).unwrap_or('\'');
            format!("{mark}s")
        });
        if let Some(ending) = &owner {
            if let Some(found) = self.whole(heard, 2, language.loose) {
                return Some((found, ending.clone()));
            }
        }
        if !language.loose {
            return None;
        }
        for &(ending, least, norwegian) in ENDINGS {
            if (norwegian && !language.norwegian)
                || last.key.len() <= ending.len()
                || !last.key.ends_with(ending)
                || heard.joined.chars().count() < least + ending.len()
            {
                continue;
            }
            let stem = &heard.phrase[..heard.phrase.len() - ending.len()];
            if plain(heard.phrase) || plain(stem) {
                continue;
            }
            if let Some(found @ Found::Write(_)) = self.whole(heard, ending.len(), true) {
                return Some((found, ending.to_string()));
            }
        }
        if heard.tokens.len() > 1 {
            return None;
        }
        let (word, ending) = match owner {
            Some(ending) => (&last.key[..last.key.len() - 2], ending),
            None => (last.key.as_str(), String::new()),
        };
        self.near_one(word).map(|i| (Found::Write(i), ending))
    }

    /// The exact rules, with the last `cut` bytes (an ending in plain letters) of the heard words left out.
    fn whole(&self, heard: &Heard<'_>, cut: usize, loose: bool) -> Option<Found> {
        let phrase = &heard.phrase[..heard.phrase.len() - cut];
        if let Some(&i) = self.sounds.get(phrase) {
            return Some(Found::Write(i));
        }
        if let Some(&i) = self.names.get(phrase) {
            return Some(if loose && !self.entries[i].plain {
                Found::Write(i)
            } else {
                Found::Keep
            });
        }
        if !loose {
            return None;
        }
        // In two, or two as one: the same letters, and nothing normal text would hold.
        let joined = &heard.joined[..heard.joined.len() - cut];
        let i = (*self.joined.get(joined)?)?;
        if joined.chars().count() < JOINED_MIN || self.entries[i].plain || listed(joined) {
            return None;
        }
        let mut parts = phrase.split(' ');
        (!plain(phrase) && (heard.tokens.len() == 1 || parts.all(|p| p.chars().count() >= 2)))
            .then_some(Found::Write(i))
    }

    /// The one name this heard word is near, if it is no ordinary word.
    fn near_one(&self, word: &str) -> Option<usize> {
        let letters = near_letters(word)?;
        let names = self.near.get(&sound_key(&letters))?;
        if common(word) || compound(word) {
            return None;
        }
        let mut near = names.iter().copied().filter(|&i| {
            let name = &self.entries[i].letters;
            let room = if letters.len().min(name.len()) >= NEAR_TWO {
                2
            } else {
                1
            };
            distance(&letters, name) <= room
        });
        let one = near.next()?;
        near.next().is_none().then_some(one)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn word(word: &str, sounds: &[&str]) -> Word {
        Word {
            word: word.into(),
            sounds: sounds.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn list() -> Vec<Word> {
        vec![
            word("GitHub", &["git up"]),
            word("Claude", &[]),
            word("kubectl", &["cube control"]),
            word("Håkon", &[]),
            word("Haaland", &[]),
            word("Lysaker", &[]),
            word("Kristoffer", &[]),
            word("Mari-Anne", &[]),
            word("Swift", &[]),
            word("Visual Studio", &[]),
            word("Zentry", &[]),
            word("Bokkhylle", &[]),
            word("Klaus", &[]),
            word("C#", &["c sharp"]),
            word("Node.js", &["node js"]),
        ]
    }

    fn put(text: &str, language: &str) -> String {
        Rewriter::new(&list()).rewrite(text, language)
    }

    #[test]
    fn rewrites_what_is_certain() {
        let cases: &[(&str, &str, &str)] = &[
            // An exact spelling, whatever its capitals.
            ("en", "open the git up page", "open the GitHub page"),
            ("en", "Git Up is down", "GitHub is down"),
            // Its own capitals.
            ("en", "the github page", "the GitHub page"),
            ("en", "THE GITHUB PAGE", "THE GitHub PAGE"),
            // Genitive and plural.
            ("en", "github's page", "GitHub's page"),
            ("en", "github\u{2019}s page", "GitHub\u{2019}s page"),
            ("en", "GITHUB'S page", "GitHub's page"),
            ("en", "git up's page", "GitHub's page"),
            ("en", "two githubs", "two GitHubs"),
            ("en", "all the githubs' pages", "all the GitHubs' pages"),
            ("no", "håkons bil", "Håkons bil"),
            // The Norwegian endings.
            ("no", "se på githuben", "se på GitHuben"),
            ("no", "se på githubet", "se på GitHubet"),
            ("no", "flere githuber", "flere GitHuber"),
            ("auto", "alle githubene", "alle GitHubene"),
            // Heard in two, with a hyphen, and two words heard as one.
            ("en", "the git hub page", "the GitHub page"),
            ("en", "the git-hub page", "the GitHub page"),
            ("en", "two git hubs", "two GitHubs"),
            ("en", "git hub's page", "GitHub's page"),
            ("no", "ring mari anne", "ring Mari-Anne"),
            ("no", "ring marianne", "ring Mari-Anne"),
            // A Norwegian letter typed as a letter and a ring.
            ("no", "ring ha\u{30a}kon", "ring Håkon"),
            ("no", "RING HÅKON", "RING Håkon"),
            // A compound with a hyphen, and marks around a word.
            ("no", "på github-siden", "på GitHub-siden"),
            ("en", "(github), \"github\".", "(GitHub), \"GitHub\"."),
            // A near match: the same sound and a letter or two.
            ("en", "ask Klaude about it", "ask Claude about it"),
            ("en", "klaude's answer", "Claude's answer"),
            ("no", "bor på Lysakker", "bor på Lysaker"),
            ("en", "ask Kristopher", "ask Kristoffer"),
            ("no", "mål av Håland", "mål av Haaland"),
            // Symbols are reached through a spelling.
            ("en", "write c sharp here", "write C# here"),
            ("en", "node js is here", "Node.js is here"),
            // A word in lowercase takes a capital at the start of a sentence only.
            ("en", "run cube control now", "run kubectl now"),
            ("en", "Cube control works", "Kubectl works"),
            ("en", "Yes. Cube control works", "Yes. Kubectl works"),
            ("en", "run Cube Control now", "run kubectl now"),
            // Outside the languages the guesses are for, an exact spelling still works.
            ("de", "die git up Seite", "die GitHub Seite"),
        ];
        for (language, heard, want) in cases {
            assert_eq!(put(heard, language), *want, "{heard:?} in {language}");
        }
    }

    #[test]
    fn leaves_everything_else_alone() {
        let cases: &[(&str, &str)] = &[
            // Code, paths, addresses and flags.
            ("en", "https://github.com/some/page"),
            ("en", "open github.com now"),
            ("en", "cd src/github/pages"),
            ("en", "cd C:\\github\\pages"),
            ("en", "write to me@github please"),
            ("en", "the my_github value"),
            ("en", "run it with --github on"),
            ("en", "open github.rs"),
            // Ordinary words, also when they are in the list.
            ("en", "a swift answer from Visual studio"),
            ("en", "the visual studio is swift"),
            ("en", "the sentry stands there"),
            ("no", "en bokhylle"),
            ("en", "get up and get the hub"),
            ("en", "the cloud and the clause"),
            // Inside a longer word.
            ("no", "en githubside"),
            ("no", "klaudehuset ved lysakerfjorden"),
            // A mark stands between the words.
            ("en", "git. Hub"),
            ("en", "git, hub"),
            // Too short for a guess.
            ("en", "ask Claus and claud"),
            // A symbol word has no short form of its own.
            ("en", "c is a letter and so is node"),
            ("en", "Node.js and C# are right"),
            // Other languages: exact spellings only.
            ("de", "github und klaude und git hub"),
        ];
        for (language, heard) in cases {
            assert_eq!(put(heard, language), *heard, "in {language}");
        }
    }

    #[test]
    fn an_empty_list_gives_the_same_text() {
        for r in [Rewriter::default(), Rewriter::new(&[])] {
            for text in ["", " ", "git hub  and\tGithub ", "ha\u{30a}kon"] {
                assert_eq!(r.rewrite(text, "auto"), text);
            }
        }
    }

    #[test]
    fn a_tie_between_two_names_changes_nothing() {
        let one = [word("Nikolaus", &[])];
        assert_eq!(
            Rewriter::new(&one).rewrite("ask Niqolaus", "en"),
            "ask Nikolaus"
        );
        let two = [word("Nikolaus", &[]), word("Nicolaus", &[])];
        assert_eq!(
            Rewriter::new(&two).rewrite("ask Niqolaus", "en"),
            "ask Niqolaus"
        );
        // Two names with the same letters: which one was meant is not known.
        let same = [word("GitHub", &[]), word("Gith Ub", &[])];
        assert_eq!(
            Rewriter::new(&same).rewrite("the git hub", "en"),
            "the git hub"
        );
    }

    #[test]
    fn the_longest_spelling_wins_and_nothing_is_read_twice() {
        let flare = [
            word("Flare", &["flair"]),
            word("Flare Hub", &["flair hub"]),
            word("Long One", &["one two three four five six"]),
        ];
        let r = Rewriter::new(&flare);
        assert_eq!(r.rewrite("the flair hub", "en"), "the Flare Hub");
        assert_eq!(r.rewrite("the flair", "en"), "the Flare");
        assert_eq!(
            r.rewrite("say one two three four five six", "en"),
            "say Long One"
        );
        let chain = [word("Beta", &["alpha"]), word("Gamma", &["beta"])];
        assert_eq!(
            Rewriter::new(&chain).rewrite("alpha beta", "en"),
            "Beta Gamma"
        );
    }

    #[test]
    fn a_word_that_is_already_there_is_not_written_twice() {
        let r = Rewriter::new(&[
            word("Flare Terminal", &["terminal"]),
            word("Yahoo!", &["yahoo"]),
        ]);
        assert_eq!(
            r.rewrite("open the terminal", "en"),
            "open the Flare Terminal"
        );
        assert_eq!(
            r.rewrite("open Flare Terminal now", "en"),
            "open Flare Terminal now"
        );
        assert_eq!(r.rewrite("yahoo is back", "en"), "Yahoo! is back");
        assert_eq!(r.rewrite("I use yahoo! a lot", "en"), "I use Yahoo! a lot");
        assert_eq!(r.rewrite("I use Yahoo!", "en"), "I use Yahoo!");
    }

    #[test]
    fn a_spelling_forces_an_ordinary_word() {
        let r = Rewriter::new(&[word("Swift", &["swift"])]);
        assert_eq!(r.rewrite("write it in swift", "en"), "write it in Swift");
        assert_eq!(r.rewrite("write it in Swift", "en"), "write it in Swift");
    }

    /// `Teams` is another form of an ordinary word, which is as ordinary: only its own spelling rewrites it.
    #[test]
    fn another_form_of_an_ordinary_word_is_ordinary_too() {
        let said = "we have two teams, and the notes are on their pages";
        let names = [word("Teams", &[]), word("Notes", &[]), word("Pages", &[])];
        assert_eq!(Rewriter::new(&names).rewrite(said, "en"), said);
        let forced = [word("Teams", &["teams"])];
        assert_eq!(
            Rewriter::new(&forced).rewrite("we have two teams", "en"),
            "we have two Teams"
        );
    }

    /// A full list: names people really add, ordinary words, and made-up ones up to the cap.
    fn full_list() -> Vec<Word> {
        let mut out: Vec<Word> = [
            "Claude",
            "GitHub",
            "Kubernetes",
            "Postgres",
            "Lysaker",
            "Kristoffer",
            "Swift",
            "React",
            "Rust",
            "Hub",
            "Flair",
            "Vercel",
            "Anneli",
            "Torstein",
            "Bjørnar",
            "Grünerløkka",
            "Render",
            "Notion",
            "Linear",
            "Cursor",
            "Visual Studio",
            "Every Day",
            "Work Flow",
        ]
        .iter()
        .map(|w| word(w, &[]))
        .collect();
        for a in [
            "Nor", "Vel", "Kri", "Zan", "Bri", "Tol", "Mar", "Hal", "Sin", "Fre", "Ska", "Lin",
        ] {
            for b in [
                "dea", "vik", "mond", "tex", "lund", "sen", "ova", "ster", "dal", "net", "ko",
                "ria",
            ] {
                out.push(word(&format!("{a}{b}"), &[]));
            }
        }
        for n in 0.. {
            if out.len() == MAX_WORDS {
                break;
            }
            out.push(word(&format!("Prosjekt{n}"), &[]));
        }
        out
    }

    #[test]
    fn normal_text_is_unchanged_with_a_full_list() {
        let r = Rewriter::new(&full_list());
        assert_eq!(r.entries.len(), MAX_WORDS);
        let texts = [
            "Every day we get up early and work on the same project. The cursor should render in the \
             right place, and it should react when I click on it. Please make sure that the workflow is \
             linear, because the last version had no notion of what a user wants. It is a swift change, \
             so I think we can do it before lunch. The visual studio down the street has a hub for \
             artists, and they rust their own metal there. Could you also check the settings page? \
             It's slow, and the people who use it are getting tired of waiting for their results.",
            "I dag skal vi rydde i koden og skrive flere tester. Det er viktig at alle knappene virker, \
             og at teksten er lett å lese for dem som bruker skjermleser. Kan du også se på bokhylla \
             og bilene? Jeg tror vi må endre rekkefølgen på siden, fordi brukerne ikke finner det de \
             leter etter. Når du er ferdig, kan du sende meg en melding, så ser jeg på det i kveld. \
             Været har vært dårlig hele uken, men i morgen blir det sol langs kysten og på fjellet.",
        ];
        for text in texts {
            for language in ["auto", "en", "no", "nn", "da", "de"] {
                assert_eq!(r.rewrite(text, language), text, "in {language}");
            }
        }
    }

    #[test]
    fn a_broken_stored_list_reads_as_what_is_still_good() {
        let empty = Vec::<Word>::new();
        for raw in [
            "",
            "{nope",
            "null",
            "5",
            "\"GitHub\"",
            r#"{"word":"GitHub"}"#,
            "[1,null,[]]",
        ] {
            assert_eq!(read_words(Some(raw)), empty, "{raw}");
        }
        assert_eq!(read_words(None), empty);
        let deep = "[".repeat(100_000);
        assert_eq!(read_words(Some(&deep)), empty);
        let raw = json!([
            { "word": 5 },
            { "sounds": ["x"] },
            { "word": "  \n " },
            { "word": "..." },
            { "word": "GitHub", "sounds": ["git hub", 7, null, "", "GIT-HUB"] },
            { "word": "Github", "sounds": ["other"] },
            { "word": "Claude", "sounds": "clod" },
        ])
        .to_string();
        assert_eq!(
            read_words(Some(&raw)),
            vec![word("GitHub", &["git hub"]), word("Claude", &[])]
        );
    }

    #[test]
    fn the_caps_hold_on_loading_and_saving() {
        let many: Vec<Word> = (0..MAX_WORDS + 5)
            .map(|n| word(&format!("name{n}"), &[]))
            .collect();
        let raw = serde_json::to_string(&many).unwrap();
        assert_eq!(read_words(Some(&raw)).len(), MAX_WORDS);
        assert_eq!(read_words(Some(&write_words(&many))).len(), MAX_WORDS);
        let long = "å".repeat(MAX_WORD_CHARS);
        let sounds: Vec<String> = (0..MAX_SOUNDS + 3).map(|n| format!("sound {n}")).collect();
        let raw = json!([
            { "word": format!("{long}x") },
            { "word": long, "sounds": sounds },
            { "word": "Kept", "sounds": ["s".repeat(MAX_SOUND_CHARS + 1), "short"] },
        ])
        .to_string();
        let got = read_words(Some(&raw));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].word, long);
        assert_eq!(got[0].sounds.len(), MAX_SOUNDS);
        assert_eq!(got[1], word("Kept", &["short"]));
        let huge = json!([{ "word": "GitHub", "note": "x".repeat(MAX_STORED_BYTES) }]).to_string();
        assert!(read_words(Some(&huge)).is_empty());
    }

    #[test]
    fn a_saved_list_reads_back_the_same() {
        assert_eq!(write_words(&[]), "[]");
        assert_eq!(
            write_words(&[word("GitHub", &["git hub"])]),
            r#"[{"word":"GitHub","sounds":["git hub"]}]"#
        );
        assert_eq!(read_words(Some(&write_words(&list()))), list());
        assert_eq!(
            read_words(Some(r#"[{"word":"Ha\u030akon"}]"#)),
            vec![word("Håkon", &[])],
            "letters are stored in one piece"
        );
    }

    #[test]
    fn a_hostile_list_never_brings_a_control_character_into_the_text() {
        let bad = [
            "\u{1b}[201~",
            "\r",
            "\n",
            "\t",
            "\u{0}",
            "\u{7f}",
            "\u{85}",
            "\u{9b}",
            "\u{2028}",
            "\u{2029}",
            "\u{202e}",
            "\u{200b}",
            "\u{feff}",
            "\u{2066}",
        ];
        let mut stored = Vec::new();
        for (n, b) in bad.iter().enumerate() {
            stored.push(word(
                &format!("{b}Name{b}{b}{n}{b}"),
                &[&format!("spoken{b}{b} {n}")],
            ));
        }
        let raw = serde_json::to_string(&stored).unwrap();
        for list in [
            read_words(Some(&raw)),
            read_words(Some(&write_words(&stored))),
            stored,
        ] {
            let r = Rewriter::new(&list);
            let mut written = 0;
            for n in 0..bad.len() {
                for text in [
                    format!("say spoken {n} now"),
                    format!("Name {n}."),
                    format!("spoken {n}"),
                ] {
                    let out = r.rewrite(&text, "en");
                    assert!(
                        !out.chars().any(|c| c.is_control()
                            || is_hidden(c)
                            || matches!(c, '\u{2028}' | '\u{2029}')),
                        "{out:?}"
                    );
                    assert_eq!(out, out.trim());
                    assert!(!out.contains("  "), "{out:?}");
                    written += usize::from(!text.contains("Name") && out.contains("Name"));
                }
            }
            // Two texts for each entry but the first, whose spelling holds signs no heard word has.
            assert_eq!(written, 2 * (bad.len() - 1), "the list was used");
        }
    }

    #[test]
    fn a_very_long_text_is_quick() {
        let r = Rewriter::new(&full_list());
        let mut text = String::new();
        while text.len() < 35_000 {
            text.push_str("the github page of klaude and the git hub of lysakker, ");
        }
        let text = text.trim_end();
        let from = std::time::Instant::now();
        let out = r.rewrite(text, "auto");
        assert!(from.elapsed().as_secs() < 10, "{:?}", from.elapsed());
        assert!(out.starts_with("the GitHub page of Claude and the GitHub of Lysaker, the"));
        assert!(!out.contains("klaude") && !out.contains("git hub"));
        // One word with no end is no reason to stop either.
        let one = "x".repeat(35_000);
        assert_eq!(r.rewrite(&one, "auto"), one);
    }

    #[test]
    fn check_answers_what_the_editor_shows() {
        let have = [word("GitHub", &["git hub"]), word("Claude", &[])];
        let ok = check(
            &have,
            None,
            "  Lys\u{200b}aker ",
            "lys aker, , LYS-AKER,lice acre",
        )
        .unwrap();
        assert_eq!(ok, word("Lysaker", &["lys aker", "lice acre"]));
        assert_eq!(check(&have, None, " \n", ""), Err("Type a word."));
        assert_eq!(check(&have, None, "?!", ""), Err("Type a word."));
        assert_eq!(
            check(&have, None, "github", ""),
            Err("This word is already in the list.")
        );
        let taken = Err("Another word has this spelling.");
        assert_eq!(check(&have, None, "Git-Hub", ""), taken);
        assert_eq!(check(&have, None, "Lysaker", "git hub"), taken);
        assert_eq!(check(&have, None, "Lysaker", "claude"), taken);
        let long = "x".repeat(MAX_WORD_CHARS + 1);
        assert_eq!(check(&have, None, &long, ""), Err("This is too long."));
        assert_eq!(
            check(&have, None, "Lysaker", &long),
            Err("This is too long.")
        );
        assert_eq!(
            check(&have, None, "Lysaker", "a,b,c,d,e,f,g,h,i"),
            Err("Use at most 8 spellings.")
        );
        // The entry being changed is not in its own way, and its own word may be a spelling.
        assert_eq!(
            check(&have, Some(0), "Github", "git hub, github"),
            Ok(word("Github", &["git hub", "github"]))
        );
        assert_eq!(
            check(&have, Some(0), "claude", ""),
            Err("This word is already in the list.")
        );
        let full: Vec<Word> = (0..MAX_WORDS)
            .map(|n| word(&format!("name{n}"), &[]))
            .collect();
        assert_eq!(check(&full, None, "Lysaker", ""), Err("The list is full."));
        assert!(check(&full, Some(3), "Lysaker", "").is_ok());
    }

    #[test]
    fn the_ordinary_words_are_a_clean_list() {
        let text = include_str!("common_words.txt");
        let words: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert!(words.len() > 2500, "{}", words.len());
        for w in &words {
            assert_eq!(*w, fold(w).trim(), "stored as it is compared");
            assert!(!w.is_empty() && !w.contains(' '), "{w:?}");
        }
        assert!(listed("the") && listed("ikke") && listed("cloud") && !listed("github"));
    }
}
