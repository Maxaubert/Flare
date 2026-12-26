//! Session search: which transcripts are looked through, which messages match, what is shown of them, and that a
//! search is bounded and can be stopped. The transcripts are made up; the folders are no real ones.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use flare_agent::resume::encode_cwd;
use flare_convo::search::{
    Caps, Event, Found, HEAD, LINE_MAX, Match, Outcome, Part, Query, RESULTS_MAX, SNIPPET_MAX,
    Of, Store, THREADS_MAX, Want, list, newest_match, newest_match_with, run, snippet, transcripts,
};
use serde_json::{Value, json};

const CWD: &str = "/work/alpha";

static GO: AtomicBool = AtomicBool::new(false);

fn id(n: usize) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

fn user(text: &str) -> String {
    json!({"type": "user", "entrypoint": "cli", "cwd": CWD, "message": {"role": "user", "content": text}})
        .to_string()
}

fn reply(text: &str) -> String {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
        .to_string()
}

/// A line whose message is `json`, as it stands between the quotes in the file.
fn raw(json: &str) -> String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":"{json}"}}}}"#)
}

/// A made-up Claude folder.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        Home(tempfile::tempdir().expect("a temp folder"))
    }

    fn projects(&self) -> PathBuf {
        self.0.path().join("projects")
    }

    fn stores(&self) -> Vec<Store> {
        vec![Store {
            projects: self.projects(),
            account: None,
            aside: false,
        }]
    }

    /// The text of a file under the projects folder, every folder on the way made.
    fn put(&self, path: &str, text: &str) -> PathBuf {
        let file = self.projects().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }

    /// Session `n` of the folder [`CWD`], each line ended.
    fn session(&self, n: usize, lines: &[String]) -> PathBuf {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.put(&format!("{}/{}.jsonl", encode_cwd(CWD), id(n)), &text)
    }

    /// The only session there is.
    fn only(&self) -> Found {
        let all = transcripts(&self.stores(), &GO);
        assert_eq!(all.len(), 1);
        all[0].clone()
    }

    fn look(&self, words: &str) -> Option<Match> {
        found(newest_match(&self.only(), &query(words), &GO))
    }
}

fn query(words: &str) -> Query {
    Query::new(words).expect("words to look for")
}

fn found(o: Outcome) -> Option<Match> {
    match o {
        Outcome::Match(m) => Some(*m),
        _ => None,
    }
}

fn text(parts: &[Part]) -> String {
    parts.iter().map(|p| p.text.as_str()).collect()
}

fn marked(parts: &[Part]) -> Vec<&str> {
    parts
        .iter()
        .filter(|p| p.hit)
        .map(|p| p.text.as_str())
        .collect()
}

fn line_of(m: Option<Match>) -> String {
    text(&m.expect("a match").line)
}

#[test]
fn a_session_is_found_by_every_word_in_one_message_in_any_order_and_case() {
    let home = Home::new();
    home.session(1, &[user("Fix the Blue parser"), reply("Done.")]);
    let m = home.look("PARSER blue").expect("a match");
    assert_eq!(text(&m.line), "Fix the Blue parser");
    assert_eq!(marked(&m.line), ["Blue", "parser"]);
    assert_eq!(m.found.id, id(1));
    assert!(home.look("parser green").is_none());
    // Too little to look for.
    for typed in ["", "  ", "a", " a "] {
        assert!(Query::new(typed).is_none(), "{typed:?}");
    }
}

#[test]
fn words_spread_over_two_messages_do_not_match() {
    let home = Home::new();
    home.session(1, &[user("the parser"), reply("is blue")]);
    assert!(home.look("parser blue").is_none());
    assert!(home.look("is blue").is_some());
}

