//! News of a branch's pull request (owner, 2026-12-25, "Tell the agent about its pull request"): the pure part. The
//! second block a branch gets in the one GraphQL call of [`crate::git_marks::graphql_query`], its reader, and the
//! [`Ledger`] that says which failed checks, merge conflict and reviews were not told yet.
//!
//! No title, text, check name or login is asked for, and a review or comment is dropped while reading unless its author
//! has write access to the repository: a stranger's words can neither reach an agent nor start a message. Whatever is
//! missing or odd in an answer reads as not known, never as "nothing wrong" or "no pull request". No process, no file
//! and no network here: `git_watch` does the asking. Times are Unix seconds, and GitHub's own.

use std::collections::HashMap;
use std::num::NonZeroU32;

use serde_json::Value;

use crate::git_marks::PrKey;
use crate::usage_api::iso_unix;

/// How many open pull requests of a branch are looked at (a fork's branch of the same name takes a place too).
const FIRST: usize = 3;
/// A comment by the login `gh` uses counts only this long after the agent last worked: before that it is most likely the
/// agent's own.
pub const OWN_AFTER_S: i64 = 60;

/// What [`block`] asks of each pull request: one text for every branch, so many branches still fit a command line.
pub const FRAGMENT: &str = "fragment News on PullRequestConnection{nodes{number isCrossRepository isDraft headRefOid \
     mergeable commits(last:1){nodes{commit{statusCheckRollup{state}}}} \
     reviews(last:10){nodes{submittedAt state authorAssociation viewerDidAuthor}} \
     comments(last:10){nodes{createdAt authorAssociation viewerDidAuthor}}}}";

/// The news block of branch `i`, with the variables its mark block has. The query must end in [`FRAGMENT`].
pub fn block(i: usize) -> String {
    format!(
        "w{i}:repository(owner:$o{i},name:$r{i}){{pullRequests(headRefName:$b{i},states:OPEN,first:{FIRST},\
         orderBy:{{field:CREATED_AT,direction:DESC}}){{...News}}}}"
    )
}

/// What GitHub said of one branch: its open pull request, or that it has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub pr: Option<PrFacts>,
}

/// One open pull request from the branch itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrFacts {
    pub number: NonZeroU32,
    /// The commit it stands at, as hex digits.
    pub head: String,
    pub draft: bool,
    pub checks_failed: bool,
    /// Whether it has a merge conflict; `None` while GitHub still works that out.
    pub conflict: Option<bool>,
    /// Its last reviews and comments by people with write access.
    pub heard: Vec<Heard>,
}

/// A review or a comment: when, and whether the login that `gh` uses wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    pub at: i64,
    pub own: bool,
}

/// Reads the news blocks of `n` branches, in order. `None`: not known, which is not the same as no pull request.
pub fn parse(json: &str, n: usize) -> Vec<Option<Answer>> {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    (0..n)
        .map(|i| answer(&v["data"][format!("w{i}")]))
        .collect()
}

fn answer(block: &Value) -> Option<Answer> {
    let nodes = block["pullRequests"]["nodes"].as_array()?;
    for p in nodes {
        // Only a plain "no" makes it the branch's own; the newest one is first.
        if !p["isCrossRepository"].as_bool()? {
            return Some(Answer {
                pr: Some(facts(p)?),
            });
        }
    }
    // Full of forks: the branch's own one may stand behind them.
    (nodes.len() < FIRST).then_some(Answer { pr: None })
}

