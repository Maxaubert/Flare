//! Colours for the code in a text preview: a small highlighter of Flare's own (no grammar files, no regex engine).
//!
//! It works on the shaped lines the panel shows, one pass over each, and answers runs: how many characters, which ink.
//! It never changes the text: the runs of a line always join up to the whole line, for every run goes through
//! `Pen::put` and each step takes at least one character and at most what is left. A construct that goes over lines (a
//! block comment, a triple quote, a here-document) is carried in `State` between lines, so there is no recursion.
//!
//! It is a lexer, not a parser: it tells comments, strings, numbers, keywords and names apart, and where a language
//! needs more (a regular expression literal, code inside a template string) it guesses and is right again on the next
//! line. The window gives each ink its colour.

use crate::preview::{ext_of, name_of};
use std::collections::HashSet;

/// Text longer than this many bytes is shown plain.
pub const COLOUR_BYTES_MAX: usize = 1_000_000;
/// Text with more lines than this is shown plain.
pub const COLOUR_LINES_MAX: usize = 20_000;
/// How many lines are coloured between two looks at `stale`.
const STALE_EVERY: usize = 256;

/// What a piece of code is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Plain,
    Keyword,
    Str,
    Number,
    Comment,
    /// A function that is called, a variable with a mark, a key, an attribute.
    Name,
}

/// A piece of one line in one ink. `start` and `len` count characters of the shaped line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: u32,
    pub len: u32,
    pub ink: Ink,
}

/// The runs of every line of a text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inks {
    runs: Vec<Run>,
    /// Where each line's runs start in `runs`, and the end of the last line's.
    first: Vec<u32>,
}

impl Inks {
    /// The runs of line `n`, in order and with no gap; none for an empty line and for a line that is not there.
    pub fn line(&self, n: usize) -> &[Run] {
        let at = |i: usize| self.first.get(i).map(|v| *v as usize);
        match (at(n), at(n.saturating_add(1))) {
            (Some(from), Some(to)) => self.runs.get(from..to).unwrap_or_default(),
            _ => &[],
        }
    }
}

/// A comment (or another block) between two marks.
#[derive(Debug)]
struct Block {
    open: &'static str,
    close: &'static str,
    /// The block can hold another one of its kind.
    nest: bool,
    /// Both marks count only at the start of a line.
    flush: bool,
}

/// A kind of string.
#[derive(Debug)]
struct Quote {
    open: &'static str,
    close: &'static str,
    /// The character that takes the meaning from the next one.
    esc: Option<char>,
    /// The closing mark written twice is the mark itself.
    double: bool,
    /// The closing mark counts only at the start of a line.
    flush: bool,
    /// The string may go over lines. One that may not ends with its line.
    multi: bool,
}

/// How a language writes the key of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keys {
    None,
    /// `key: value`, with a space (YAML, JSON; a string can be a key too).
    Spaced,
    /// `key:value` (CSS, Slint).
    Tight,
    /// `key = value` (TOML, INI, make).
    Equals,
}

/// What the highlighter knows of a language.
#[derive(Debug)]
pub struct Lang {
    name: &'static str,
    /// The keywords, with one space between them.
    words: &'static str,
    /// The keywords are the same in any case.
    fold: bool,
    /// Characters besides letters, digits and `_` that belong to a word.
    extra: &'static str,
    /// What starts a comment to the end of the line.
    notes: &'static [&'static str],
    /// Such a comment starts only at the start of a word.
    apart: bool,
    /// What starts such a comment only as the first thing on a line.
    first_notes: &'static [&'static str],
    /// The word that starts a comment when it is the first one on a line.
    rem: &'static str,
    blocks: &'static [&'static Block],
    /// Tried in order: a longer mark comes before a shorter one that starts it.
    quotes: &'static [&'static Quote],
    /// A quote right after a word is an apostrophe.
    quote_apart: bool,
    keys: Keys,
    /// A line that is `[words]` is a heading.
    sections: bool,
    /// Characters that make the word after them a keyword (`#include`, `@media`).
    sigils: &'static str,
    /// `$name` and `${name}` are variables.
    dollar: bool,
    /// `$(name)` is one too.
    dollar_paren: bool,
    /// `%NAME%` and `%1` are variables.
    percent: bool,
    /// The character that takes the meaning from the next one outside a string.
    slip: Option<char>,
    /// What starts a here-document, and whether spaces may come before its word.
    here: Option<(&'static str, bool)>,
    /// `'a` is a lifetime and `'a'` a character.
    lifetimes: bool,
    /// `1'000` is one number.
    ticks: bool,
    /// `#rrggbb` after a colon is a number.
    hex: bool,
    /// Tags and attributes, with script and style blocks in their own language.
    markup: bool,
}

impl Lang {
    /// The language's name in lower case.
    pub fn name(&self) -> &'static str {
        self.name
    }
}

const fn quote(open: &'static str, close: &'static str, esc: Option<char>, multi: bool) -> Quote {
    Quote {
        open,
        close,
        esc,
        double: false,
        flush: false,
        multi,
    }
}

const fn block(open: &'static str, close: &'static str, nest: bool) -> Block {
    Block {
        open,
        close,
        nest,
        flush: false,
    }
}

// Strings. `ONE` is the single quote, `TWO` the double one; `_ML` goes over lines; `_RAW` has no escape.
static ONE: Quote = quote("'", "'", Some('\\'), false);
static TWO: Quote = quote("\"", "\"", Some('\\'), false);
static ONE_RAW: Quote = quote("'", "'", None, false);
static TWO_RAW: Quote = quote("\"", "\"", None, false);
static ONE_RAW_ML: Quote = quote("'", "'", None, true);
static TWO_ML: Quote = quote("\"", "\"", Some('\\'), true);
static TICK: Quote = quote("`", "`", Some('\\'), false);
static TICK_ML: Quote = quote("`", "`", Some('\\'), true);
static TICK_RAW_ML: Quote = quote("`", "`", None, true);
static TRIPLE_ONE: Quote = quote("'''", "'''", Some('\\'), true);
static TRIPLE_TWO: Quote = quote("\"\"\"", "\"\"\"", Some('\\'), true);
static TRIPLE_ONE_RAW: Quote = quote("'''", "'''", None, true);
static TRIPLE_TWO_RAW: Quote = quote("\"\"\"", "\"\"\"", None, true);
static RUST_RAW: Quote = quote("r\"", "\"", None, true);
static RUST_RAW_1: Quote = quote("r#\"", "\"#", None, true);
static RUST_RAW_2: Quote = quote("r##\"", "\"##", None, true);
static RUST_RAW_3: Quote = quote("r###\"", "\"###", None, true);
static RUST_RAW_B: Quote = quote("br\"", "\"", None, true);
static RUST_RAW_B1: Quote = quote("br#\"", "\"#", None, true);
static CPP_RAW: Quote = quote("R\"(", ")\"", None, true);
static LUA_LONG: Quote = quote("[[", "]]", None, true);
static LUA_LONG_1: Quote = quote("[=[", "]=]", None, true);
/// SQL, YAML: the quote written twice is the quote.
static ONE_TWICE: Quote = Quote {
    double: true,
    ..quote("'", "'", None, false)
};
static ONE_TWICE_ML: Quote = Quote {
    double: true,
    ..quote("'", "'", None, true)
};
static TWO_TWICE_ML: Quote = Quote {
    double: true,
    ..quote("\"", "\"", None, true)
};
static PS_TWO: Quote = Quote {
    double: true,
    ..quote("\"", "\"", Some('`'), true)
};
static PS_HERE_TWO: Quote = Quote {
    flush: true,
    ..quote("@\"", "\"@", None, true)
};
static PS_HERE_ONE: Quote = Quote {
    flush: true,
    ..quote("@'", "'@", None, true)
};
static CS_RAW: Quote = Quote {
    double: true,
    ..quote("@\"", "\"", None, true)
};
static CS_RAW_FORMAT: Quote = Quote {
    double: true,
    ..quote("@$\"", "\"", None, true)
};

// Block comments.
static SLASH_STAR: Block = block("/*", "*/", false);
static SLASH_STAR_NEST: Block = block("/*", "*/", true);
static PS_NOTE: Block = block("<#", "#>", false);
static LUA_NOTE: Block = block("--[[", "]]", false);
static LUA_NOTE_1: Block = block("--[=[", "]=]", false);
static CMAKE_NOTE: Block = block("#[[", "]]", false);
static RUBY_NOTE: Block = Block {
    flush: true,
    ..block("=begin", "=end", false)
};