#[test]
fn the_newest_matching_message_is_the_one_shown() {
    let home = Home::new();
    home.session(
        1,
        &[
            user("needle one"),
            reply("needle two"),
            user("needle three"),
            reply("no more"),
        ],
    );
    assert_eq!(line_of(home.look("needle")), "needle three");
    // Also inside one line: what is said after the tool call is newer than what is said before it.
    let both = json!({"type": "assistant", "message": {"content": [
        {"type": "text", "text": "needle before"},
        {"type": "tool_use", "name": "Bash", "input": {"command": "ls"}},
        {"type": "text", "text": "needle after"}
    ]}});
    home.session(1, &[both.to_string()]);
    assert_eq!(line_of(home.look("needle")), "needle after");
}

#[test]
fn a_word_past_two_thousand_characters_is_found() {
    let home = Home::new();
    home.session(1, &[reply(&format!("{} needle end", "word ".repeat(2000)))]);
    let m = home.look("needle").expect("a match");
    assert!(text(&m.line).ends_with("needle end"));
    assert_eq!(marked(&m.line), ["needle"]);
}

#[test]
fn quotes_backslashes_slashes_and_letters_outside_ascii_are_found_plain_and_escaped() {
    let said = "say \"hi\" at C:\\temp\\new or http://x.test for caf\u{e9} \u{1F600}ok & <b>";
    let escaped = r#"say \u0022hi\u0022 at C:\u005ctemp\u005cnew or http:\/\/x.test for caf\u00e9 \ud83d\uDE00ok \u0026 \u003cb\u003e"#;
    let typed = [
        "\"HI\"",
        "c:\\temp\\new",
        "http://x.test",
        "CAF\u{c9}",
        "caf\u{e9}",
        "\u{1F600}ok",
        "ok &",
        "<b>",
    ];
    for line in [user(said), raw(escaped)] {
        let home = Home::new();
        home.session(1, &[line]);
        for words in typed {
            let m = home.look(words).expect(words);
            assert_eq!(
                marked(&m.line).concat().to_lowercase(),
                words.to_lowercase().replace(' ', ""),
            );
        }
        // Typed characters are never a pattern.
        assert!(home.look("caf.").is_none());
        assert!(home.look("(hi|ok)").is_none());
    }
    // The other case of an escaped letter.
    let home = Home::new();
    home.session(1, &[raw(r"CAF\u00C9")]);
    assert_eq!(line_of(home.look("caf\u{e9}")), "CAF\u{c9}");
}

#[test]
fn tool_calls_tool_results_meta_lines_and_subagents_are_not_searched() {
    let home = Home::new();
    let with = |key: &str| {
        let mut v: Value = serde_json::from_str(&user("needle")).unwrap();
        v[key] = json!(true);
        v.to_string()
    };
    home.session(
        1,
        &[
            user("start"),
            json!({"type": "assistant", "message": {"content": [
                {"type": "thinking", "thinking": "needle"},
                {"type": "tool_use", "name": "needle", "input": {"command": "needle"}}
            ]}})
            .to_string(),
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t", "content": "needle"}
            ]}})
            .to_string(),
            with("isMeta"),
            with("isSidechain"),
            json!({"type": "system", "content": "needle"}).to_string(),
        ],
    );
    let slug = encode_cwd(CWD);
    let line = user("needle") + "\n";
    home.put(&format!("{slug}/{}/subagents/agent-ab.jsonl", id(1)), &line);
    home.put(&format!("{slug}/agent-ab.jsonl"), &line);
    assert!(home.look("needle").is_none());
    assert!(home.look("start").is_some());
}

#[test]
fn a_session_a_tool_started_is_left_out() {
    let home = Home::new();
    let sdk = user("needle").replace("\"cli\"", "\"sdk-py\"");
    assert!(sdk.contains("sdk-py"));
    home.session(1, &[sdk]);
    assert!(home.look("needle").is_none());
    home.session(1, &[user("needle")]);
    assert!(home.look("needle").is_some());
}

