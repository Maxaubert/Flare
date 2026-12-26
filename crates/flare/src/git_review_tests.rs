//! Tests of the Changes view's git reader: no real git but in the one ignored test.

use super::*;
use std::sync::Mutex;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const MAIN: &str = "1111111111111111111111111111111111111111";
const BASE: &str = "2222222222222222222222222222222222222222";
const ZERO: &str = "0000000000000000000000000000000000000000";

/// Answers each git command from a table and keeps what it was asked.
#[derive(Default)]
struct Fake {
    answers: Vec<(&'static str, BytesOut)>,
    calls: Mutex<Vec<Vec<String>>>,
}

fn done(out: impl AsRef<[u8]>) -> BytesOut {
    BytesOut::Done {
        out: out.as_ref().to_vec(),
        cut: false,
    }
}

/// The command in a call; the list's diff is "list", the one of the index "cached", a file's is "diff".
fn verb(args: &[String]) -> &'static str {
    if args.iter().any(|a| a == "--cached") {
        return "cached";
    }
    if args.iter().any(|a| a == "--raw") {
        return "list";
    }
    ["config", "status", "for-each-ref", "merge-base", "diff"]
        .into_iter()
        .find(|v| args.iter().any(|a| a == v))
        .expect("a git command")
}

impl Fake {
    /// A git with no filters and hooks that answers `status` and the list's diff, and what `more` says.
    fn new(status: &str, diff: &str, more: Vec<(&'static str, BytesOut)>) -> Self {
        let mut answers = more;
        answers.extend([
            ("config", BytesOut::Nothing),
            ("status", done(status)),
            ("list", done(diff)),
            ("for-each-ref", done(format!("refs/heads/main\0{MAIN}\n"))),
            ("merge-base", done(format!("{BASE}\n"))),
        ]);
        Self {
            answers,
            calls: Mutex::default(),
        }
    }

    fn verbs(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().iter().map(|c| verb(c)).collect()
    }

    fn call(&self, want: &str) -> Vec<String> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .find(|c| verb(c) == want)
            .cloned()
            .expect("the call was made")
    }
}

impl Runner for Fake {
    fn run(
        &self,
        _: &str,
        _: &[String],
        _: Option<&Path>,
        _: Duration,
    ) -> crate::git_watch::RunOut {
        panic!("the review reads bytes");
    }

    fn run_bytes(
        &self,
        prog: &str,
        args: &[String],
        cwd: Option<&Path>,
        timeout: Duration,
        _: usize,
    ) -> BytesOut {
        assert_eq!(prog, "git");
        assert!(cwd.is_some_and(|d| d.join(".git").is_dir()), "{cwd:?}");
        assert!(timeout <= CALL_TIMEOUT);
        self.calls.lock().unwrap().push(args.to_vec());
        let v = verb(args);
        self.answers
            .iter()
            .find(|(k, _)| *k == v)
            .map(|(_, a)| a.clone())
            .expect("an answer")
    }
}

/// A folder that is a repo to `find_repo`.
fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join(".git")).unwrap();
    std::fs::write(t.path().join(".git/HEAD"), "ref: refs/heads/x\n").unwrap();
    t
}

/// The end of a read that starts now.
fn soon() -> Instant {
    Instant::now() + READ_TIMEOUT
}

fn list(fake: &Fake, t: &tempfile::TempDir, source: GitSource) -> Result<GitList, Reason> {
    read_list(fake, t.path().to_str().unwrap(), source, soon())
}

/// A status answer: the head, then these records.
fn status(records: &[&str]) -> String {
    let mut s = format!("# branch.oid {HEAD}\0# branch.head x\0");
    for r in records {
        s.push_str(r);
        s.push('\0');
    }
    s
}

/// A tracked file's status record.
fn one(letters: &str, path: &str) -> String {
    format!("1 {letters} N... 100644 100644 100644 {HEAD} {HEAD} {path}")
}

/// The list's diff for files given as (letter, added, removed, path).
fn diff(files: &[(&str, &str, &str, &str)]) -> String {
    let raw = files
        .iter()
        .map(|(l, _, _, p)| format!(":100644 100644 {HEAD} {ZERO} {l}\0{p}\0"));
    let counts = files.iter().map(|(_, a, r, p)| format!("{a}\t{r}\t{p}\0"));
    raw.chain(counts).collect()
}

fn texts(d: &FileDiff) -> Vec<&str> {
    d.rows.iter().map(|r| r.text.as_str()).collect()
}

fn content(d: &FileDiff) -> Vec<(RowKind, u32, u32, &str)> {
    d.rows
        .iter()
        .map(|r| (r.kind, r.old_no, r.new_no, r.text.as_str()))
        .collect()
}