/// A language with nothing in it, for the tables below to fill.
const BASE: Lang = Lang {
    name: "",
    words: "",
    fold: false,
    extra: "",
    notes: &[],
    apart: false,
    first_notes: &[],
    rem: "",
    blocks: &[],
    quotes: &[],
    quote_apart: false,
    keys: Keys::None,
    sections: false,
    sigils: "",
    dollar: false,
    dollar_paren: false,
    percent: false,
    slip: None,
    here: None,
    lifetimes: false,
    ticks: false,
    hex: false,
    markup: false,
};

/// The languages with `//`, `/* */` and both quotes.
const CURLY: Lang = Lang {
    notes: &["//"],
    blocks: &[&SLASH_STAR],
    quotes: &[&TWO, &ONE],
    ..BASE
};

static RUST: Lang = Lang {
    name: "rust",
    words: "as async await break const continue crate dyn else enum extern false fn for if impl in \
        let loop match mod move mut pub ref return self Self static struct super trait true type \
        union unsafe use where while bool char str u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 \
        isize f32 f64",
    blocks: &[&SLASH_STAR_NEST],
    quotes: &[
        &RUST_RAW_3,
        &RUST_RAW_2,
        &RUST_RAW_1,
        &RUST_RAW_B1,
        &RUST_RAW_B,
        &RUST_RAW,
        &TWO_ML,
    ],
    lifetimes: true,
    ..CURLY
};

static SCRIPT: Lang = Lang {
    name: "javascript",
    words: "abstract any as async await bigint boolean break case catch class const continue \
        debugger declare default delete do else enum export extends false finally for from function \
        get if implements import in infer instanceof interface is keyof let namespace never new null \
        number object of override private protected public readonly return satisfies set static \
        string super switch symbol this throw true try type typeof undefined unique unknown var \
        void while with yield",
    extra: "$",
    quotes: &[&TWO, &ONE, &TICK_ML],
    sigils: "@",
    slip: Some('\\'),
    ..CURLY
};

static C: Lang = Lang {
    name: "c",
    words: "alignas alignof auto bool break case catch char char8_t char16_t char32_t class concept \
        const const_cast consteval constexpr constinit continue co_await co_return co_yield decltype \
        default delete do double dynamic_cast else enum explicit export extern false final float for \
        friend goto if inline int int8_t int16_t int32_t int64_t long mutable namespace new noexcept \
        nullptr operator override private protected public register reinterpret_cast requires \
        restrict return short signed size_t sizeof static static_assert static_cast struct switch \
        template this thread_local throw true try typedef typeid typename uint8_t uint16_t uint32_t \
        uint64_t union unsigned using virtual void volatile wchar_t while NULL",
    quotes: &[&CPP_RAW, &TWO, &ONE],
    sigils: "#@",
    ticks: true,
    ..CURLY
};

static CSHARP: Lang = Lang {
    name: "csharp",
    words: "abstract as async await base bool break byte case catch char checked class const \
        continue decimal default delegate do double dynamic else enum event explicit extern false \
        finally fixed float for foreach get goto if implicit in init int interface internal is lock \
        long namespace new null object operator out override params partial private protected public \
        readonly record ref required return sbyte sealed set short sizeof stackalloc static string \
        struct switch this throw true try typeof uint ulong unchecked unsafe ushort using var virtual \
        void volatile when where while with yield",
    quotes: &[&TRIPLE_TWO_RAW, &CS_RAW_FORMAT, &CS_RAW, &TWO, &ONE],
    sigils: "#",
    ..CURLY
};

static JAVA: Lang = Lang {
    name: "java",
    words: "abstract assert boolean break byte case catch char class const continue default do \
        double else enum extends false final finally float for goto if implements import instanceof \
        int interface long native new null package permits private protected public record \
        return sealed short static strictfp super switch synchronized this throw throws transient \
        true try var void volatile while yield",
    quotes: &[&TRIPLE_TWO, &TWO, &ONE],
    sigils: "@",
    ..CURLY
};

static KOTLIN: Lang = Lang {
    name: "kotlin",
    words: "abstract actual annotation as break by catch class companion const constructor continue \
        crossinline data do else enum expect external false final finally for fun get if import in \
        infix init inline inner interface internal is lateinit noinline null object open operator \
        out override package private protected public reified return sealed set super suspend \
        tailrec this throw true try typealias val value var vararg when where while",
    blocks: &[&SLASH_STAR_NEST],
    quotes: &[&TRIPLE_TWO_RAW, &TWO, &ONE],
    sigils: "@",
    ..CURLY
};

static SWIFT: Lang = Lang {
    name: "swift",
    words: "actor any as associatedtype async await break case catch class continue convenience \
        default defer deinit do else enum extension fallthrough false fileprivate final for func get \
        guard if import in indirect infix init inout internal is isolated lazy let mutating nil \
        nonisolated nonmutating open operator optional override postfix precedencegroup prefix \
        private protocol public repeat required rethrows return self Self set some static struct \
        subscript super switch throw throws true try typealias unowned var weak where while",
    blocks: &[&SLASH_STAR_NEST],
    quotes: &[&TRIPLE_TWO, &TWO],
    sigils: "@#",
    ..CURLY
};

static GO: Lang = Lang {
    name: "go",
    words: "any bool break byte case chan complex64 complex128 const continue default defer else \
        error fallthrough false float32 float64 for func go goto if import int int8 int16 int32 int64 \
        interface iota map nil package range return rune select string struct switch true type uint \
        uint8 uint16 uint32 uint64 uintptr var",
    quotes: &[&TICK_RAW_ML, &TWO, &ONE],
    ..CURLY
};

static DART: Lang = Lang {
    name: "dart",
    words: "abstract as assert async await base bool break case catch class const continue covariant \
        default deferred do double dynamic else enum export extends extension external factory false \
        final finally for get if implements import in int interface is late library mixin new null \
        num on operator part required rethrow return sealed set show static super switch sync this \
        throw true try typedef var void when while with yield",
    blocks: &[&SLASH_STAR_NEST],
    quotes: &[&TRIPLE_TWO, &TRIPLE_ONE, &TWO, &ONE],
    sigils: "@",
    ..CURLY
};

static SCALA: Lang = Lang {
    name: "scala",
    words: "abstract case catch class def do else enum export extends false final finally for \
        forSome given if implicit import lazy match new null object override package private \
        protected return sealed super then this throw trait true try type using val var while with \
        yield",
    blocks: &[&SLASH_STAR_NEST],
    quotes: &[&TRIPLE_TWO_RAW, &TWO, &ONE],
    sigils: "@",
    ..CURLY
};

static GROOVY: Lang = Lang {
    name: "groovy",
    words: "abstract as assert boolean break byte case catch char class const continue def default \
        do double else enum extends false final finally float for if implements import in instanceof \
        int interface long new null package private protected public return short static super \
        switch synchronized this throw throws trait true try var void while",
    quotes: &[&TRIPLE_TWO, &TRIPLE_ONE, &TWO, &ONE],
    sigils: "@",
    ..CURLY
};

static PHP: Lang = Lang {
    name: "php",
    words: "abstract and array as bool break callable case catch class clone const continue declare \
        default do echo else elseif empty enddeclare endfor endforeach endif endswitch endwhile enum \
        extends false final finally float fn for foreach function global goto if implements include \
        include_once instanceof insteadof int interface isset list match mixed namespace new null or \
        parent print private protected public readonly require require_once return self static string \
        switch this throw trait true try unset use var void while xor yield",
    fold: true,
    notes: &["//", "#"],
    dollar: true,
    here: Some(("<<<", true)),
    ..CURLY
};

static SLINT: Lang = Lang {
    name: "slint",
    words: "animate as brush bool callback changed color component duration else enum export false \
        float for from function global if image import in in-out inherits int length out parent \
        percent physical-length private property public pure return root self states string struct \
        transitions true when",
    extra: "-",
    quotes: &[&TWO],
    keys: Keys::Tight,
    sigils: "@",
    hex: true,
    ..CURLY
};

static CSS: Lang = Lang {
    name: "css",
    extra: "-",
    blocks: &[&SLASH_STAR],
    quotes: &[&TWO, &ONE],
    keys: Keys::Tight,
    sigils: "@",
    hex: true,
    ..BASE
};