fn facts(p: &Value) -> Option<PrFacts> {
    let number = NonZeroU32::new(u32::try_from(p["number"].as_u64()?).ok()?)?;
    let head = p["headRefOid"].as_str()?;
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let conflict = match p["mergeable"].as_str()? {
        "CONFLICTING" => Some(true),
        "MERGEABLE" => Some(false),
        _ => None,
    };
    let rollup = &p["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"];
    let reviews = p["reviews"]["nodes"].as_array()?.iter().filter(|r| {
        matches!(
            r["state"].as_str(),
            Some("APPROVED" | "CHANGES_REQUESTED" | "COMMENTED")
        )
    });
    let comments = p["comments"]["nodes"].as_array()?.iter();
    Some(PrFacts {
        number,
        head: head.to_string(),
        draft: p["isDraft"].as_bool()?,
        checks_failed: matches!(rollup.as_str(), Some("FAILURE" | "ERROR")),
        conflict,
        heard: reviews
            .filter_map(|r| heard(r, "submittedAt"))
            .chain(comments.filter_map(|c| heard(c, "createdAt")))
            .collect(),
    })
}

/// A review or comment by someone with write access; `None` for anybody else, or with a field missing.
fn heard(v: &Value, time: &str) -> Option<Heard> {
    if !matches!(
        v["authorAssociation"].as_str(),
        Some("OWNER" | "MEMBER" | "COLLABORATOR")
    ) {
        return None;
    }
    Some(Heard {
        at: iso_unix(v[time].as_str()?)?,
        own: v["viewerDidAuthor"].as_bool()?,
    })
}

/// What is new on a pull request: at least one of the three is true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))] // the automatic messages of the same branch read it
pub struct News {
    pub number: NonZeroU32,
    pub checks: bool,
    pub conflict: bool,
    pub review: bool,
}

/// What was told of one pull request, each kind on its own.
#[derive(Clone, Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))] // the automatic messages of the same branch keep it
struct Told {
    /// The commit whose failed checks were told.
    checks: Option<String>,
    /// The commit whose conflict was told.
    conflict: Option<String>,
    /// The newest review or comment told.
    heard: i64,
    /// The commit of the baseline while GitHub had not said whether it has a conflict: the first word on it still
    /// belongs to the baseline.
    merge_open: Option<String>,
}

impl Told {
    /// Everything `pr` has now, as told.
    #[cfg_attr(not(test), allow(dead_code))] // as `Told`
    fn baseline(pr: &PrFacts) -> Self {
        let at_head = |on: bool| on.then(|| pr.head.clone());
        Self {
            checks: at_head(pr.checks_failed),
            conflict: at_head(pr.conflict == Some(true)),
            heard: newest(pr),
            merge_open: at_head(pr.conflict.is_none()),
        }
    }
}

/// The time of the newest review or comment; 0 with none.
#[cfg_attr(not(test), allow(dead_code))] // as `Told`
fn newest(pr: &PrFacts) -> i64 {
    pr.heard.iter().map(|h| h.at).max().unwrap_or(0)
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))] // as `Told`
struct Branch {
    /// The highest number seen: only a higher one was opened later.
    top: u32,
    prs: HashMap<NonZeroU32, Told>,
}

/// What was told of each branch's pull requests, so each event is told once. The first answer for a branch is where it
/// starts from and tells nothing; "no pull request" is such an answer too, so one opened later is followed from its
/// start. An answer that is not known is never handed in, so it changes nothing.
#[derive(Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))] // the automatic messages of the same branch keep it
pub struct Ledger {
    branches: HashMap<PrKey, Branch>,
}

#[cfg_attr(not(test), allow(dead_code))] // the automatic messages of the same branch call it
impl Ledger {
    /// Takes an answer of GitHub. Call it with each one, before [`Ledger::news`].
    pub fn see(&mut self, key: &PrKey, answer: &Answer) {
        let first = !self.branches.contains_key(key);
        let branch = self.branches.entry(key.clone()).or_default();
        let Some(pr) = &answer.pr else {
            return;
        };
        let later = !first && pr.number.get() > branch.top;
        branch.top = branch.top.max(pr.number.get());
        let told = branch.prs.entry(pr.number).or_insert_with(|| {
            if later {
                Told::default()
            } else {
                Told::baseline(pr)
            }
        });
        if told.merge_open.as_ref().is_some_and(|h| *h != pr.head) {
            told.merge_open = None;
        }
        if told.merge_open.is_some()
            && let Some(conflict) = pr.conflict
        {
            told.merge_open = None;
            if conflict {
                told.conflict = Some(pr.head.clone());
            }
        }
    }