#[test]
fn a_line_cut_by_a_window_is_read_whole() {
    let home = Home::new();
    let file = home.session(
        1,
        &[
            raw("first n\u{e9}edle \u{5b57}\u{5b57}"),
            raw("middle"),
            String::new(),
            raw("last p\u{ee}n"),
        ],
    );
    let len = fs::metadata(file).unwrap().len() as usize;
    let found_in = home.only();
    for window in 1..=len + 1 {
        let caps = Caps {
            window,
            ..Caps::REAL
        };
        let look = |words: &str| {
            line_of(found(newest_match_with(
                &found_in,
                &query(words),
                &GO,
                &caps,
            )))
        };
        assert_eq!(look("n\u{e9}edle"), "first n\u{e9}edle \u{5b57}\u{5b57}");
        assert_eq!(look("middle"), "middle");
        assert_eq!(look("p\u{ee}n"), "last p\u{ee}n");
    }
}

#[test]
fn a_line_longer_than_the_cap_is_skipped_and_the_rest_is_read() {
    let home = Home::new();
    let long = |word: &str| raw(&format!("{word} {}", "x".repeat(600)));
    home.session(
        1,
        &[
            raw("needle old"),
            long("needle huge"),
            raw("between"),
            long("only here"),
        ],
    );
    for window in [1, 7, 64, 300, 1000, 100_000] {
        let caps = Caps {
            window,
            line: 400,
            ..Caps::REAL
        };
        let look = |words: &str| found(newest_match_with(&home.only(), &query(words), &GO, &caps));
        assert_eq!(line_of(look("needle")), "needle old", "{window}");
        assert_eq!(line_of(look("between")), "between", "{window}");
        assert!(look("only").is_none(), "{window}");
    }
}

#[test]
fn a_file_over_the_cap_is_searched_at_its_end_and_says_so() {
    let home = Home::new();
    let last = raw("the pin");
    home.session(1, &[raw("the needle"), raw("nothing"), last.clone()]);
    let caps = Caps {
        file: last.len() as u64 + 5,
        ..Caps::REAL
    };
    let look = |words: &str| newest_match_with(&home.only(), &query(words), &GO, &caps);
    assert_eq!(line_of(found(look("pin"))), "the pin");
    assert!(matches!(look("needle"), Outcome::Cut));
    // The whole file fits: nothing was left out.
    assert!(matches!(
        newest_match(&home.only(), &query("absent"), &GO),
        Outcome::Nothing
    ));
}

#[test]
fn a_last_line_still_being_written_is_ignored() {
    let home = Home::new();
    let slug = encode_cwd(CWD);
    let whole = user("needle whole");
    for rest in [&user("needle new")[..], &user("needle new")[..40]] {
        home.put(
            &format!("{slug}/{}.jsonl", id(1)),
            &format!("{whole}\n{rest}"),
        );
        assert_eq!(line_of(home.look("needle")), "needle whole");
    }
}

#[test]
fn a_title_alone_matches_and_custom_wins_over_ai() {
    let home = Home::new();
    let ai = |t: &str| json!({"type": "ai-title", "aiTitle": t}).to_string();
    let custom = |t: &str| json!({"type": "custom-title", "customTitle": t}).to_string();
    let hello = user("hello there");
    home.session(1, &[hello.clone(), ai("Old name"), ai("Parser work")]);
    let m = home.look("parser").expect("the title holds it");
    assert_eq!(text(&m.title), "Parser work");
    assert_eq!(marked(&m.title), ["Parser"]);
    assert_eq!(text(&m.line), "hello there");
    assert!(home.look("old").is_none());

    home.session(
        1,
        &[hello.clone(), custom("Mine"), custom("My name"), ai("Its")],
    );
    assert_eq!(text(&home.look("hello").unwrap().title), "My name");
    assert!(home.look("its").is_none());

    // No title: the first message a person typed, not a command of Claude Code.
    home.session(
        1,
        &[
            user("<command-name>/clear</command-name>"),
            hello,
            reply("needle"),
        ],
    );
    let m = home.look("needle").unwrap();
    assert_eq!(text(&m.title), "hello there");
    assert_eq!(text(&m.line), "needle");
}