static SCSS: Lang = Lang {
    name: "scss",
    extra: "-",
    notes: &["//"],
    // The `//` in `url(//host)` and `https://host` is no comment.
    apart: true,
    dollar: true,
    blocks: &[&SLASH_STAR],
    quotes: &[&TWO, &ONE],
    keys: Keys::Tight,
    sigils: "@",
    hex: true,
    ..BASE
};

static PYTHON: Lang = Lang {
    name: "python",
    words: "and as assert async await break case class continue def del elif else except finally for \
        from global if import in is lambda match nonlocal not or pass raise return try while with \
        yield False None True self",
    notes: &["#"],
    quotes: &[&TRIPLE_TWO, &TRIPLE_ONE, &TWO, &ONE],
    sigils: "@",
    ..BASE
};

static SHELL: Lang = Lang {
    name: "shell",
    words: "alias begin break case continue declare do done echo elif else end esac eval exec exit \
        export fi for function if in local printf read readonly return select set shift source test \
        then time trap typeset unset until while",
    notes: &["#"],
    apart: true,
    quotes: &[&TWO_ML, &ONE_RAW_ML],
    dollar: true,
    slip: Some('\\'),
    here: Some(("<<", true)),
    ..BASE
};

static POWERSHELL: Lang = Lang {
    name: "powershell",
    words: "begin break catch class continue data do dynamicparam else elseif end enum exit filter \
        finally for foreach from function hidden if in param process return static switch throw trap \
        try until using while",
    fold: true,
    extra: "-",
    notes: &["#"],
    apart: true,
    blocks: &[&PS_NOTE],
    quotes: &[&PS_HERE_TWO, &PS_HERE_ONE, &PS_TWO, &ONE_TWICE_ML],
    dollar: true,
    slip: Some('`'),
    ..BASE
};

static BATCH: Lang = Lang {
    name: "batch",
    words: "assoc call cd cls copy defined del dir do echo else endlocal equ errorlevel exist exit \
        for geq goto gtr if in leq lss md mkdir move neq not off on pause popd pushd rd ren rmdir set \
        setlocal shift start title type",
    fold: true,
    first_notes: &["::"],
    rem: "rem",
    quotes: &[&TWO_RAW],
    percent: true,
    slip: Some('^'),
    ..BASE
};

static RUBY: Lang = Lang {
    name: "ruby",
    words: "alias and attr_accessor attr_reader attr_writer begin break case class def defined do \
        else elsif end ensure extend false for if in include module next nil not or private \
        protected public raise redo require require_relative rescue retry return self super then true \
        undef unless until when while yield",
    notes: &["#"],
    apart: true,
    blocks: &[&RUBY_NOTE],
    quotes: &[&TWO, &ONE, &TICK],
    here: Some(("<<", false)),
    ..BASE
};

static LUA: Lang = Lang {
    name: "lua",
    words: "and break do else elseif end false for function goto if in local nil not or repeat \
        return then true until while self",
    notes: &["--"],
    blocks: &[&LUA_NOTE, &LUA_NOTE_1],
    quotes: &[&LUA_LONG, &LUA_LONG_1, &TWO, &ONE],
    ..BASE
};

static SQL: Lang = Lang {
    name: "sql",
    words: "add all alter and as asc begin between bigint blob boolean by cascade case char check \
        column commit constraint create cross date decimal declare default delete desc distinct drop \
        else end exists false float foreign from full function group having if in index inner insert \
        int integer intersect into is join key left like limit not null numeric offset on or order \
        outer over partition primary procedure real references replace returning returns right \
        rollback row select set smallint table temporary text then timestamp to transaction trigger \
        true truncate union unique update using values varchar view when where with",
    fold: true,
    notes: &["--"],
    blocks: &[&SLASH_STAR],
    quotes: &[&ONE_TWICE_ML, &TWO_TWICE_ML, &TICK],
    ..BASE
};

static JSON: Lang = Lang {
    name: "json",
    words: "true false null",
    quotes: &[&TWO],
    keys: Keys::Spaced,
    ..CURLY
};

static YAML: Lang = Lang {
    name: "yaml",
    words: "true false null yes no on off",
    fold: true,
    extra: "-./",
    notes: &["#"],
    apart: true,
    quotes: &[&TWO, &ONE_TWICE],
    quote_apart: true,
    keys: Keys::Spaced,
    ..BASE
};

static TOML: Lang = Lang {
    name: "toml",
    words: "true false inf nan",
    extra: "-.",
    notes: &["#"],
    quotes: &[&TRIPLE_TWO, &TRIPLE_ONE_RAW, &TWO, &ONE_RAW],
    keys: Keys::Equals,
    sections: true,
    ..BASE
};

static INI: Lang = Lang {
    name: "ini",
    words: "true false yes no on off",
    fold: true,
    extra: "-.",
    first_notes: &["#", ";"],
    quotes: &[&TWO, &ONE],
    quote_apart: true,
    keys: Keys::Equals,
    sections: true,
    ..BASE
};

static MAKE: Lang = Lang {
    name: "make",
    words: "define else endef endif export ifdef ifeq ifndef ifneq include override private \
        undefine unexport vpath",
    extra: "-",
    notes: &["#"],
    quotes: &[&TWO, &ONE_RAW],
    quote_apart: true,
    keys: Keys::Equals,
    dollar: true,
    dollar_paren: true,
    slip: Some('\\'),
    ..BASE
};

static DOCKER: Lang = Lang {
    name: "dockerfile",
    words: "add arg as cmd copy entrypoint env expose from healthcheck label maintainer onbuild run \
        shell stopsignal user volume workdir",
    fold: true,
    extra: "-",
    first_notes: &["#"],
    quotes: &[&TWO, &ONE_RAW],
    quote_apart: true,
    dollar: true,
    slip: Some('\\'),
    ..BASE
};

static CMAKE: Lang = Lang {
    name: "cmake",
    words: "and block break command continue defined else elseif endblock endforeach endfunction \
        endif endmacro endwhile equal exists false foreach function greater if in less macro matches \
        not off on or return strequal target true while",
    fold: true,
    notes: &["#"],
    blocks: &[&CMAKE_NOTE],
    quotes: &[&LUA_LONG, &TWO_ML],
    dollar: true,
    slip: Some('\\'),
    ..BASE
};

static MARKUP: Lang = Lang {
    name: "markup",
    markup: true,
    ..BASE
};

/// The language of a file by its name, or None for one that is shown plain.
pub fn lang_of(path: &str) -> Option<&'static Lang> {
    let name = name_of(path).to_ascii_lowercase();
    match name.as_str() {
        "makefile" => return Some(&MAKE),
        "dockerfile" => return Some(&DOCKER),
        "cmakelists.txt" => return Some(&CMAKE),
        ".gitignore" | ".gitattributes" | ".editorconfig" | ".dockerignore" => return Some(&INI),
        _ => {}
    }
    Some(match ext_of(path)?.as_str() {
        "rs" => &RUST,
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => &SCRIPT,
        "c" | "h" | "cpp" | "hpp" | "cc" | "m" | "mm" => &C,
        "cs" => &CSHARP,
        "java" => &JAVA,
        "kt" => &KOTLIN,
        "swift" => &SWIFT,
        "go" => &GO,
        "dart" => &DART,
        "scala" => &SCALA,
        "groovy" | "gradle" => &GROOVY,
        "php" => &PHP,
        "slint" => &SLINT,
        "css" => &CSS,
        "scss" | "sass" | "less" => &SCSS,
        "py" | "pyw" => &PYTHON,
        "sh" | "bash" | "zsh" | "fish" => &SHELL,
        "ps1" | "psm1" | "psd1" => &POWERSHELL,
        "bat" | "cmd" => &BATCH,
        "rb" => &RUBY,
        "lua" => &LUA,
        "sql" => &SQL,
        "json" | "jsonc" => &JSON,
        "yaml" | "yml" => &YAML,
        "toml" | "lock" => &TOML,
        "ini" | "cfg" | "conf" => &INI,
        "cmake" => &CMAKE,
        "html" | "htm" | "xml" | "vue" | "svelte" => &MARKUP,
        _ => return None,
    })
}