#[test]
fn status_keeps_any_byte_of_a_path_and_drops_half_a_record() {
    let mut bytes = status(&[&one(".M", "a b\nc.txt"), "! ignored"]).into_bytes();
    bytes.extend(b"? n\xFF.txt\0");
    bytes.extend(b"2 R. N... 100644 100644 100644 x y R100 to.txt\0from.txt\0");
    bytes.extend(b"u UU N... 1 2 3 4 a b c both.txt\0");
    let whole = parse_status(&bytes);
    assert_eq!(whole.oid.as_deref(), Some(HEAD));
    let tracked: [(&[u8], State); 3] = [
        (b"a b\nc.txt", State::NotStaged),
        (b"to.txt", State::Staged),
        (b"both.txt", State::Conflict),
    ];
    assert_eq!(whole.tracked, tracked);
    assert_eq!(whole.new, [b"n\xFF.txt"]);
    // Cut inside the last record: it is not read as a shorter name.
    let cut = parse_status(&bytes[..bytes.len() - 4]);
    assert_eq!(cut.tracked, tracked[..2]);
    assert_eq!(parse_status(b""), Status::default());
}

#[test]
fn the_two_letters_make_one_word() {
    for (letters, word) in [
        ("M.", "staged"),
        (".M", "not staged"),
        ("MM", "partly staged"),
        ("A.", "new"),
        ("AM", "new"),
        (".D", "deleted"),
        ("D.", "deleted"),
        ("MD", "deleted"),
        ("T.", "staged"),
    ] {
        let l = letters.as_bytes();
        assert_eq!(state_of(l[0], l[1]).word(), word, "{letters}");
    }
}

#[test]
fn raw_and_counts_are_read_together_and_a_cut_loses_only_counts() {
    let text = diff(&[
        ("M", "2", "1", ":a\tb"),
        ("D", "0", "7", "gone"),
        ("M", "-", "-", "bin"),
    ]);
    let got = parse_raw_numstat(text.as_bytes());
    let c = got[":a\tb".as_bytes()];
    assert_eq!((c.letter, c.added, c.removed), (b'M', Some(2), Some(1)));
    let c = got["gone".as_bytes()];
    assert_eq!((c.letter, c.added, c.removed), (b'D', Some(0), Some(7)));
    let c = got["bin".as_bytes()];
    assert_eq!((c.added, c.removed, c.binary), (None, None, true));
    // Cut in the middle of the counts of `gone`.
    let at = text.rfind("gone").unwrap();
    let got = parse_raw_numstat(&text.as_bytes()[..at]);
    assert_eq!(got.len(), 3);
    assert_eq!(got["gone".as_bytes()].added, None);
}

#[test]
fn the_default_branch_is_picked_by_flares_order_not_gits() {
    let all = format!(
        "refs/heads/main\0{MAIN}\nrefs/heads/master\0{ZERO}\nrefs/remotes/origin/HEAD\0{HEAD}\nrefs/remotes/origin/main\0{BASE}\n"
    );
    assert_eq!(pick_default(all.as_bytes()).as_deref(), Some(HEAD));
    let local = format!("refs/heads/main\0{MAIN}\nrefs/heads/master\0{ZERO}\n");
    assert_eq!(pick_default(local.as_bytes()).as_deref(), Some(MAIN));
    let odd = format!("refs/heads/main/x\0{MAIN}\nrefs/heads/main\0--output=x\n");
    assert_eq!(pick_default(odd.as_bytes()), None);
}

#[test]
fn only_a_whole_commit_id_and_a_path_inside_are_taken() {
    assert!(valid_oid(HEAD) && valid_oid(&"a".repeat(64)));
    for bad in [
        "",
        "HEAD",
        "--output=x",
        &HEAD[1..],
        "g".repeat(40).as_str(),
    ] {
        assert!(!valid_oid(bad), "{bad}");
    }
    assert!(safe_rel("a/b c/d.txt") && safe_rel(".gitignore") && safe_rel("a..b"));
    for bad in ["", "/etc/x", "../x", "a/../../x", "a//b", "./a", "a/"] {
        assert!(!safe_rel(bad), "{bad}");
    }
    #[cfg(windows)]
    for bad in ["C:/x", "a\\..\\..\\x", "a/.. /x", "x:stream"] {
        assert!(!safe_rel(bad), "{bad}");
    }
}