#[test]
fn the_folder_is_the_cwd_that_names_the_project_folder_else_unknown() {
    let home = Home::new();
    let at = |cwd: &str| user("needle").replace(CWD, cwd);
    home.session(1, &[at("/work/other"), at(CWD), at("/work/later")]);
    let m = home.look("needle").unwrap();
    assert_eq!(m.folder.as_deref(), Some(CWD));
    assert_eq!(m.folder_shown, CWD);

    home.session(1, &[at("/work/other")]);
    let m = home.look("needle").unwrap();
    assert_eq!(m.folder, None);
    assert_eq!(m.folder_shown, "");

    // The folder to open is kept as it is; the one to draw is clean.
    let hidden = "/work\u{202e}alpha";
    assert_eq!(encode_cwd(hidden), encode_cwd(CWD));
    home.session(1, &[at(hidden)]);
    let m = home.look("needle").unwrap();
    assert_eq!(m.folder.as_deref(), Some(hidden));
    assert_eq!(m.folder_shown, "/workalpha");
}

/// A message with a pasted image makes the first line longer than the part of the file that is read for the folder.
#[test]
fn a_long_first_line_keeps_its_message_and_its_folder() {
    let home = Home::new();
    let image = "A".repeat(HEAD as usize + 1);
    let long = json!({"type": "user", "entrypoint": "cli", "cwd": CWD, "message": {"role": "user", "content": [
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": image}},
        {"type": "text", "text": "look at this"}
    ]}});
    home.session(1, &[long.to_string(), reply("a needle")]);
    let m = home.look("needle").expect("a match");
    assert_eq!(m.folder.as_deref(), Some(CWD));
    assert_eq!(text(&m.title), "look at this");
}

#[test]
fn a_folder_named_only_after_a_long_first_line_is_found() {
    let home = Home::new();
    // The second one is over the cap of a line: it is passed over, and so is its rest.
    for size in [HEAD as usize + 1, LINE_MAX + 1] {
        let long = raw(&"x".repeat(size));
        home.session(1, &[long, user("hello"), reply("a needle")]);
        let m = home.look("needle").expect("a match");
        assert_eq!(m.folder.as_deref(), Some(CWD), "{size}");
    }
    // The person's first message is the one after a line that is not read.
    assert_eq!(text(&home.look("needle").unwrap().title), "hello");
}

#[cfg(windows)]
#[test]
fn the_folder_is_known_in_any_case_on_windows() {
    let home = Home::new();
    let name = format!("{}/{}.jsonl", encode_cwd(CWD).to_uppercase(), id(1));
    home.put(&name, &(user("needle") + "\n"));
    assert_eq!(home.look("needle").unwrap().folder.as_deref(), Some(CWD));
}

/// Writes when `file` last changed, `secs` after a fixed time.
fn changed(file: &Path, secs: u64) {
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
    let file = OpenOptions::new().write(true).open(file).unwrap();
    file.set_modified(time).unwrap();
}

#[test]
fn only_session_ids_in_project_folders_are_listed_newest_first() {
    let home = Home::new();
    let line = user("needle") + "\n";
    changed(&home.put(&format!("b/{}.jsonl", id(1)), &line), 10);
    changed(&home.put(&format!("a/{}.jsonl", id(2)), &line), 30);
    changed(&home.put(&format!("b/{}.jsonl", id(3)), &line), 20);
    home.put(&format!("{}.jsonl", id(4)), &line);
    home.put(&format!("a/deeper/{}.jsonl", id(5)), &line);
    home.put("a/notes.jsonl", &line);
    home.put(&format!("a/{}.json", id(6)), &line);
    home.put(&format!("a/{}.jsonl", id(0xabc).to_uppercase()), &line);
    fs::create_dir_all(home.projects().join(format!("a/{}.jsonl", id(7)))).unwrap();
    let all = transcripts(&home.stores(), &GO);
    let seen: Vec<(&str, &str)> = all
        .iter()
        .map(|f| (f.slug.as_str(), f.id.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("a", id(2).as_str()),
            ("b", id(3).as_str()),
            ("b", id(1).as_str())
        ]
    );
    assert!(all.iter().all(|f| f.len == line.len() as u64));
}