/// The runs of `lines` (shaped, as the panel shows them), or None for a text over a cap (it is shown plain) and when
/// `stale` says nobody waits for it any more.
pub fn colour(
    lines: &[impl AsRef<str>],
    lang: &'static Lang,
    stale: &dyn Fn() -> bool,
) -> Option<Inks> {
    let bytes: usize = lines.iter().map(|l| l.as_ref().len()).sum();
    if lines.len() > COLOUR_LINES_MAX || bytes > COLOUR_BYTES_MAX {
        return None;
    }
    let main = Ready::new(lang);
    let mut page = lang.markup.then(Page::new);
    let mut state = State::default();
    let mut pen = Pen::default();
    let mut chars: Vec<char> = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        if n.is_multiple_of(STALE_EVERY) && stale() {
            return None;
        }
        pen.next_line();
        chars.clear();
        chars.extend(line.as_ref().chars());
        if chars.is_empty() {
            state.blank_line();
        } else if let Some(page) = page.as_mut() {
            page.line(&chars, &mut state, &mut pen);
        } else {
            code_line(&chars, &main, &mut state, &mut pen);
        }
    }
    Some(pen.done())
}

/// Collects the runs. The only way to make one, so the runs of a line have no gap and no overlap.
#[derive(Default)]
struct Pen {
    inks: Inks,
    /// The first run of the line being coloured.
    from: usize,
    /// The next character of that line.
    at: u32,
}

impl Pen {
    fn next_line(&mut self) {
        self.from = self.inks.runs.len();
        self.at = 0;
        self.inks.first.push(self.from as u32);
    }

    /// The next `n` characters are `ink`.
    fn put(&mut self, n: usize, ink: Ink) {
        if n == 0 {
            return;
        }
        let len = n as u32;
        let same =
            self.inks.runs.len() > self.from && self.inks.runs.last().is_some_and(|r| r.ink == ink);
        match self.inks.runs.last_mut() {
            Some(last) if same => last.len += len,
            _ => self.inks.runs.push(Run {
                start: self.at,
                len,
                ink,
            }),
        }
        self.at += len;
    }

    /// The next `n` characters are spaces: they join the run before them.
    fn space(&mut self, n: usize) {
        let ink = self
            .inks
            .runs
            .get(self.from..)
            .and_then(|line| line.last())
            .map_or(Ink::Plain, |r| r.ink);
        self.put(n, ink);
    }

    fn done(mut self) -> Inks {
        self.inks.first.push(self.inks.runs.len() as u32);
        self.inks
    }
}

/// A language with its keywords ready to look up.
struct Ready {
    lang: &'static Lang,
    words: HashSet<&'static str>,
}

impl Ready {
    fn new(lang: &'static Lang) -> Self {
        Self {
            lang,
            words: lang.words.split_ascii_whitespace().collect(),
        }
    }

    fn is_keyword(&self, word: &[char]) -> bool {
        let text: String = if self.lang.fold {
            word.iter().map(char::to_ascii_lowercase).collect()
        } else {
            word.iter().collect()
        };
        self.words.contains(text.as_str())
    }
}