    /// What of `pr` was not told yet; `None` for nothing, or for a pull request never seen. Changes nothing.
    /// `worked_until` is when the agent of the tab last stopped working.
    pub fn news(&self, key: &PrKey, pr: &PrFacts, worked_until: i64) -> Option<News> {
        let told = self.branches.get(key)?.prs.get(&pr.number)?;
        let head = Some(&pr.head);
        let own_from = worked_until.saturating_add(OWN_AFTER_S);
        let news = News {
            number: pr.number,
            // A draft's failed checks are no news, as they are no red mark.
            checks: pr.checks_failed && !pr.draft && told.checks.as_ref() != head,
            conflict: pr.conflict == Some(true) && told.conflict.as_ref() != head,
            review: pr
                .heard
                .iter()
                .any(|h| h.at > told.heard && (!h.own || h.at > own_from)),
        };
        (news.checks || news.conflict || news.review).then_some(news)
    }

    /// The news of `pr` was told: the same facts [`Ledger::news`] was asked with.
    pub fn told(&mut self, key: &PrKey, pr: &PrFacts) {
        let Some(told) = self
            .branches
            .get_mut(key)
            .and_then(|b| b.prs.get_mut(&pr.number))
        else {
            return;
        };
        if pr.checks_failed && !pr.draft {
            told.checks = Some(pr.head.clone());
        }
        if pr.conflict == Some(true) {
            told.conflict = Some(pr.head.clone());
        }
        told.heard = told.heard.max(newest(pr));
    }