#[test]
fn the_list_not_committed_has_words_counts_and_new_files() {
    let t = repo();
    std::fs::write(t.path().join("n.txt"), "1\n2\n3").unwrap();
    std::fs::write(t.path().join("back.txt"), "here\n").unwrap();
    let st = status(&[
        &one("M.", "b.txt"),
        &one("D.", "back.txt"),
        &one("MM", "same.txt"),
        &one(".M", "pic.png"),
        "? back.txt",
        "? n.txt",
        "? inner/",
    ]);
    let df = diff(&[
        ("M", "12", "3", "b.txt"),
        ("D", "0", "9", "back.txt"),
        ("M", "-", "-", "pic.png"),
    ]);
    let fake = Fake::new(&st, &df, vec![]);
    let l = list(&fake, &t, GitSource::Uncommitted).unwrap();
    let rows: Vec<_> = l
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.state.word(), f.added, f.removed, f.skip))
        .collect();
    assert_eq!(
        rows,
        [
            ("b.txt", "staged", Some(12), Some(3), None),
            // Taken out of git but still there: once, as new.
            ("back.txt", "new", Some(1), Some(0), None),
            ("inner/", "new", None, None, Some(Skip::Folder)),
            ("n.txt", "new", Some(3), Some(0), None),
            ("pic.png", "not staged", None, None, Some(Skip::Binary)),
            ("same.txt", "partly staged", None, None, None),
        ]
    );
    assert_eq!((l.total, l.cut), (6, false));
    assert_eq!(l.base.as_deref(), Some(HEAD));
    assert_eq!(fake.verbs(), ["config", "status", "list"]);
}

#[test]
fn this_branch_compares_with_the_merge_base_and_never_fetches() {
    let t = repo();
    std::fs::write(t.path().join("n.txt"), "1\n").unwrap();
    let st = status(&[&one("M.", "only-staged.txt"), "? n.txt"]);
    let df = diff(&[("A", "4", "0", "added.rs"), ("M", "1", "1", "b.txt")]);
    let fake = Fake::new(&st, &df, vec![]);
    let l = list(&fake, &t, GitSource::Branch).unwrap();
    let rows: Vec<_> = l
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.state.word()))
        .collect();
    assert_eq!(rows, [("added.rs", "new"), ("b.txt", ""), ("n.txt", "new")]);
    assert_eq!(l.base.as_deref(), Some(BASE));
    assert_eq!(
        fake.verbs(),
        ["config", "status", "for-each-ref", "merge-base", "list"]
    );
    assert!(
        fake.call("merge-base")
            .ends_with(&[MAIN.into(), HEAD.into()])
    );
    assert!(fake.call("list").ends_with(&[BASE.into(), "--".into()]));
}

/// A diff that may not write the index also names each file whose time alone is new.
#[test]
fn a_file_with_only_a_new_time_is_not_listed() {
    let t = repo();
    let raw = |letter: &str, path: &str| format!(":100644 100644 {HEAD} {ZERO} {letter}\0{path}\0");
    let df = [
        raw("M", "bin-same"),
        raw("M", "bin-real"),
        raw("M", "edited"),
        raw("M", "mode"),
        raw("M", "same"),
        "-\t-\tbin-same\0-\t-\tbin-real\0".to_string(),
        "1\t0\tedited\0".to_string(),
        "0\t0\tmode\0".to_string(),
    ]
    .concat();
    let names = |fake: &Fake, source| -> Vec<String> {
        let l = list(fake, &t, source).unwrap();
        l.files.into_iter().map(|f| f.path).collect()
    };
    let index = || ("cached", done(raw("M", "bin-real")));

    // Against the last commit git's status is the authority.
    let st = status(&[&one(".M", "edited"), &one(".M", "bin-real")]);
    let fake = Fake::new(&st, &df, vec![]);
    assert_eq!(names(&fake, GitSource::Uncommitted), ["bin-real", "edited"]);
    // All of it is committed: the counts tell, and the index for a binary file.
    let fake = Fake::new(&status(&[]), &df, vec![index()]);
    assert_eq!(
        names(&fake, GitSource::Branch),
        ["bin-real", "edited", "mode"]
    );
    let call = fake.call("cached");
    assert!(call.ends_with(&[BASE.into(), "--".into()]), "{call:?}");
    // One that status names is changed, whatever the counts say.
    let fake = Fake::new(&status(&[&one(".M", "same")]), &df, vec![index()]);
    assert!(names(&fake, GitSource::Branch).contains(&"same".to_string()));

    // An answer that is not whole drops nothing.
    let all = ["bin-real", "bin-same", "edited", "mode", "same"];
    let cut = BytesOut::Done {
        out: df.clone().into_bytes(),
        cut: true,
    };
    for source in [GitSource::Uncommitted, GitSource::Branch] {
        let fake = Fake::new(&status(&[]), "", vec![("list", cut.clone())]);
        assert_eq!(names(&fake, source), all);
    }
    let failed = ("cached", BytesOut::Failed("bad".into()));
    let fake = Fake::new(&status(&[]), &df, vec![failed]);
    assert_eq!(names(&fake, GitSource::Branch), all[..4]);
}

#[test]
fn a_repo_with_no_commit_lists_every_file_as_new() {
    let t = repo();
    std::fs::write(t.path().join("a.txt"), "1\n2\n").unwrap();
    let st = format!(
        "# branch.oid (initial)\0# branch.head main\0{}\0",
        one("A.", "a.txt")
    );
    for source in [GitSource::Uncommitted, GitSource::Branch] {
        let fake = Fake::new(&st, "", vec![]);
        let l = list(&fake, &t, source).unwrap();
        assert_eq!(l.files.len(), 1);
        assert_eq!((l.files[0].state, l.files[0].added), (State::New, Some(2)));
        assert_eq!(l.base, None);
        assert_eq!(fake.verbs(), ["config", "status"]);
        assert_eq!(
            texts(&read_file(&fake, &l, "a.txt", soon())),
            ["Lines 1 to 2", "1", "2"]
        );
    }
}