/// What the end of a line leaves open.
#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Code,
    /// In a block comment, this many deep.
    Block(&'static Block, u32),
    Text(&'static Quote),
}

/// A here-document: it ends at a line that is only its word.
struct Here {
    word: String,
    /// That line may start with spaces.
    indent: bool,
}

#[derive(Default)]
struct State {
    mode: Mode,
    here: Option<Here>,
}

impl State {
    /// A string that may not go over lines but was carried on by its last character ends at an empty line.
    fn blank_line(&mut self) {
        if matches!(self.mode, Mode::Text(q) if !q.multi) {
            self.mode = Mode::Code;
        }
    }
}

/// One line (or, in a page, the part of one that is a script) of code.
fn code_line(part: &[char], ready: &Ready, state: &mut State, pen: &mut Pen) {
    if let Some(here) = &state.here {
        let line: String = part.iter().collect();
        let line = line.trim_end_matches([' ', ';', ',', ')']);
        let line = if here.indent { line.trim_start() } else { line };
        let ends = line == here.word;
        pen.put(part.len(), Ink::Str);
        if ends {
            state.here = None;
        }
        return;
    }
    let mut line = Line::default();
    let mut i = 0;
    while let Some(rest) = part.get(i..).filter(|r| !r.is_empty()) {
        let spaces = count(rest, |c| c.is_whitespace());
        if spaces > 0 && matches!(state.mode, Mode::Code) {
            pen.space(spaces);
            i += spaces;
            continue;
        }
        let (n, ink) = match state.mode {
            Mode::Block(b, deep) => {
                let (n, left) = block_end(rest, b, deep, i);
                state.mode = if left == 0 {
                    Mode::Code
                } else {
                    Mode::Block(b, left)
                };
                (n, Ink::Comment)
            }
            Mode::Text(q) => {
                let (n, open) = text_end(rest, q, i);
                if !open {
                    state.mode = Mode::Code;
                }
                (n, Ink::Str)
            }
            Mode::Code => {
                let before = part.get(..i).unwrap_or_default();
                code_step(rest, before, ready, &mut line, state)
            }
        };
        line.seen = true;
        // At least one, never past the end: whatever a step says, the runs join up to the line.
        let n = n.clamp(1, rest.len());
        pen.put(n, ink);
        i += n;
    }
    if line.here.is_some() {
        state.here = line.here;
    }
}

/// What was seen on the line so far.
#[derive(Default)]
struct Line {
    seen: bool,
    word: bool,
    colon: bool,
    /// A here-document that starts on the next line.
    here: Option<Here>,
}

/// The next piece of code: `rest` starts with a character that is no space, `before` is the line up to it.
fn code_step(
    rest: &[char],
    before: &[char],
    ready: &Ready,
    line: &mut Line,
    state: &mut State,
) -> (usize, Ink) {
    let lang = ready.lang;
    let all = rest.len();
    let Some(&c) = rest.first() else {
        return (1, Ink::Plain);
    };
    let last = before.last().copied();
    if lang.sections
        && !line.seen
        && let Some(n) = section(rest)
    {
        return (n, Ink::Keyword);
    }
    for b in lang.blocks.iter().copied() {
        if starts(rest, b.open) && (!b.flush || before.is_empty()) {
            state.mode = Mode::Block(b, 1);
            return (size(b.open), Ink::Comment);
        }
    }
    let apart = last.is_none_or(|p| p.is_whitespace() || ";){}|&".contains(p));
    if (!lang.apart || apart) && lang.notes.iter().any(|s| starts(rest, s)) {
        return (all, Ink::Comment);
    }
    if !line.seen && lang.first_notes.iter().any(|s| starts(rest, s)) {
        return (all, Ink::Comment);
    }
    if line.here.is_none()
        && let Some((open, gap)) = lang.here
        && last != Some('<')
        && let Some((n, here)) = here_doc(rest, open, gap)
        // In `$((1 << BITS))` it is a shift.
        && !before.windows(2).any(|w| w == ['(', '('])
    {
        line.here = Some(here);
        return (n, Ink::Str);
    }
    if lang.lifetimes && c == '\'' {
        return rust_tick(rest);
    }
    let after_word = last.is_some_and(is_word);
    if !(lang.quote_apart && after_word) {
        for q in lang.quotes.iter().copied() {
            if !starts(rest, q.open) {
                continue;
            }
            let from = size(q.open);
            let body = rest.get(from..).unwrap_or_default();
            let (n, open) = text_end(body, q, before.len() + from);
            if open {
                state.mode = Mode::Text(q);
            }
            let n = from + n;
            let after = rest.get(n..).unwrap_or_default();
            let ink = if !open && is_key(after, lang.keys, true) {
                Ink::Name
            } else {
                Ink::Str
            };
            return (n, ink);
        }
    }
    if lang.dollar && c == '$' {
        let n = variable(rest, lang.dollar_paren);
        return (n, if n > 1 { Ink::Name } else { Ink::Plain });
    }
    if lang.percent && c == '%' {
        let n = percent(rest);
        return (n, if n > 1 { Ink::Name } else { Ink::Plain });
    }
    if lang.hex && line.colon && c == '#' {
        let n = count(rest.get(1..).unwrap_or_default(), |c| c.is_alphanumeric());
        let digits = rest.iter().skip(1).take(n);
        if matches!(n, 3 | 4 | 6 | 8) && digits.copied().all(|c| c.is_ascii_hexdigit()) {
            return (n + 1, Ink::Number);
        }
    }
    let tail = rest.get(1..).unwrap_or_default();
    if lang.sigils.contains(c) && tail.first().is_some_and(|n| is_start(*n, "")) {
        line.word = true;
        return (1 + word_len(tail, lang.extra), Ink::Keyword);
    }
    if c.is_ascii_digit() {
        return (number(rest, lang.ticks), Ink::Number);
    }
    if is_start(c, lang.extra) {
        let n = word_len(rest, lang.extra);
        let word = rest.get(..n).unwrap_or_default();
        let after = rest.get(n..).unwrap_or_default();
        let first = !std::mem::replace(&mut line.word, true);
        if first && !lang.rem.is_empty() && size(lang.rem) == n && starts_fold(word, lang.rem) {
            return (all, Ink::Comment);
        }
        // `a.match` is a member, `0..self` is not.
        let member = last == Some('.') && !before.ends_with(&['.', '.']);
        let ink = if is_key(after, lang.keys, false) {
            Ink::Name
        } else if !member && ready.is_keyword(word) {
            Ink::Keyword
        } else if is_call(after) {
            Ink::Name
        } else {
            Ink::Plain
        };
        return (n, ink);
    }
    if lang.slip == Some(c) {
        return (2, Ink::Plain);
    }
    line.colon |= c == ':';
    (1, Ink::Plain)
}

/// How many characters `text` is.
fn size(text: &str) -> usize {
    text.chars().count()
}

/// True when `chars` starts with `text`.
fn starts(chars: &[char], text: &str) -> bool {
    text.chars()
        .enumerate()
        .all(|(i, c)| chars.get(i) == Some(&c))
}

/// [`starts`] in any case; `text` is in lower case.
fn starts_fold(chars: &[char], text: &str) -> bool {
    text.chars()
        .enumerate()
        .all(|(i, c)| chars.get(i).is_some_and(|x| x.to_ascii_lowercase() == c))
}

/// How many characters at the front are `ok`.
fn count(chars: &[char], ok: impl Fn(char) -> bool) -> usize {
    chars.iter().take_while(|c| ok(**c)).count()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// True for a character a word can start with. Of a language's extra ones only `$` can.
fn is_start(c: char, extra: &str) -> bool {
    c.is_alphabetic() || c == '_' || (c == '$' && extra.contains(c))
}

fn word_len(chars: &[char], extra: &str) -> usize {
    count(chars, |c| is_word(c) || extra.contains(c))
}

/// `after` a word: is it a call? `name(`, and a macro's `name!(`.
fn is_call(after: &[char]) -> bool {
    match after {
        ['(', ..] => true,
        ['!', next, ..] => matches!(next, '(' | '[' | '{'),
        _ => false,
    }
}

/// `after` a word or a string: does the value of a key follow?
fn is_key(after: &[char], keys: Keys, string: bool) -> bool {
    let next = after.get(count(after, |c| c == ' ')..).unwrap_or_default();
    match keys {
        Keys::None => false,
        Keys::Spaced if string => next.first() == Some(&':'),
        Keys::Spaced => {
            after.first() == Some(&':') && after.get(1).is_none_or(|c| c.is_whitespace())
        }
        Keys::Tight => !string && after.first() == Some(&':'),
        Keys::Equals => match next {
            ['=', '=', ..] => false,
            ['=', ..] | [':' | '?' | '+', '=', ..] => true,
            _ => false,
        },
    }
}

/// Where a block ends in `rest`, which starts at character `col` of the line: how much of it belongs to the block, and
/// how deep the line's end still is.
fn block_end(rest: &[char], b: &Block, deep: u32, col: usize) -> (usize, u32) {
    let mut n = 0;
    let mut deep = deep;
    while let Some(at) = rest.get(n..).filter(|r| !r.is_empty()) {
        if starts(at, b.close) && (!b.flush || col + n == 0) {
            n += size(b.close);
            deep = deep.saturating_sub(1);
            if deep == 0 {
                return (n, 0);
            }
        } else if b.nest && starts(at, b.open) {
            n += size(b.open);
            deep = deep.saturating_add(1);
        } else {
            n += 1;
        }
    }
    (n, deep)
}

/// Where a string ends in `rest`, which starts at character `col` of the line: how much of it belongs to the string,
/// and whether it goes on in the next line.
fn text_end(rest: &[char], q: &Quote, col: usize) -> (usize, bool) {
    let close = size(q.close);
    let mut n = 0;
    while let Some(at) = rest.get(n..).filter(|r| !r.is_empty()) {
        if q.esc.is_some() && at.first().copied() == q.esc {
            n += 2;
        } else if starts(at, q.close) && (!q.flush || col + n == 0) {
            n += close;
            if !(q.double && starts(at.get(close..).unwrap_or_default(), q.close)) {
                return (n, false);
            }
            n += close;
        } else {
            n += 1;
        }
    }
    // An escape as the last character carries even a one-line string on.
    (n.min(rest.len()), q.multi || n > rest.len())
}

/// `[name]` or `[[name]]` alone on a line (a comment may follow): how long it is.
fn section(rest: &[char]) -> Option<usize> {
    let marks = count(rest, |c| c == '[');
    let first = rest.get(marks)?;
    if marks == 0 || !(first.is_alphabetic() || "_*.".contains(*first)) {
        return None;
    }
    let end = rest.iter().position(|c| *c == ']')?;
    if rest.iter().take(end).any(|c| *c == ',') {
        return None;
    }
    let n = end + count(rest.get(end..)?, |c| c == ']');
    let after = rest.get(n..)?.iter().find(|c| !c.is_whitespace());
    after.is_none_or(|c| matches!(c, '#' | ';')).then_some(n)
}

/// `<<EOF`, `<<-"EOF"`, `<<~EOF`: how long it is, and the document it starts. `gap` says whether spaces may come before
/// the word. A word in lower case counts only when it is quoted or right after the mark: `1 << n` is a shift.
fn here_doc(rest: &[char], open: &str, gap: bool) -> Option<(usize, Here)> {
    if !starts(rest, open) {
        return None;
    }
    let mut n = size(open);
    let indent = matches!(rest.get(n), Some('-' | '~'));
    n += usize::from(indent);
    let spaces = count(rest.get(n..)?, |c| c == ' ');
    if spaces > 0 && !gap {
        return None;
    }
    n += spaces;
    let mark = rest.get(n).copied().filter(|c| matches!(c, '\'' | '"'));
    n += usize::from(mark.is_some());
    let len = count(rest.get(n..)?, is_word);
    let word: String = rest.get(n..n + len)?.iter().collect();
    let first = word.chars().next()?;
    if first.is_numeric() || (mark.is_none() && spaces > 0 && first.is_lowercase()) {
        return None;
    }
    n += len;
    if mark.is_some() {
        if rest.get(n).copied() != mark {
            return None;
        }
        n += 1;
    }
    Some((n, Here { word, indent }))
}

/// Rust's `'`: a character (`'a'`, `'\n'`) or a lifetime (`'a`).
fn rust_tick(rest: &[char]) -> (usize, Ink) {
    match rest {
        [_, '\\', ..] => {
            let body = rest.get(1..).unwrap_or_default();
            (1 + text_end(body, &ONE, 1).0, Ink::Str)
        }
        [_, c, '\'', ..] if *c != '\'' => (3, Ink::Str),
        [_, c, ..] if is_start(*c, "") => {
            let word = rest.get(1..).unwrap_or_default();
            (1 + word_len(word, ""), Ink::Name)
        }
        _ => (1, Ink::Plain),
    }
}

/// `$name`, `${name}`, `$1`, `$?`, and `$(name)` where `paren` says so: how long it is, 1 for a lone `$`.
fn variable(rest: &[char], paren: bool) -> usize {
    let close = match rest.get(1) {
        Some('{') => '}',
        Some('(') if paren => ')',
        Some(c) if is_start(*c, "") => {
            return 1 + word_len(rest.get(1..).unwrap_or_default(), "");
        }
        Some(c) if c.is_ascii_digit() || "?@#$!*^<".contains(*c) => return 2,
        _ => return 1,
    };
    rest.iter().position(|c| *c == close).map_or(1, |n| n + 1)
}

/// `%NAME%`, `%NAME:~0,3%`, `%1`, `%~dp0`, `%%i`: how long it is, 1 for a lone `%`.
fn percent(rest: &[char]) -> usize {
    let tail = rest.get(1..).unwrap_or_default();
    match tail {
        ['%', c, ..] if c.is_alphabetic() => return 3,
        ['~', more @ ..] => {
            let letters = count(more, |c| c.is_ascii_alphabetic());
            let digit = more.get(letters).is_some_and(char::is_ascii_digit);
            return if digit { letters + 3 } else { 1 };
        }
        [c, ..] if c.is_ascii_digit() => return 2,
        _ => {}
    }
    let n = count(tail, |c| is_word(c) || ":~,-=*".contains(c));
    if n > 0 && tail.get(n) == Some(&'%') {
        n + 2
    } else {
        1
    }
}

/// A number and what belongs to it: `0xff`, `1_000u32`, `1.5e-3`, `10px`; `1'000` where `ticks` says so.
fn number(rest: &[char], ticks: bool) -> usize {
    let hex = matches!(rest, ['0', 'x' | 'X', ..]);
    let mut n = 0;
    let mut last = ' ';
    while let Some(&c) = rest.get(n) {
        let next = rest.get(n + 1).copied().unwrap_or(' ');
        let part = c.is_ascii_alphanumeric()
            || c == '_'
            || (c == '.' && next.is_ascii_digit())
            || (ticks && c == '\'' && next.is_ascii_hexdigit())
            || (matches!(c, '+' | '-')
                && !hex
                && matches!(last, 'e' | 'E')
                && next.is_ascii_digit());
        if !part {
            break;
        }
        last = c;
        n += 1;
    }
    n
}

/// The part of a page that is in another language.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Embed {
    Script,
    Style,
}

impl Embed {
    fn close(self) -> &'static str {
        match self {
            Embed::Script => "</script",
            Embed::Style => "</style",
        }
    }
}