    /// Forgets the branches no tab is on any more: one that comes back starts from its first answer again.
    pub fn keep(&mut self, used: impl Fn(&PrKey) -> bool) {
        self.branches.retain(|k, _| used(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_marks::{graphql_query, parse_graphql};

    /// Written by hand for made-up repositories, in the form GitHub answers; not a recording.
    const ANSWER: &str = include_str!("git_marks/news_answer.json");
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const HEAD2: &str = "89abcdef0123456789abcdef0123456789abcdef";

    fn key() -> PrKey {
        PrKey {
            owner: "owner".into(),
            repo: "repo".into(),
            branch: "feat/x".into(),
        }
    }

    /// A pull request with nothing wrong.
    fn pr(number: u32) -> PrFacts {
        PrFacts {
            number: NonZeroU32::new(number).unwrap(),
            head: HEAD.into(),
            draft: false,
            checks_failed: false,
            conflict: Some(false),
            heard: Vec::new(),
        }
    }

    fn open(pr: &PrFacts) -> Answer {
        Answer {
            pr: Some(pr.clone()),
        }
    }

    /// A ledger that started from `pr`.
    fn from(pr: &PrFacts) -> Ledger {
        let mut l = Ledger::default();
        l.see(&key(), &open(pr));
        l
    }

    /// Takes `pr` as GitHub's answer and says what is new: checks, conflict, review.
    fn next(l: &mut Ledger, pr: &PrFacts) -> Option<(bool, bool, bool)> {
        l.see(&key(), &open(pr));
        l.news(&key(), pr, 0)
            .map(|n| (n.checks, n.conflict, n.review))
    }

    /// The one block of an answer that holds `node`.
    fn read(node: &Value) -> Option<Answer> {
        let v = serde_json::json!({"data": {"w0": {"pullRequests": {"nodes": [node]}}}});
        parse(&v.to_string(), 1).remove(0)
    }

    fn node() -> Value {
        serde_json::json!({
            "number": 12, "isCrossRepository": false, "isDraft": false, "headRefOid": HEAD,
            "mergeable": "MERGEABLE", "commits": {"nodes": []},
            "reviews": {"nodes": []}, "comments": {"nodes": []}
        })
    }

    #[test]
    fn the_query_is_unchanged_without_news() {
        assert_eq!(
            graphql_query(&[key()], false).0,
            "query($o0:String!,$r0:String!,$b0:String!){p0:repository(owner:$o0,name:$r0){\
             pullRequests(headRefName:$b0,first:10,orderBy:{field:CREATED_AT,direction:DESC}){\
             nodes{number state isDraft isCrossRepository \
             commits(last:1){nodes{commit{statusCheckRollup{state}}}}}}}}"
        );
    }

    #[test]
    fn one_call_carries_the_marks_and_the_news() {
        let keys = [
            key(),
            PrKey {
                branch: "main".into(),
                ..key()
            },
        ];
        let (q, vars) = graphql_query(&keys, true);
        for part in ["p0:", "p1:", "w0:", "w1:"] {
            assert_eq!(q.matches(part).count(), 1, "{part} in {q}");
        }
        assert!(q.contains(
            "w1:repository(owner:$o1,name:$r1){pullRequests(headRefName:$b1,states:OPEN,first:3,"
        ));
        assert_eq!(q.matches("fragment News on").count(), 1);
        assert_eq!(q.matches('{').count(), q.matches('}').count());
        assert!(!q.contains('\n'));
        assert_eq!(vars, graphql_query(&keys, false).1);

        // Both readers take their own part of the one answer.
        assert_eq!(
            parse_graphql(ANSWER, 4).unwrap()[0]
                .as_ref()
                .map(|p| p.number),
            Some(386)
        );
        let news = parse(ANSWER, 4);
        let pr = news[0].as_ref().unwrap().pr.as_ref().unwrap();
        assert_eq!((pr.number.get(), pr.head.as_str()), (386, HEAD));
        assert_eq!(
            (pr.draft, pr.checks_failed, pr.conflict),
            (false, true, Some(true))
        );
        // The member's approval and the own comment; no stranger, nothing pending or dismissed.
        let ten = iso_unix("2026-12-25T10:00:00Z").unwrap();
        assert_eq!(
            pr.heard,
            [
                Heard {
                    at: ten,
                    own: false
                },
                Heard {
                    at: ten + 240,
                    own: true
                }
            ]
        );
        assert_eq!(news[2], Some(Answer { pr: None }));
        assert_eq!(news[3], None, "a repo not found is not known");
        assert_eq!(parse("not json", 2), [None, None]);
        // A broken news block leaves the marks alone.
        let odd = ANSWER.replace("\"w0\"", "\"x0\"");
        assert_eq!(parse(&odd, 1), [None]);
        assert!(parse_graphql(&odd, 4).unwrap()[0].is_some());
    }

    #[test]
    fn no_title_body_or_login_is_asked_for() {
        // Only the news part: the marks may ask for more.
        let q = block(0) + FRAGMENT;
        for word in ["title", "body", "login", "author{", "name ", "contexts"] {
            assert!(!q.contains(word), "{word} in {q}");
        }
    }

    #[test]
    fn only_people_with_write_access_are_heard() {
        for (who, heard) in [
            (Some("OWNER"), true),
            (Some("MEMBER"), true),
            (Some("COLLABORATOR"), true),
            (Some("CONTRIBUTOR"), false),
            (Some("FIRST_TIME_CONTRIBUTOR"), false),
            (Some("FIRST_TIMER"), false),
            (Some("MANNEQUIN"), false),
            (Some("NONE"), false),
            (None, false),
        ] {
            let mut n = node();
            n["reviews"]["nodes"] = serde_json::json!([{
                "submittedAt": "2026-12-25T10:00:00Z", "state": "COMMENTED",
                "authorAssociation": who, "viewerDidAuthor": false
            }]);
            n["comments"]["nodes"] = serde_json::json!([{
                "createdAt": "2026-12-25T10:00:00Z",
                "authorAssociation": who, "viewerDidAuthor": false
            }]);
            let got = read(&n).unwrap().pr.unwrap().heard.len();
            assert_eq!(got, if heard { 2 } else { 0 }, "{who:?}");
        }
        // Whose it is or when it was made is not known: dropped.
        for field in ["viewerDidAuthor", "createdAt"] {
            let mut c = serde_json::json!({
                "createdAt": "2026-12-25T10:00:00Z",
                "authorAssociation": "OWNER", "viewerDidAuthor": false
            });
            c[field] = Value::Null;
            let mut n = node();
            n["comments"]["nodes"] = serde_json::json!([c]);
            assert!(
                read(&n).unwrap().pr.unwrap().heard.is_empty(),
                "without {field}"
            );
        }
    }

    #[test]
    fn a_fork_is_never_the_branchs() {
        // Only a fork's pull request: the branch has none.
        assert_eq!(parse(ANSWER, 2)[1], Some(Answer { pr: None }));
        let mut n = node();
        n["isCrossRepository"] = Value::Null;
        assert_eq!(read(&n), None, "not known whose it is");
        // A page full of forks may hide the branch's own.
        n["isCrossRepository"] = true.into();
        let full = serde_json::json!({"data": {"w0": {"pullRequests": {"nodes": [n, n, n]}}}});
        assert_eq!(parse(&full.to_string(), 1), [None]);
    }

    #[test]
    fn an_odd_number_or_head_is_dropped() {
        assert!(read(&node()).is_some());
        for (field, odd) in [
            ("number", Value::from(0)),
            ("number", Value::from(-3)),
            ("number", Value::from(5_000_000_000_u64)),
            ("number", Value::from("12")),
            ("headRefOid", Value::from("abc123")),
            ("headRefOid", Value::from("z".repeat(40))),
            ("headRefOid", Value::Null),
            ("isDraft", Value::Null),
            ("mergeable", Value::Null),
            ("reviews", Value::Null),
            ("comments", Value::Null),
        ] {
            let mut n = node();
            n[field] = odd.clone();
            assert_eq!(read(&n), None, "{field} {odd}");
        }
    }

    #[test]
    fn an_unknown_merge_state_is_no_news() {
        let mut n = node();
        n["mergeable"] = "UNKNOWN".into();
        assert_eq!(read(&n).unwrap().pr.unwrap().conflict, None);
        let mut l = from(&pr(12));
        let unknown = PrFacts {
            conflict: None,
            ..pr(12)
        };
        assert_eq!(next(&mut l, &unknown), None);
    }

    #[test]
    fn the_first_answer_tells_nothing() {
        let bad = PrFacts {
            checks_failed: true,
            conflict: Some(true),
            heard: vec![Heard {
                at: 1000,
                own: false,
            }],
            ..pr(12)
        };
        let mut l = Ledger::default();
        assert_eq!(l.news(&key(), &bad, 0), None, "never seen");
        assert_eq!(next(&mut l, &bad), None);
        assert_eq!(next(&mut l, &bad), None);
        // GitHub had not worked the conflict out at first: its first word still belongs to the start.
        let unknown = PrFacts {
            conflict: None,
            ..bad.clone()
        };
        let mut l = from(&unknown);
        assert_eq!(next(&mut l, &unknown), None);
        assert_eq!(next(&mut l, &bad), None);
        // On another commit it is news.
        let mut l = from(&unknown);
        let moved = PrFacts {
            head: HEAD2.into(),
            checks_failed: false,
            ..bad
        };
        assert_eq!(next(&mut l, &moved), Some((false, true, false)));
    }

    /// A call that brought no answer reads as not known, so the ledger hears nothing and still tells what it had.
    #[test]
    fn a_failed_call_changes_nothing() {
        let failed = PrFacts {
            checks_failed: true,
            ..pr(12)
        };
        let mut l = from(&pr(12));
        let news = next(&mut l, &failed);
        assert_eq!(news, Some((true, false, false)));
        for text in [
            "",
            "gh: HTTP 502",
            "{\"data\":null}",
            "{\"data\":{\"w0\":null}}",
        ] {
            let answers = parse(text, 1);
            assert_eq!(answers, [None], "{text}");
            for a in answers.iter().flatten() {
                l.see(&key(), a);
            }
        }
        assert_eq!(next(&mut l, &failed), news);
    }

    #[test]
    fn a_pull_request_opened_later_is_followed_from_its_start() {
        let failed = |n| PrFacts {
            checks_failed: true,
            ..pr(n)
        };
        let mut l = Ledger::default();
        l.see(&key(), &Answer { pr: None });
        assert_eq!(next(&mut l, &failed(12)), Some((true, false, false)));
        l.told(&key(), &failed(12));
        // Gone and back: not told again.
        l.see(&key(), &Answer { pr: None });
        assert_eq!(next(&mut l, &failed(12)), None);
        // An older one that comes up is no new one.
        assert_eq!(next(&mut l, &failed(7)), None);
        assert_eq!(next(&mut l, &failed(13)), Some((true, false, false)));
        // A branch nobody was on starts anew.
        l.keep(|_| false);
        assert_eq!(next(&mut l, &failed(14)), None);
    }

    #[test]
    fn failed_checks_are_told_once_per_commit() {
        let mut l = from(&pr(12));
        let failed = PrFacts {
            checks_failed: true,
            ..pr(12)
        };
        assert_eq!(next(&mut l, &failed), Some((true, false, false)));
        assert_eq!(
            next(&mut l, &failed),
            Some((true, false, false)),
            "asking tells nothing"
        );
        l.told(&key(), &failed);
        assert_eq!(next(&mut l, &failed), None);
        // Run again and failed again on the same commit.
        assert_eq!(next(&mut l, &pr(12)), None);
        assert_eq!(next(&mut l, &failed), None);
        let moved = PrFacts {
            head: HEAD2.into(),
            ..failed
        };
        assert_eq!(next(&mut l, &moved), Some((true, false, false)));
    }

    #[test]
    fn a_conflict_is_told_once_per_commit() {
        let mut l = from(&pr(12));
        let conflict = PrFacts {
            conflict: Some(true),
            ..pr(12)
        };
        assert_eq!(next(&mut l, &conflict), Some((false, true, false)));
        l.told(&key(), &conflict);
        assert_eq!(next(&mut l, &conflict), None);
        // The checks of the same commit fail later: that was not told yet.
        let both = PrFacts {
            checks_failed: true,
            ..conflict.clone()
        };
        assert_eq!(next(&mut l, &both), Some((true, false, false)));
        let moved = PrFacts {
            head: HEAD2.into(),
            ..conflict
        };
        assert_eq!(next(&mut l, &moved), Some((false, true, false)));
    }

    #[test]
    fn a_drafts_failed_checks_are_not_told() {
        let mut l = from(&pr(12));
        let draft = PrFacts {
            draft: true,
            checks_failed: true,
            conflict: Some(true),
            ..pr(12)
        };
        assert_eq!(next(&mut l, &draft), Some((false, true, false)));
        l.told(&key(), &draft);
        assert_eq!(next(&mut l, &draft), None);
        // Ready for review with the same failure: now it is news.
        let ready = PrFacts {
            draft: false,
            ..draft
        };
        assert_eq!(next(&mut l, &ready), Some((true, false, false)));
    }

    #[test]
    fn a_comment_by_the_own_login_during_a_turn_is_never_news() {
        let mut l = from(&pr(12));
        let said = |at, own| PrFacts {
            heard: vec![Heard { at, own }],
            ..pr(12)
        };
        let worked_until = 10_000;
        for (at, own, news) in [
            (9_000, true, false),
            (10_060, true, false),
            (10_061, true, true),
            (9_000, false, true),
        ] {
            let p = said(at, own);
            l.see(&key(), &open(&p));
            assert_eq!(
                l.news(&key(), &p, worked_until).is_some(),
                news,
                "{at} {own}"
            );
        }
        // Told once; only a newer one is news again.
        l.told(&key(), &said(10_100, false));
        assert_eq!(next(&mut l, &said(10_100, false)), None);
        assert_eq!(
            next(&mut l, &said(10_101, false)),
            Some((false, false, true))
        );
    }
}