#[test]
fn a_store_reached_twice_is_read_once() {
    let (one, two) = (Home::new(), Home::new());
    one.session(1, &[user("needle")]);
    two.session(2, &[user("needle")]);
    let mut stores = one.stores();
    stores.push(Store {
        projects: one.0.path().join("projects").join("..").join("projects"),
        account: Some("a".into()),
        aside: false,
    });
    stores.push(Store {
        projects: one.0.path().join("not there"),
        account: None,
        aside: false,
    });
    stores.extend(two.stores());
    let mut seen: Vec<(usize, String)> = transcripts(&stores, &GO)
        .into_iter()
        .map(|f| (f.store, f.id))
        .collect();
    seen.sort();
    assert_eq!(seen, [(0, id(1)), (3, id(2))]);
}

/// The matches of a whole search in the order they came, and its end when it was not stopped: (cut, capped).
fn search(
    home: &Home,
    words: &str,
    stop: &AtomicBool,
    stop_at_first: bool,
) -> (Vec<Match>, Option<(bool, bool)>) {
    let hits = Mutex::new(Vec::new());
    let end = Mutex::new(None);
    run(&home.stores(), &query(words), stop, &|e| match e {
        Event::Hit(m) => {
            hits.lock().unwrap().push(*m);
            if stop_at_first {
                stop.store(true, Ordering::SeqCst);
            }
        }
        Event::Done { cut, capped } => *end.lock().unwrap() = Some((cut, capped)),
    });
    (hits.into_inner().unwrap(), end.into_inner().unwrap())
}

#[test]
fn a_stop_ends_the_search_before_the_next_window() {
    let home = Home::new();
    for n in 0..40 {
        home.session(n, &[user("needle")]);
    }
    let stopped = AtomicBool::new(true);
    let one = transcripts(&home.stores(), &GO).remove(0);
    assert!(matches!(
        newest_match(&one, &query("needle"), &stopped),
        Outcome::Stopped
    ));
    assert!(transcripts(&home.stores(), &stopped).is_empty());

    // Stopped by the first result: each thread ends with the file it has, and no end is reported.
    let stop = AtomicBool::new(false);
    let (hits, end) = search(&home, "needle", &stop, true);
    assert!((1..=THREADS_MAX).contains(&hits.len()), "{}", hits.len());
    assert_eq!(end, None);
}

#[test]
fn the_newest_hundred_are_kept_and_no_newer_one_is_lost() {
    let home = Home::new();
    let mut expected = Vec::new();
    for n in 0..160 {
        let holds = n % 5 != 0;
        let file = home.session(n, &[user(if holds { "needle" } else { "hay" })]);
        changed(&file, n as u64);
        if holds {
            expected.push(id(n));
        }
    }
    expected.reverse();
    expected.truncate(RESULTS_MAX);
    let (mut hits, end) = search(&home, "needle", &AtomicBool::new(false), false);
    assert!(hits.len() < RESULTS_MAX + THREADS_MAX, "{}", hits.len());
    hits.sort_by_key(|m| std::cmp::Reverse(m.found.modified));
    let newest: Vec<String> = hits
        .into_iter()
        .take(RESULTS_MAX)
        .map(|m| m.found.id)
        .collect();
    assert_eq!(newest, expected);
    assert_eq!(end, Some((false, true)));

    let (hits, end) = search(&home, "hay", &AtomicBool::new(false), false);
    assert_eq!(hits.len(), 32);
    assert_eq!(end, Some((false, false)));
}