#[derive(Clone, Copy)]
enum Spot {
    /// The words of the page.
    Out,
    Comment,
    Tag,
    /// In an attribute's value.
    Value(char),
}

/// A page: HTML, XML, Vue, Svelte.
struct Page {
    spot: Spot,
    /// The block the tag being read opens, and with `live` the block we are in.
    embed: Option<Embed>,
    live: bool,
    script: Ready,
    style: Ready,
}

impl Page {
    fn new() -> Self {
        Self {
            spot: Spot::Out,
            embed: None,
            live: false,
            script: Ready::new(&SCRIPT),
            style: Ready::new(&SCSS),
        }
    }

    fn line(&mut self, part: &[char], state: &mut State, pen: &mut Pen) {
        let mut i = 0;
        while let Some(rest) = part.get(i..).filter(|r| !r.is_empty()) {
            if self.live
                && let Some(embed) = self.embed
            {
                // The closing tag ends the block even inside a string or a comment, as a browser reads it.
                let end = (0..rest.len()).find(|k| {
                    rest.get(*k..)
                        .is_some_and(|at| starts_fold(at, embed.close()))
                });
                let n = end.unwrap_or(rest.len());
                let ready = match embed {
                    Embed::Script => &self.script,
                    Embed::Style => &self.style,
                };
                code_line(rest.get(..n).unwrap_or_default(), ready, state, pen);
                i += n;
                if end.is_some() {
                    self.live = false;
                    self.embed = None;
                    *state = State::default();
                }
                continue;
            }
            let spaces = count(rest, |c| c.is_whitespace());
            if spaces > 0 {
                pen.space(spaces);
                i += spaces;
                continue;
            }
            let (n, ink) = self.step(rest);
            let n = n.clamp(1, rest.len());
            pen.put(n, ink);
            i += n;
        }
    }