#[test]
fn every_way_to_fail_has_its_reason() {
    let t = repo();
    let ok = status(&[]);
    let failed = |s: &str| BytesOut::Failed(s.to_string());
    let cases = [
        ("config", BytesOut::Missing, Reason::NoGit),
        ("config", failed("unknown option"), Reason::Failed),
        ("config", failed(""), Reason::Failed),
        ("config", BytesOut::TimedOut, Reason::Slow),
        ("status", BytesOut::TimedOut, Reason::Slow),
        ("status", failed("dubious ownership"), Reason::Failed),
        ("status", done(""), Reason::Failed),
        ("status", done("# branch.oid --output=x\0"), Reason::Failed),
        ("for-each-ref", done(""), Reason::NoMain),
        ("merge-base", BytesOut::Nothing, Reason::NoShared),
        ("merge-base", failed(""), Reason::Failed),
        ("status", BytesOut::Nothing, Reason::Failed),
        ("merge-base", done("-x\n"), Reason::Failed),
        ("list", failed("bad"), Reason::Failed),
    ];
    for (verb, answer, want) in cases {
        let fake = Fake::new(&ok, "", vec![(verb, answer)]);
        let got = list(&fake, &t, GitSource::Branch);
        assert_eq!(got.unwrap_err(), want, "{verb}");
        assert!(!want.words().is_empty());
    }
    let fake = Fake::new(&ok, "", vec![]);
    let ask = |folder: &str| read_list(&fake, folder, GitSource::Uncommitted, soon()).unwrap_err();
    assert_eq!(ask(""), Reason::NotRepo);
    assert_eq!(ask("//server/share/x"), Reason::Network);
    // A folder in a repo that has no HEAD is in none, whatever the temp folder sits in.
    std::fs::remove_file(t.path().join(".git/HEAD")).unwrap();
    assert_eq!(ask(t.path().to_str().unwrap()), Reason::NotRepo);
    assert!(fake.verbs().is_empty(), "no git ran");
}

/// A config that could not be read may name a filter: no other git runs, for the list and for a file.
#[test]
fn a_config_read_that_fails_without_a_word_stops_the_read() {
    let t = repo();
    let st = status(&[&one(".M", "a")]);
    let df = diff(&[("M", "1", "1", "a")]);
    let good = Fake::new(&st, &df, vec![("diff", done(""))]);
    let l = list(&good, &t, GitSource::Uncommitted).unwrap();
    assert_eq!(good.verbs(), ["config", "status", "list"]);

    let silent = ("config", BytesOut::Failed(String::new()));
    let fake = Fake::new(&st, &df, vec![silent]);
    let got = list(&fake, &t, GitSource::Uncommitted);
    assert_eq!(got.unwrap_err(), Reason::Failed);
    let diff = read_file(&fake, &l, "a", soon());
    assert_eq!(texts(&diff), [Reason::Failed.words()]);
    assert_eq!(fake.verbs(), ["config", "config"]);
}

#[test]
fn every_call_has_the_safety_options_and_a_path_is_never_an_option() {
    let t = repo();
    let names = ["--output=x", ":(top)x"];
    let recs: Vec<String> = names.iter().map(|n| one(".M", n)).collect();
    let recs: Vec<&str> = recs.iter().map(String::as_str).collect();
    let df = diff(&names.map(|n| ("M", "1", "1", n)));
    let filters = "system\0filter.lfs.clean\0global\0filter.mine.process\0local\0filter.a.b.clean\0local\0filter.a.b.process\0worktree\0filter.wt.smudge\0global\0hook.mine.command\0local\0hook.a.b.command\0local\0hook.a.b.event\0worktree\0hook.wt.event\0";
    let more = vec![("config", done(filters)), ("diff", done(""))];
    let fake = Fake::new(&status(&recs), &df, more);
    let l = list(&fake, &t, GitSource::Branch).unwrap();
    for name in names {
        fake.calls.lock().unwrap().retain(|c| verb(c) != "diff");
        assert_eq!(texts(&read_file(&fake, &l, name, soon())), [NO_LINES]);
        let call = fake.call("diff");
        assert!(
            call.ends_with(&[BASE.into(), "--".into(), name.into()]),
            "{call:?}"
        );
    }
    for call in fake.calls.lock().unwrap().iter() {
        let has = |opt: &str| call.iter().any(|a| a == opt);
        for opt in [
            "core.fsmonitor=false",
            "core.hooksPath=/dev/null",
            "core.bigFileThreshold=2m",
            "diff.autoRefreshIndex=false",
            "--no-optional-locks",
            "--literal-pathspecs",
            "--work-tree=.",
        ] {
            assert!(has(opt), "{opt} in {call:?}");
        }
        let v = verb(call);
        if v != "config" {
            for off in [
                "filter.a.b.clean=",
                "filter.a.b.smudge=",
                "filter.a.b.process=",
                "filter.a.b.required=false",
                "filter.wt.clean=",
                "hook.a.b.enabled=false",
                "hook.wt.enabled=false",
            ] {
                assert!(has(off), "{off} in {call:?}");
            }
            assert!(
                !call.iter().any(|a| a.contains("lfs") || a.contains("mine")),
                "the person's own filters and hooks stay: {call:?}"
            );
        }
        if v == "list" || v == "diff" {
            for opt in DIFF {
                assert!(has(opt), "{opt} in {call:?}");
            }
        }
    }
}