#[test]
fn the_snippet_marks_the_words_and_holds_no_hidden_character() {
    let q = query("needle need");
    let parts = snippet("a\u{202E}b\u{7}\r\n\tthe  Needle\u{200B} and a need", &q);
    let part = |text: &str, hit: bool| Part {
        text: text.into(),
        hit,
    };
    assert_eq!(
        parts,
        [
            part("ab the ", false),
            part("Needle", true),
            part(" and a ", false),
            part("need", true),
        ]
    );
    // A long text begins with a whole word near the first hit and is cut, both with dots.
    let long = format!("{}needle {}", "before ".repeat(50), "after ".repeat(50));
    let parts = snippet(&long, &q);
    let shown = text(&parts);
    assert!(shown.starts_with("...before "), "{shown}");
    assert!(shown.ends_with("..."), "{shown}");
    assert_eq!(shown.chars().count(), SNIPPET_MAX);
    assert_eq!(marked(&parts), ["needle"]);
    assert!(parts[0].text.chars().count() <= 27);
    // A word longer than the line is marked as far as it is shown; letters of three bytes are never cut apart.
    let word = "\u{5b57}".repeat(190);
    let parts = snippet(&format!("so {word}"), &query(&word));
    assert_eq!(text(&parts).chars().count(), SNIPPET_MAX);
    assert_eq!(parts[0], part("so ", false));
    assert!(parts[1].hit);
    // The same text in a transcript.
    let home = Home::new();
    home.session(1, &[user("x\u{202E}y needle\u{200B}s")]);
    let m = home.look("needle").unwrap();
    assert_eq!(text(&m.line), "xy needles");
    assert_eq!(text(&m.title), "xy needles");
}

/// What a list gives, newest first, and its end: (cut, capped).
fn listed(home: &Home, want: Want) -> (Vec<Match>, Option<(bool, bool)>) {
    let hits = Mutex::new(Vec::new());
    let end = Mutex::new(None);
    list(&home.stores(), &want, &GO, &|e| match e {
        Event::Hit(m) => hits.lock().unwrap().push(*m),
        Event::Done { cut, capped } => *end.lock().unwrap() = Some((cut, capped)),
    });
    let mut hits = hits.into_inner().unwrap();
    hits.sort_by_key(|m| std::cmp::Reverse(m.found.modified));
    (hits, end.into_inner().unwrap())
}

const NEWEST: Want = Want {
    query: None,
    folder: None,
    limit: RESULTS_MAX,
};

/// A line of a session in `cwd` on `branch`.
fn on_branch(cwd: &str, branch: &str, said: &str) -> String {
    json!({"type": "user", "entrypoint": "cli", "cwd": cwd, "gitBranch": branch,
        "message": {"role": "user", "content": said}})
    .to_string()
}

#[test]
fn a_list_without_words_shows_the_last_message_the_title_and_the_branch() {
    let home = Home::new();
    let first = home.session(
        1,
        &[
            on_branch(CWD, "main", "fix the parser"),
            json!({"type": "ai-title", "aiTitle": "Parser work"}).to_string(),
            on_branch(CWD, "fix/parser", "and the\nlexer"),
            reply("Both are done."),
            json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "name": "Bash", "input": {"command": "ls"}}]}})
            .to_string(),
            on_branch(CWD, "HEAD", "<command-name>/clear</command-name>"),
        ],
    );
    changed(&first, 10);
    changed(&home.session(2, &[user("only this")]), 20);
    // Nobody typed into it, a tool started it, and it is no session at all.
    home.session(3, &[json!({"type": "system", "content": "x"}).to_string()]);
    home.session(4, &[user("sdk").replace("\"cli\"", "\"sdk-py\"")]);
    let (all, end) = listed(&home, NEWEST);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].found.id, id(2));
    assert_eq!(
        (text(&all[0].title), text(&all[0].line)),
        ("only this".into(), "only this".into())
    );
    assert_eq!(all[0].branch, None);
    assert_eq!(text(&all[1].title), "Parser work");
    assert_eq!(text(&all[1].line), "Both are done.");
    assert!(marked(&all[1].line).is_empty());
    assert_eq!(all[1].folder.as_deref(), Some(CWD));
    assert_eq!(all[1].branch, None, "a checkout with no branch");
    assert_eq!(end, Some((false, false)));
}