    /// The next piece of the page itself; `rest` starts with a character that is no space.
    fn step(&mut self, rest: &[char]) -> (usize, Ink) {
        match self.spot {
            Spot::Comment => {
                let end = rest.windows(3).position(|w| w == ['-', '-', '>']);
                if end.is_some() {
                    self.spot = Spot::Out;
                }
                (end.map_or(rest.len(), |n| n + 3), Ink::Comment)
            }
            Spot::Value(quote) => {
                let end = rest.iter().position(|c| *c == quote);
                if end.is_some() {
                    self.spot = Spot::Tag;
                }
                (end.map_or(rest.len(), |n| n + 1), Ink::Str)
            }
            Spot::Out if starts(rest, "<!--") => {
                self.spot = Spot::Comment;
                (4, Ink::Comment)
            }
            Spot::Out => {
                let mark = match rest {
                    ['<', '/' | '!' | '?', ..] => 2,
                    ['<', c, ..] if c.is_alphabetic() => 1,
                    _ => {
                        let words = count(rest.get(1..).unwrap_or_default(), |c| c != '<');
                        return (1 + words, Ink::Plain);
                    }
                };
                let name = rest.get(mark..).unwrap_or_default();
                let len = word_len(name, "-:.");
                let is = |tag: &str| mark == 1 && size(tag) == len && starts_fold(name, tag);
                self.embed = if is("script") {
                    Some(Embed::Script)
                } else if is("style") {
                    Some(Embed::Style)
                } else {
                    None
                };
                self.spot = Spot::Tag;
                (mark + len, Ink::Keyword)
            }
            Spot::Tag => match rest {
                ['/' | '?', '>', ..] => {
                    self.spot = Spot::Out;
                    self.embed = None;
                    (2, Ink::Keyword)
                }
                ['>', ..] => {
                    self.spot = Spot::Out;
                    self.live = self.embed.is_some();
                    (1, Ink::Keyword)
                }
                [quote @ ('"' | '\''), ..] => {
                    self.spot = Spot::Value(*quote);
                    (1, Ink::Str)
                }
                ['=' | '/', ..] => (1, Ink::Plain),
                _ => {
                    let len = count(rest, |c| {
                        !c.is_whitespace() && !matches!(c, '=' | '>' | '/' | '"' | '\'')
                    });
                    (len, Ink::Name)
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sample of every language, and what one word of each kind in it is. An empty word: the language has none.
    struct Sample {
        path: &'static str,
        text: &'static str,
        keyword: &'static str,
        string: &'static str,
        comment: &'static str,
        number: &'static str,
        name: &'static str,
    }

    const SAMPLES: &[Sample] = &[
        Sample {
            path: "a.rs",
            text: "// top\nfn main<'a>() {\n    let c = '\\''; /* in /* deep */ out */ let n = 1_000u32;\n    println!(\"hi \\\" {}\", r#\"raw \" text\"#);\n}",
            keyword: "let c",
            string: "raw",
            comment: "out",
            number: "1_000",
            name: "println",
        },
        Sample {
            path: "a.tsx",
            text: "import x from 'y';\nconst a = `one ${b}\ntwo`; // note\nfoo(0x1F, /[\\/\\/]/);",
            keyword: "const",
            string: "two",
            comment: "note",
            number: "0x1F",
            name: "foo",
        },
        Sample {
            path: "a.cpp",
            text: "#include <x.h>\nint main() { /* note\n more */ return 1'000; }\nauto s = R\"(raw \" text)\"; char c = '\"';",
            keyword: "return",
            string: "raw",
            comment: "more",
            number: "1'000",
            name: "main",
        },
        Sample {
            path: "a.cs",
            text: "#region x\npublic void Run() { var s = @\"one \"\"two\"\"\nthree\"; int n = 42; } // note",
            keyword: "public",
            string: "three",
            comment: "note",
            number: "42",
            name: "Run",
        },
        Sample {
            path: "a.java",
            text: "@Override\npublic int go() { return 7L; } // note\nString s = \"text\";",
            keyword: "@Override",
            string: "text",
            comment: "note",
            number: "7L",
            name: "go",
        },
        Sample {
            path: "a.kt",
            text: "fun go() = \"\"\"one\ntwo\"\"\" // note\nval n = 1.5e-3",
            keyword: "val",
            string: "two",
            comment: "note",
            number: "1.5e-3",
            name: "go",
        },
        Sample {
            path: "a.swift",
            text: "func go() { let s = \"it's\"; let n = 3.14 } // note",
            keyword: "func",
            string: "it's",
            comment: "note",
            number: "3.14",
            name: "go",
        },
        Sample {
            path: "a.go",
            text: "func main() {\n s := `one\ntwo`\n n := 10 // note\n}",
            keyword: "func",
            string: "two",
            comment: "note",
            number: "10",
            name: "main",
        },
        Sample {
            path: "a.dart",
            text: "void main() { var s = '''one\ntwo'''; var n = 5; } // note",
            keyword: "void",
            string: "two",
            comment: "note",
            number: "5",
            name: "main",
        },
        Sample {
            path: "a.scala",
            text: "def go() = \"text\" // note\nval n = 8",
            keyword: "def",
            string: "text",
            comment: "note",
            number: "8",
            name: "go",
        },
        Sample {
            path: "build.gradle",
            text: "def v = 'text' // note\nimplementation('x')\nint n = 9",
            keyword: "def",
            string: "text",
            comment: "note",
            number: "9",
            name: "implementation",
        },
        Sample {
            path: "a.php",
            text: "<?php\nfunction go($arg) { return 'text'; } # note\n$n = 12;\necho <<<EOT\nbody\nEOT;\n",
            keyword: "return",
            string: "body",
            comment: "note",
            number: "12",
            name: "$arg",
        },
        Sample {
            path: "a.slint",
            text: "component A inherits Rect {\n  width: 10px; // note\n  color: #ff00aa; text: \"text\";\n}",
            keyword: "component",
            string: "\"text\"",
            comment: "note",
            number: "#ff00aa",
            name: "width",
        },
        Sample {
            path: "a.css",
            text: "@media print { a { color: #fff; margin: 2em; } } /* note */\nb { content: 'text'; }",
            keyword: "@media",
            string: "text",
            comment: "note",
            number: "#fff",
            name: "margin",
        },
        Sample {
            path: "a.scss",
            text: "$pad: 4px; // note\n@use 'text';\na { background: url(https://x.y/z); top: 0; }",
            keyword: "@use",
            string: "text",
            comment: "note",
            number: "4px",
            name: "$pad",
        },
        Sample {
            path: "a.py",
            text: "@wraps\ndef go(x):\n    \"\"\"one\n    it's two\"\"\"\n    return 0x10 # note's",
            keyword: "return",
            string: "two",
            comment: "note",
            number: "0x10",
            name: "go",
        },
        Sample {
            path: "a.sh",
            text: "#!/bin/sh\nif [ $# -gt 10 ]; then # note\n  cat <<'EOF' > x\ndon't\nEOF\n  echo \"$HOME\" ${PATH}\nfi",
            keyword: "then",
            string: "don't",
            comment: "note",
            number: "10",
            name: "${PATH}",
        },
        Sample {
            path: "a.ps1",
            text: "<# note\n more #>\nFunction Go { Param($Name) }\n$s = @\"\nhere \" text\n\"@\n$n = 15",
            keyword: "Function",
            string: "here",
            comment: "more",
            number: "15",
            name: "$Name",
        },
        Sample {
            path: "a.bat",
            text: "@ECHO off\nREM don't note\n:: second\nset X=\"text\"\nif %X%==20 goto :end",
            keyword: "goto",
            string: "text",
            comment: "note",
            number: "20",
            name: "%X%",
        },
        Sample {
            path: "a.rb",
            text: "=begin\nit's a note\n=end\ndef go(x)\n  y = <<~SQL\n    don't\n  SQL\n  return 30\nend",
            keyword: "return",
            string: "don't",
            comment: "note",
            number: "30",
            name: "go",
        },
        Sample {
            path: "a.lua",
            text: "--[[ one\nnote ]] local s = [[a\ntext]]\nprint(40) -- x",
            keyword: "local",
            string: "text",
            comment: "note",
            number: "40",
            name: "print",
        },
        Sample {
            path: "a.sql",
            text: "SELECT count(*) FROM t WHERE a = 'it''s text' -- note\n LIMIT 50;",
            keyword: "SELECT",
            string: "text",
            comment: "note",
            number: "50",
            name: "count",
        },
        Sample {
            path: "a.jsonc",
            text: "{ // note\n  \"key\": \"text\", \"n\": -60, \"b\": true }",
            keyword: "true",
            string: "text",
            comment: "note",
            number: "60",
            name: "\"key\"",
        },
        Sample {
            path: "a.yml",
            text: "a-key: don't stop # note\nurl: http://x/y#z\nb: 'text'\nc: true\nd: 70",
            keyword: "true",
            string: "text",
            comment: "note",
            number: "70",
            name: "a-key",
        },
        Sample {
            path: "Cargo.toml",
            text: "[package.x] # note\nname = \"text\"\nlist = [\n  [\"a\", \"b\"],\n]\nn = 80",
            keyword: "[package.x]",
            string: "text",
            comment: "note",
            number: "80",
            name: "name",
        },
        Sample {
            path: "a.ini",
            text: "; note\n[Main]\nname=\"text\"\nother = don't\nn=90",
            keyword: "[Main]",
            string: "text",
            comment: "note",
            number: "90",
            name: "other",
        },
        Sample {
            path: "Makefile",
            text: "ifeq ($(OS),x) # note\nCC := \"text\"\nendif\nall:\n    echo 11",
            keyword: "ifeq",
            string: "text",
            comment: "note",
            number: "11",
            name: "$(OS)",
        },
        Sample {
            path: "Dockerfile",
            text: "# note\nFROM x AS y\nENV A=\"text\" B=$HOME\nEXPOSE 8080",
            keyword: "FROM",
            string: "text",
            comment: "note",
            number: "8080",
            name: "$HOME",
        },
        Sample {
            path: "CMakeLists.txt",
            text: "#[[ one\nnote ]]\nif(ON)\nproject(x \"text\" 12)\nendif()",
            keyword: "endif",
            string: "text",
            comment: "note",
            number: "12",
            name: "project",
        },
        Sample {
            path: "a.vue",
            text: "<!-- a\nnote -->\n<p class=\"text\" @click=\"go\">it's 5 < 6</p>\n<script setup>\nconst n = 13 // x\n</script>\n<style>\na { top: 1px }\n</style>",
            keyword: "const",
            string: "text",
            comment: "note",
            number: "13",
            name: "class",
        },
    ];

    fn never() -> bool {
        false
    }

    fn inks_of(path: &str, text: &str) -> (Vec<String>, Inks) {
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let lang = lang_of(path).unwrap_or_else(|| panic!("{path} has no language"));
        let inks = colour(&lines, lang, &never).unwrap();
        (lines, inks)
    }

    /// The ink of the first character of `needle`, where the text has it first.
    fn ink_at(path: &str, text: &str, needle: &str) -> Ink {
        let (lines, inks) = inks_of(path, text);
        let (n, line, byte) = lines
            .iter()
            .enumerate()
            .find_map(|(n, l)| l.find(needle).map(|at| (n, l, at)))
            .unwrap_or_else(|| panic!("{path} has no {needle:?}"));
        let col = line[..byte].chars().count() as u32;
        inks.line(n)
            .iter()
            .find(|r| r.start <= col && col < r.start + r.len)
            .unwrap_or_else(|| panic!("{path}: no run at {needle:?}"))
            .ink
    }

    fn check_joined(path: &str, lines: &[String], inks: &Inks) {
        for (n, line) in lines.iter().enumerate() {
            let mut at = 0;
            let mut last = None;
            for r in inks.line(n) {
                assert_eq!(r.start, at, "{path}: a gap in {line:?}");
                assert!(r.len > 0, "{path}: an empty run in {line:?}");
                assert_ne!(last, Some(r.ink), "{path}: not merged in {line:?}");
                last = Some(r.ink);
                at += r.len;
            }
            assert_eq!(at as usize, line.chars().count(), "{path}: {line:?}");
        }
        assert!(inks.line(lines.len()).is_empty());
        assert!(inks.line(usize::MAX - 1).is_empty());
    }

    fn check_family(paths: &[&str]) {
        for path in paths {
            let s = SAMPLES
                .iter()
                .find(|s| s.path == *path)
                .unwrap_or_else(|| panic!("no sample {path}"));
            for (word, ink) in [
                (s.keyword, Ink::Keyword),
                (s.string, Ink::Str),
                (s.comment, Ink::Comment),
                (s.number, Ink::Number),
                (s.name, Ink::Name),
            ] {
                assert_eq!(ink_at(path, s.text, word), ink, "{path}: {word:?}");
            }
        }
    }

    #[test]
    fn the_languages_with_braces_are_coloured() {
        check_family(&["a.rs", "a.tsx", "a.cpp", "a.cs", "a.java", "a.kt"]);
        check_family(&["a.swift", "a.go", "a.dart", "a.scala", "build.gradle"]);
        check_family(&["a.php", "a.slint"]);
    }

    #[test]
    fn the_script_languages_are_coloured() {
        check_family(&["a.py", "a.sh", "a.ps1", "a.bat", "a.rb", "a.lua", "a.sql"]);
    }

    #[test]
    fn the_data_and_build_files_are_coloured() {
        check_family(&["a.jsonc", "a.yml", "Cargo.toml", "a.ini"]);
        check_family(&["Makefile", "Dockerfile", "CMakeLists.txt"]);
    }

    #[test]
    fn style_sheets_and_pages_are_coloured() {
        check_family(&["a.css", "a.scss", "a.vue"]);
        let vue = SAMPLES.iter().find(|s| s.path == "a.vue").unwrap().text;
        assert_eq!(
            ink_at("a.vue", vue, "it's"),
            Ink::Plain,
            "words of the page"
        );
        assert_eq!(ink_at("a.vue", vue, "</script"), Ink::Keyword);
        assert_eq!(ink_at("a.vue", vue, "top"), Ink::Name, "the style block");
        assert_eq!(ink_at("a.vue", vue, "</style"), Ink::Keyword);
    }

    #[test]
    fn every_sample_has_its_own_language_and_every_language_a_sample() {
        let mut names: Vec<&str> = SAMPLES
            .iter()
            .map(|s| lang_of(s.path).unwrap().name())
            .collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SAMPLES.len());
        let known = [&crate::preview::TEXT_EXTS[..], crate::preview::SOURCE_EXTS].concat();
        for ext in known {
            if let Some(lang) = lang_of(&format!("x.{ext}")) {
                assert!(names.contains(&lang.name()), "{ext} has no sample");
            }
        }
        // The files known by their whole name.
        let whole = crate::preview::SOURCE_NAMES.iter().copied();
        for name in whole.chain(["CMakeLists.txt"]) {
            if let Some(lang) = lang_of(name) {
                assert!(names.contains(&lang.name()), "{name} has no sample");
            }
        }
        for name in ["a.txt", "a.md", "a.log", "a.csv", "a.diff", "LICENSE", "x"] {
            assert!(lang_of(name).is_none(), "{name} stays plain");
        }
    }

    #[test]
    fn the_runs_of_a_line_join_to_the_line() {
        // Pieces that open and close things, put together in an order no person would write.
        const PIECES: &str = "\" ' ` \\ /* */ // # [[ ]] -- <!-- --> < > <script> </script> <style> \
            =begin =end \"\"\" ''' @\" \"@ $ ${ } $( ) % %% %~ << <<< EOF ( r#\" \"# 0x 1e 1. - : = a if \
            \u{e6} \u{4e2d} \u{1f600} [U+202E] \u{fffd} \u{2026} ^ ! @ , ; ~";
        let mut pieces: Vec<&str> = PIECES.split(' ').collect();
        pieces.extend([" ", "    ", "\n", "\n", "\n"]);
        let mut seed: u32 = 7;
        let mut junk = String::new();
        for _ in 0..6000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            junk.push_str(pieces[(seed >> 16) as usize % pieces.len()]);
        }
        for s in SAMPLES {
            for text in [s.text, junk.as_str()] {
                let (lines, inks) = inks_of(s.path, text);
                check_joined(s.path, &lines, &inks);
            }
        }
    }

    #[test]
    fn every_language_survives_every_prefix_of_its_sample() {
        for s in SAMPLES {
            for (end, _) in s.text.char_indices() {
                let (lines, inks) = inks_of(s.path, &s.text[..end]);
                check_joined(s.path, &lines, &inks);
            }
        }
    }

    #[test]
    fn a_block_comment_and_a_triple_string_go_over_lines() {
        let text = "a /* one\n\ntwo */ b\nc";
        for (word, ink) in [("two", Ink::Comment), ("b", Ink::Plain), ("c", Ink::Plain)] {
            assert_eq!(ink_at("a.c", text, word), ink, "{word}");
        }
        let text = "x = '''one\n\n\"two'''\ny";
        assert_eq!(ink_at("a.py", text, "two"), Ink::Str);
        assert_eq!(ink_at("a.py", text, "y"), Ink::Plain);
        // Rust's comments nest and C's do not.
        let text = "/* a /* b */ c */";
        assert_eq!(ink_at("a.rs", text, "c"), Ink::Comment);
        assert_eq!(ink_at("a.c", text, "c"), Ink::Plain);
    }

    #[test]
    fn a_quote_in_a_comment_starts_no_string() {
        for (path, text) in [
            ("a.rs", "// don't\nx"),
            ("a.py", "# '''\nx"),
            ("a.sh", "# don't\nx"),
            ("a.ps1", "<# \" #>\nx"),
            ("a.bat", "rem \"\nx"),
            ("a.html", "<!-- \" -->\nx"),
        ] {
            assert_eq!(ink_at(path, text, "x"), Ink::Plain, "{path}");
        }
        // Nor does a comment mark in a string start a comment.
        assert_eq!(ink_at("a.js", "a = 'http://x' + b", "b"), Ink::Plain);
        assert_eq!(ink_at("a.sh", "echo ${#a} b", "b"), Ink::Plain);
    }

    #[test]
    fn an_unclosed_string_ends_with_its_line_where_the_language_says_so() {
        assert_eq!(ink_at("a.js", "a = 'one\nb", "b"), Ink::Plain);
        assert_eq!(ink_at("a.js", "a = 'one\\\ntwo' + b", "two"), Ink::Str);
        assert_eq!(ink_at("a.js", "a = 'one\\\n\nb", "b"), Ink::Plain);
        assert_eq!(ink_at("a.rs", "a = \"one\nb", "b"), Ink::Str);
        assert_eq!(ink_at("a.yml", "a: 'one\nb", "b"), Ink::Plain);
    }

    #[test]
    fn a_shift_and_a_here_string_start_no_here_document() {
        for (path, text) in [
            ("a.sh", "a=$((1 << BITS))\nx"),
            ("a.sh", "cat <<< WORD\nx"),
            ("a.rb", "list << Item\nx"),
            ("a.php", "$a = 1 << 3;\nx"),
        ] {
            assert_eq!(ink_at(path, text, "x"), Ink::Plain, "{path}: {text:?}");
        }
        let text = "cat <<-EOF; echo a\n  body\n  EOF\nx";
        assert_eq!(ink_at("a.sh", text, "body"), Ink::Str);
        assert_eq!(ink_at("a.sh", text, "x"), Ink::Plain);
    }

    #[test]
    fn a_lifetime_is_no_open_character() {
        let text = "fn f<'a>(x: &'a str) -> char { 'b' }";
        assert_eq!(ink_at("a.rs", text, "'a"), Ink::Name);
        assert_eq!(ink_at("a.rs", text, "str"), Ink::Keyword);
        assert_eq!(ink_at("a.rs", text, "'b'"), Ink::Str);
    }

    #[test]
    fn spaces_join_the_run_before_them() {
        let (_, inks) = inks_of("a.rs", "  let mut x");
        let runs: Vec<(u32, Ink)> = inks.line(0).iter().map(|r| (r.len, r.ink)).collect();
        assert_eq!(runs, [(2, Ink::Plain), (8, Ink::Keyword), (1, Ink::Plain)]);
    }

    #[test]
    fn a_big_file_is_plain() {
        let lang = lang_of("a.rs").unwrap();
        let lines = vec!["x"; COLOUR_LINES_MAX];
        assert!(colour(&lines, lang, &never).is_some(), "at the cap");
        let lines = vec!["x"; COLOUR_LINES_MAX + 1];
        assert!(colour(&lines, lang, &never).is_none(), "too many lines");
        let line = "x".repeat(COLOUR_BYTES_MAX / 100);
        assert!(colour(&[line.as_str(); 101], lang, &never).is_none());
        assert!(colour(&[] as &[&str], lang, &never).is_some());
    }

    #[test]
    fn a_stale_colouring_stops() {
        let lang = lang_of("a.rs").unwrap();
        let lines = vec!["let x = 1;"; 5000];
        let asked = std::cell::Cell::new(0);
        let gone = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        assert!(colour(&lines, lang, &gone).is_none());
        assert_eq!(asked.get(), 3, "it stops at the first yes");
    }
}