#[test]
fn a_filter_that_cannot_be_switched_off_is_refused() {
    let own = |s: &str| parse_own(s.as_bytes());
    let names = |s: &str| own(s).map(|o| o.filters);
    assert_eq!(names("local\0filter.x=y.clean\0"), Err(Reason::Filters));
    assert_eq!(names("global\0filter.x=y.clean\0"), Ok(vec![]));
    assert_eq!(names("local\0filter.clean\0"), Ok(vec![]));
    assert_eq!(names("local\0filter..clean\0"), Ok(vec![String::new()]));
    assert_eq!(
        parse_own(b"local\0filter.\xFF.clean\0"),
        Err(Reason::Filters)
    );
    // Hooks of the config go by the same rules.
    let hooks = |s: &str| own(s).map(|o| o.hooks);
    assert_eq!(hooks("local\0hook.x=y.command\0"), Err(Reason::Filters));
    assert_eq!(hooks("global\0hook.x=y.command\0"), Ok(vec![]));
    assert_eq!(hooks("local\0hook.jobs\0"), Ok(vec![]));
    let twice = "local\0hook.x.command\0local\0hook.x.event\0";
    assert_eq!(hooks(twice), Ok(vec!["x".to_string()]));
    let many: String = (0..=MAX_OWN)
        .map(|i| format!("local\0hook.h{i}.event\0"))
        .collect();
    assert_eq!(hooks(&many), Err(Reason::Filters));
    // The person's own lfs filter would run an extension that the repo names.
    for scope in ["local", "worktree"] {
        let key = format!("{scope}\0lfs.extension.x.clean\0");
        assert_eq!(own(&key), Err(Reason::Filters), "{scope}");
    }
    for scope in ["global", "system"] {
        let key = format!("{scope}\0lfs.extension.x.clean\0");
        assert_eq!(own(&key), Ok(Own::default()), "{scope}");
    }
    let many: String = (0..=MAX_OWN)
        .map(|i| format!("local\0filter.f{i}.clean\0"))
        .collect();
    assert_eq!(names(&many), Err(Reason::Filters));
    // The read stops there: no status, no diff.
    let t = repo();
    let more = vec![("config", done("local\0filter.x=y.clean\0"))];
    let fake = Fake::new(&status(&[]), "", more);
    let got = list(&fake, &t, GitSource::Uncommitted);
    assert_eq!(got, Err(Reason::Filters));
    assert_eq!(fake.verbs(), ["config"]);
}

#[test]
fn a_read_that_is_out_of_time_starts_no_git() {
    let t = repo();
    let fake = Fake::new("", "", vec![]);
    let git = Git {
        runner: &fake,
        top: t.path(),
        own: Own::default(),
        end: Instant::now(),
    };
    assert_eq!(git.ask(&["status"], 10), Err(Reason::Slow));
    assert!(fake.verbs().is_empty());
}

/// The list and the picked file share one end: a file whose list took all the time says so and asks git nothing.
#[test]
fn a_file_with_no_time_left_says_so_and_starts_no_git() {
    let t = repo();
    let st = status(&[&one(".M", "a.txt")]);
    let fake = Fake::new(&st, &diff(&[("M", "1", "1", "a.txt")]), vec![]);
    let l = list(&fake, &t, GitSource::Uncommitted).unwrap();
    fake.calls.lock().unwrap().clear();
    let d = read_file(&fake, &l, "a.txt", Instant::now());
    assert_eq!(texts(&d), [Reason::Slow.words()]);
    assert!(fake.verbs().is_empty());
}