#[test]
fn the_branch_is_the_last_one_named() {
    let home = Home::new();
    home.session(
        1,
        &[
            on_branch(CWD, "main", "needle"),
            on_branch(CWD, "fix/\u{202e}parser", "then"),
            reply("ok"),
        ],
    );
    assert_eq!(
        home.look("needle").unwrap().branch.as_deref(),
        Some("fix/parser")
    );
    assert_eq!(
        listed(&home, NEWEST).0[0].branch.as_deref(),
        Some("fix/parser")
    );
}

#[test]
fn a_last_message_before_a_long_end_is_found() {
    let home = Home::new();
    let long = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "t", "content": "x".repeat(700 * 1024)}]}});
    home.session(
        1,
        &[user("first"), reply("the last words"), long.to_string()],
    );
    assert_eq!(text(&listed(&home, NEWEST).0[0].line), "the last words");
}

/// `/work/a-b` and `/work/a/b` share one project folder.
#[test]
fn a_list_of_a_folder_holds_no_other_folders_sessions() {
    let home = Home::new();
    let (dash, slash) = ("/work/a-b", "/work/a/b");
    assert_eq!(encode_cwd(dash), encode_cwd(slash));
    for (n, cwd) in [(1, dash), (2, slash), (3, CWD)] {
        let line = on_branch(cwd, "main", "needle") + "\n";
        home.put(&format!("{}/{}.jsonl", encode_cwd(cwd), id(n)), &line);
    }
    let ids = |want: Want| -> Vec<String> {
        listed(&home, want)
            .0
            .into_iter()
            .map(|m| m.found.id)
            .collect()
    };
    let of = |folder| Want {
        folder: Some(Of {
            folder,
            inside: false,
        }),
        ..NEWEST
    };
    assert_eq!(ids(of(dash)), [id(1)]);
    assert_eq!(ids(of("/work/a/b/")), [id(2)]);
    assert!(ids(of("/work")).is_empty());
    let q = query("needle");
    let want = Want {
        query: Some(&q),
        ..of(slash)
    };
    assert_eq!(ids(want), [id(2)]);
}

/// `/work/a-b` starts as `/work/a` does and is not inside it.
#[test]
fn a_list_of_the_folders_inside_holds_neither_the_folder_nor_its_neighbours() {
    let home = Home::new();
    let folders = [
        "/work/a",
        "/work/a/b",
        "/work/a/b/deep one",
        "/work/a-b",
        "/work/ab",
        "/work",
    ];
    for (n, cwd) in folders.iter().enumerate() {
        let line = on_branch(cwd, "main", "needle") + "\n";
        home.put(&format!("{}/{}.jsonl", encode_cwd(cwd), id(n)), &line);
    }
    let inside = |folder| -> Vec<String> {
        let of = Of {
            folder,
            inside: true,
        };
        let want = Want {
            folder: Some(of),
            ..NEWEST
        };
        let mut ids: Vec<String> = (listed(&home, want).0.into_iter())
            .map(|m| m.found.id)
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(inside("/work/a"), [id(1), id(2)]);
    assert_eq!(inside("/work/a/"), [id(1), id(2)]);
    assert_eq!(inside("/work/a/b"), [id(2)]);
    assert!(inside("/work/a/b/deep one").is_empty());
    assert_eq!(inside("/").len(), folders.len());
}

#[test]
fn a_list_ends_at_its_limit_and_says_there_is_more() {
    let home = Home::new();
    for n in 0..40 {
        changed(&home.session(n, &[user("hi")]), n as u64);
    }
    let (some, end) = listed(&home, Want { limit: 3, ..NEWEST });
    assert!((3..3 + THREADS_MAX).contains(&some.len()), "{}", some.len());
    let newest: Vec<String> = some.iter().take(3).map(|m| m.found.id.clone()).collect();
    assert_eq!(newest, [id(39), id(38), id(37)]);
    assert_eq!(end, Some((false, true)));
}