#[test]
fn a_new_file_that_is_no_small_text_is_only_named() {
    let t = repo();
    let put = |name: &str, bytes: &[u8]| std::fs::write(t.path().join(name), bytes).unwrap();
    put("text", b"a\n");
    put("bin", b"a\0b");
    std::fs::create_dir(t.path().join("dir")).unwrap();
    let big = std::fs::File::create(t.path().join("big")).unwrap();
    big.set_len(FILE_MAX + 1).unwrap();
    let read = |rel: &str, mut left: u64| (read_new(t.path(), rel, &mut left), left);
    assert_eq!(read("text", 10), (NewFile::Text(b"a\n".to_vec()), 8));
    assert_eq!(read("text", 1), (NewFile::Later, 1));
    assert_eq!(read("bin", 10).0, NewFile::Skip(Skip::Binary));
    assert_eq!(read("big", u64::MAX).0, NewFile::Skip(Skip::Binary));
    assert_eq!(read("dir", 10).0, NewFile::Skip(Skip::NotAFile));
    assert_eq!(read("dir/", 10).0, NewFile::Skip(Skip::Folder));
    assert_eq!(read("none", 10).0, NewFile::Skip(Skip::Unread));
    assert_eq!(read("../x", 10).0, NewFile::Skip(Skip::Unread));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(t.path().join("text"), t.path().join("link")).unwrap();
        assert_eq!(read("link", 10).0, NewFile::Skip(Skip::NotAFile));
    }
}

#[test]
fn a_file_that_is_only_in_the_cloud_is_never_opened() {
    #[cfg(windows)]
    let (cloud, here) = (
        [0x1000, 0x4_0000, 0x40_0020],
        // Read only, archive, normal, a link, compressed, kept on this computer.
        [0x1, 0x20, 0x80, 0x400, 0x800, 0x8_0020],
    );
    #[cfg(not(windows))]
    let (cloud, here) = ([0x4000_0000, 0x4000_0020], [0, 0x2, 0x20, 0x8000]);
    assert!(cloud.into_iter().all(away));
    assert!(!here.into_iter().any(away));
}

#[test]
fn a_name_that_is_not_utf8_is_named_and_never_read() {
    let mut said = status(&[]).into_bytes();
    said.extend(b"? n\xFF.txt\0");
    let t = repo();
    let fake = Fake::new("", "", vec![("status", done(&said))]);
    let l = list(&fake, &t, GitSource::Uncommitted).unwrap();
    assert_eq!(l.files[0].path, "n\u{FFFD}.txt");
    assert_eq!(l.files[0].skip, Some(Skip::Name));
    let d = read_file(&fake, &l, "n\u{FFFD}.txt", soon());
    assert_eq!(texts(&d), [Skip::Name.words()]);
    assert_eq!(d.rows[0].kind, RowKind::Note);
    assert_eq!(texts(&read_file(&fake, &l, "other", soon())), [NOT_LISTED]);
}

#[test]
fn a_long_list_keeps_its_first_files_and_says_how_many_there_are() {
    let recs: Vec<String> = (0..MAX_FILES + 40)
        .map(|i| one(".M", &format!("f{i:05}")))
        .collect();
    let recs: Vec<&str> = recs.iter().map(String::as_str).collect();
    let t = repo();
    let cut = BytesOut::Done {
        out: Vec::new(),
        cut: true,
    };
    let fake = Fake::new(&status(&recs), "", vec![("list", cut)]);
    let l = list(&fake, &t, GitSource::Uncommitted).unwrap();
    assert_eq!((l.files.len(), l.total), (MAX_FILES, MAX_FILES + 40));
    assert!(l.cut);
    assert_eq!(l.files[0].path, "f00000");
}

#[test]
fn only_a_listed_path_inside_the_repo_has_a_file_on_disk() {
    let t = repo();
    let fake = Fake::new(&status(&["? a/b.txt", "? ../x.txt"]), "", Vec::new());
    let l = list(&fake, &t, GitSource::Uncommitted).unwrap();
    let want = t.path().join("a").join("b.txt");
    assert_eq!(
        l.real_path("a/b.txt").as_deref(),
        Some(want.to_string_lossy().as_ref())
    );
    assert_eq!(l.real_path("a/c.txt"), None, "not in the list");
    assert_eq!(l.real_path("../x.txt"), None, "outside");
}

#[test]
fn two_hunks_have_the_real_line_numbers() {
    let text = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -3,3 +3,3 @@ fn a() {\n a\n--- b\n+++ c\n d\n@@ -20,2 +20,3 @@\n\n+new\n e\n\\ No newline at end of file\ndiff --git a/x/y b/x/y\n--- /dev/null\n+++ b/x/y\n@@ -0,0 +1 @@\n+other\n";
    let d = parse_file_diff(text.as_bytes(), false);
    assert_eq!(
        content(&d),
        [
            (RowKind::Header, 0, 0, "Lines 3 to 5"),
            (RowKind::Context, 3, 3, "a"),
            // These look like headers and are lines of the file.
            (RowKind::Removed, 4, 0, "-- b"),
            (RowKind::Added, 0, 4, "++ c"),
            (RowKind::Context, 5, 5, "d"),
            (RowKind::Header, 0, 0, "Lines 20 to 22"),
            // An empty line with its space left out.
            (RowKind::Context, 20, 20, ""),
            (RowKind::Added, 0, 21, "new"),
            (RowKind::Context, 21, 22, "e"),
            (RowKind::Note, 0, 0, NO_NEWLINE),
        ],
        "the other file's section is not in it"
    );
    assert!(!d.truncated);
}

#[test]
fn a_file_that_became_a_link_shows_both_its_sections() {
    let text = "diff --git a/x b/x\ndeleted file mode 100644\n--- a/x\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\ndiff --git a/x b/x\nnew file mode 120000\n--- /dev/null\n+++ b/x\n@@ -0,0 +1 @@\n+to\n\\ No newline at end of file\n";
    let d = parse_file_diff(text.as_bytes(), false);
    assert_eq!(texts(&d), ["Line 1", "old", "Line 1", "to", NO_NEWLINE]);
}

#[test]
fn a_cr_is_dropped_only_when_every_line_has_one() {
    let head = "diff --git a/x b/x\n@@ -1,2 +1,2 @@\n";
    let all = format!("{head} a\r\n-b\r\n+c\n\\ No newline at end of file\n");
    let d = parse_file_diff(all.as_bytes(), false);
    assert_eq!(texts(&d), ["Lines 1 to 2", "a", "b", "c", NO_NEWLINE]);
    let mixed = format!("{head} a\n-b\n+b\r\n");
    let d = parse_file_diff(mixed.as_bytes(), false);
    assert_eq!(texts(&d), ["Lines 1 to 2", "a", "b", "b\r"]);
    assert_eq!(shown_text(&d.rows[3].text), "b\u{240D}");
    assert_eq!(texts(&new_rows(b"a\r\nb\r\n")), ["Lines 1 to 2", "a", "b"]);
}

#[test]
fn a_diff_with_no_lines_says_why() {
    let mode = "diff --git a/x b/x\nold mode 100644\nnew mode 100755\n";
    assert_eq!(texts(&parse_file_diff(mode.as_bytes(), false)), [NO_LINES]);
    let bin = "diff --git a/x b/x\nindex 1..2\nBinary files a/x and b/x differ\n";
    assert_eq!(
        texts(&parse_file_diff(bin.as_bytes(), false)),
        [Skip::Binary.words()]
    );
    assert_eq!(texts(&new_rows(b"")), [EMPTY_FILE]);
}

#[test]
fn a_cut_diff_drops_the_half_line_and_says_so() {
    let text = "diff --git a/x b/x\n@@ -0,0 +1,9 @@\n+one\n+two hal";
    let d = parse_file_diff(text.as_bytes(), true);
    assert_eq!(texts(&d), ["Lines 1 to 9", "one", DIFF_CUT]);
    // Lines are left on both sides here, so an empty row would pass for one of the file.
    let text = "diff --git a/x b/x\n@@ -1,9 +1,9 @@\n a\n b hal";
    let d = parse_file_diff(text.as_bytes(), true);
    assert_eq!(texts(&d), ["Lines 1 to 9", "a", DIFF_CUT]);
}

#[test]
fn rows_and_characters_have_a_cap() {
    let many = "x\n".repeat(MAX_ROWS + 500);
    let new = new_rows(many.as_bytes());
    let n = MAX_ROWS + 500;
    let text = format!(
        "diff --git a/x b/x\n@@ -0,0 +1,{n} @@\n{}",
        "+x\n".repeat(n)
    );
    let changed = parse_file_diff(text.as_bytes(), false);
    for d in [new, changed] {
        assert!(d.truncated);
        assert_eq!(d.rows.len(), MAX_ROWS + 1, "the cap and the closing note");
        assert_eq!(d.rows.last().unwrap().kind, RowKind::Note);
    }
    let wide = new_rows("w".repeat(LINE_CHARS * 3).as_bytes());
    assert_eq!(wide.rows[1].text.chars().count(), LINE_CHARS);
}

#[test]
fn hidden_characters_show_as_marks() {
    assert_eq!(
        shown_text("a\u{202E}b\u{200B}c\u{1B}[31m\u{9B}\u{7F}\td\u{2028}"),
        "a<U+202E>b<U+200B>c\u{241B}[31m<U+009B>\u{2421}    d<U+2028>"
    );
    for plain in [
        "let x = \"\u{e5}\u{1F600}\";",
        "",
        "y".repeat(LINE_CHARS).as_str(),
    ] {
        assert!(matches!(shown_text(plain), Cow::Borrowed(s) if s == plain));
    }
    // Marks make a line longer: it still fits, and no mark is cut in half.
    let long = shown_text(&"\u{202E}".repeat(LINE_CHARS)).into_owned();
    assert!(long.chars().count() <= LINE_CHARS);
    assert!(long.ends_with(">\u{2026}"), "{long}");
    let plain = shown_text(&"z".repeat(LINE_CHARS + 1)).into_owned();
    assert_eq!(plain.chars().count(), LINE_CHARS);
}

/// The real git in a repo whose own config names a program everywhere it can: none may start, the index must stay as it
/// is, and the list must still be right. The plain commands at the end prove that each trap works (but the one of git-lfs,
/// which is refused). Run by hand on a computer with a git that knows hooks in the config (seen with 2.55):
/// `cargo nextest run -p flare --run-ignored only -E 'test(a_hostile_repo_runs_nothing)'`.
#[test]
#[ignore]
fn a_hostile_repo_runs_nothing() {
    use std::process::Command;
    let t = tempfile::tempdir().unwrap();
    let (top, marks) = (t.path().join("repo"), t.path().join("marks"));
    std::fs::create_dir(&top).unwrap();
    std::fs::create_dir(&marks).unwrap();
    let shell_path = |p: &Path| p.to_str().unwrap().replace('\\', "/");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&top)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let put = |name: &str, text: &str| std::fs::write(top.join(name), text).unwrap();
    let marked = || {
        let mut v: Vec<String> = std::fs::read_dir(&marks)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    };
    git(&["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.name", "x"),
        ("user.email", "x@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&["config", k, v]);
    }
    put(
        ".gitattributes",
        "f.txt filter=evil\nt.txt diff=conv\nc.txt diff=cmd\n",
    );
    for name in ["f.txt", "t.txt", "c.txt", "e.txt"] {
        put(name, "one\n");
    }
    put("same.txt", "one\n");
    put("same.bin", "a\0b");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "one"]);

    let trap =
        |name: &str, then: &str| format!("echo x > '{}'; {then}", shell_path(&marks.join(name)));
    for (k, v) in [
        ("filter.evil.clean", trap("clean", "cat")),
        ("filter.evil.smudge", trap("smudge", "cat")),
        ("filter.evil.required", "true".to_string()),
        ("diff.conv.textconv", trap("textconv", "cat")),
        ("diff.cmd.command", trap("command", "true")),
        ("diff.external", trap("external", "true")),
        ("core.fsmonitor", trap("fsmonitor", "true")),
        ("hook.evil.command", trap("confighook", "true")),
        ("hook.evil.event", "post-index-change".to_string()),
        ("core.hooksPath", shell_path(&top.join(".git/hooks"))),
    ] {
        git(&["config", k, &v]);
    }
    let hook = top.join(".git/hooks/post-index-change");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{}\n", trap("hook", "true"))).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    for name in ["f.txt", "t.txt", "c.txt", "e.txt"] {
        put(name, "one\ntwo\n");
    }
    put("new.txt", "n\n");
    // The same content with another time: git's index is out of date for these two.
    let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
    for name in ["same.txt", "same.bin"] {
        let file = std::fs::File::options()
            .write(true)
            .open(top.join(name))
            .unwrap();
        file.set_modified(hour_ago).unwrap();
    }
    let index = || std::fs::read(top.join(".git/index")).unwrap();
    let before = index();
    assert_eq!(marked(), [""; 0], "setting the traps sprang one");

    let runner = crate::git_watch::ProcRunner;
    for source in [GitSource::Uncommitted, GitSource::Branch] {
        let l = read_list(&runner, top.to_str().unwrap(), source, soon()).unwrap();
        let rows: Vec<_> = l
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.added, f.removed))
            .collect();
        let one = Some(1);
        assert_eq!(
            rows,
            ["c.txt", "e.txt", "f.txt", "new.txt", "t.txt"].map(|p| (p, one, Some(0)))
        );
        for f in &l.files {
            let d = read_file(&runner, &l, &f.path, soon());
            let added = d.rows.iter().filter(|r| r.kind == RowKind::Added).count();
            assert_eq!(added, 1, "{}: {:?}", f.path, texts(&d));
        }
    }
    assert_eq!(marked(), [""; 0], "the reader ran a program of the repo");
    assert!(index() == before, "the reader wrote the index");

    git(&["config", "lfs.extension.evil.clean", &trap("lfs", "cat")]);
    let got = read_list(
        &runner,
        top.to_str().unwrap(),
        GitSource::Uncommitted,
        soon(),
    );
    assert_eq!(got, Err(Reason::Filters));
    assert_eq!(marked(), [""; 0], "an extension of git-lfs ran");
    git(&["config", "--remove-section", "lfs.extension.evil"]);

    // The same repo with plain git: every trap springs.
    let mut said = git(&["status"]);
    said += &git(&["diff"]);
    git(&["config", "--unset", "diff.external"]);
    said += &git(&["diff", "--", "t.txt"]);
    said += &git(&["add", "f.txt"]);
    std::fs::remove_file(top.join("f.txt")).unwrap();
    said += &git(&["checkout", "--", "f.txt"]);
    assert_eq!(
        marked(),
        [
            "clean",
            "command",
            "confighook",
            "external",
            "fsmonitor",
            "hook",
            "smudge",
            "textconv"
        ],
        "{said}"
    );
}
