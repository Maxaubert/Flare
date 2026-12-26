//! Git marks in the sidebar (2026-12-12, rule 1532, docs/features.md "Git marks in the sidebar"): the pure part. What
//! `git status --porcelain=v2 --branch` says about a branch, which marks a row shows for a branch and its pull request
//! with the ticks in Settings, which marks a narrow row keeps, the GitHub remote of a repo, the one GraphQL call for
//! every branch's pull request and its answer, and the back-off of that call. No process, no file and no network here:
//! `git_watch` does the reading.

use std::time::Duration;

use flare_ctl::text::clean_text;

/// A pull request's title is cut after this many characters.
pub const PR_TITLE_MAX: usize = 80;
/// A branch name is cut after this many characters.
pub const BRANCH_MAX: usize = 250;

/// A branch name as it is drawn: one line with no hidden characters, cut after [`BRANCH_MAX`]. `None` when nothing is
/// left of it.
pub fn shown_branch(raw: &str) -> Option<String> {
    Some(clean_text(raw, BRANCH_MAX)).filter(|b| !b.is_empty())
}

/// A branch name to copy: the exact name, and only when it is drawn as it is, so what is copied is what was shown.
/// A name git gave in bytes that are not UTF-8 (read as U+FFFD) is not the exact name, so it is not offered.
pub fn copy_branch(raw: &str) -> Option<String> {
    shown_branch(raw).filter(|b| b == raw && !b.contains('\u{FFFD}'))
}

/// What `git status --porcelain=v2 --branch` says about the branch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalGit {
    /// The branch checked out, as git names it (GitHub is asked with it; [`shown_branch`] is for drawing); `None` when
    /// HEAD is detached.
    pub branch: Option<String>,
    /// The upstream, as `origin/feat/x`; `None` when the branch has none.
    pub upstream: Option<String>,
    /// Commits to push and to pull, against the upstream as of the last fetch (Flare never fetches).
    pub ahead: u32,
    pub behind: u32,
    /// The counts are known: there is an upstream and it still exists (`branch.ab` was said).
    pub counted: bool,
}

/// Reads the `# branch.*` header lines. `None` when the text has no `# branch.oid` line (not a repo, or junk).
pub fn parse_status_v2(out: &str) -> Option<LocalGit> {
    let mut seen = false;
    let mut g = LocalGit::default();
    for line in out.lines() {
        let Some(rest) = line.strip_prefix("# branch.") else {
            continue;
        };
        let (key, val) = rest.split_once(' ').unwrap_or((rest, ""));
        let val = val.trim();
        match key {
            "oid" => seen = true,
            "head" => g.branch = (val != "(detached)" && !val.is_empty()).then(|| val.to_string()),
            "upstream" => g.upstream = (!val.is_empty()).then(|| val.to_string()),
            "ab" => {
                let mut it = val.split_whitespace();
                let ahead = it.next().and_then(|a| a.strip_prefix('+')?.parse().ok());
                let behind = it.next().and_then(|b| b.strip_prefix('-')?.parse().ok());
                if let (Some(a), Some(b)) = (ahead, behind) {
                    g.ahead = a;
                    g.behind = b;
                    g.counted = true;
                }
            }
            _ => {}
        }
    }
    seen.then_some(g)
}

/// A pull request's state on GitHub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// The pull request of a branch: its number, title, state, whether it is a draft, and whether its checks failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrInfo {
    pub number: u32,
    /// Cleaned and cut after [`PR_TITLE_MAX`] ([`parse_graphql`]), so it is safe to draw; "" for none.
    pub title: String,
    pub state: PrState,
    pub draft: bool,
    pub ci_failed: bool,
}

/// Where a pull request is on GitHub. The link is built from these parts alone, never from a link GitHub sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrLink {
    pub owner: String,
    pub repo: String,
    pub number: u32,
}

impl PrLink {
    /// The page to open; `None` when a part is not one GitHub could have.
    pub fn url(&self) -> Option<String> {
        let ok = |s: &str| repo_part(s) && s != "." && s != "..";
        (ok(&self.owner) && ok(&self.repo) && self.number > 0).then(|| {
            format!(
                "https://github.com/{}/{}/pull/{}",
                self.owner, self.repo, self.number
            )
        })
    }
}

/// What the tick list in Settings lets show. All on by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticks {
    pub push: bool,
    pub pull: bool,
    pub pr: bool,
    pub fail: bool,
    pub merged: bool,
}

impl Ticks {
    #[cfg(test)]
    pub const ALL: Ticks = Ticks {
        push: true,
        pull: true,
        pr: true,
        fail: true,
        merged: true,
    };

    /// Any pull request mark can show: only then does Flare ask GitHub.
    pub fn wants_github(&self) -> bool {
        self.pr || self.fail || self.merged
    }
}

/// A mark's ink: 0 the sidebar's dim ink, 1 red (the pull request's checks failed), 2 purple (merged).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral = 0,
    Failed = 1,
    Merged = 2,
}

/// Which mark a narrow row drops first: the lowest rank goes first (an open pull request's number, then the pull, the
/// push, a merged one, and last a failed one).
pub const RANK_PR: i32 = 1;
// Push and pull are fixed in `SideRow` (sidebar.slint); only the tests name them here.
#[cfg(test)]
pub const RANK_PULL: i32 = 2;
#[cfg(test)]
pub const RANK_PUSH: i32 = 3;
pub const RANK_MERGED: i32 = 4;
pub const RANK_FAILED: i32 = 5;

/// The marks of one row, in drawing order: push, pull, then the pull request. Empty text is no mark.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowMarks {
    pub push: String,
    pub pull: String,
    pub pr: String,
    /// `Tone` as its number.
    pub pr_tone: i32,
    /// `RANK_*` of the pull request mark (0 while there is none).
    pub pr_rank: i32,
    /// The tooltip line ("feat/x: 2 to push, PR #386 draft: Fix the sidebar"), "" for none.
    pub tip: String,
}

#[cfg(test)]
impl RowMarks {
    pub fn is_empty(&self) -> bool {
        self.push.is_empty() && self.pull.is_empty() && self.pr.is_empty()
    }

    /// The marks with their rank, in drawing order (for [`fit`]).
    pub fn ranked(&self) -> Vec<(&str, i32)> {
        [
            (self.push.as_str(), RANK_PUSH),
            (self.pull.as_str(), RANK_PULL),
            (self.pr.as_str(), self.pr_rank),
        ]
        .into_iter()
        .filter(|(t, _)| !t.is_empty())
        .collect()
    }
}

/// The marks for a branch and its pull request with these ticks. Nothing to say says nothing: no count of 0, no mark
/// for a branch with no upstream.
pub fn marks_for(local: Option<&LocalGit>, pr: Option<&PrInfo>, t: Ticks) -> RowMarks {
    let mut m = RowMarks::default();
    let mut words: Vec<String> = Vec::new();
    if let Some(g) = local.filter(|g| g.counted) {
        if t.push && g.ahead > 0 {
            m.push = format!("\u{2191}{}", g.ahead);
            words.push(format!("{} to push", g.ahead));
        }
        if t.pull && g.behind > 0 {
            m.pull = format!("\u{2193}{}", g.behind);
            words.push(format!("{} to pull", g.behind));
        }
    }
    if let Some(p) = pr {
        // A failed or merged one keeps its number with "Open PR number" off (owner spec 2026-12-12).
        let pick = match p.state {
            PrState::Merged if t.merged => Some((Tone::Merged, RANK_MERGED, " merged")),
            PrState::Merged => None,
            PrState::Open if p.ci_failed && !p.draft && t.fail => {
                Some((Tone::Failed, RANK_FAILED, " checks failed"))
            }
            PrState::Open | PrState::Closed if t.pr => {
                // The mark is the same plain number for these; the tooltip tells them apart.
                let what = match p.state {
                    PrState::Closed => " closed",
                    _ if p.draft => " draft",
                    _ => "",
                };
                Some((Tone::Neutral, RANK_PR, what))
            }
            _ => None,
        };
        if let Some((tone, rank, what)) = pick {
            m.pr = format!("#{}", p.number);
            m.pr_tone = tone as i32;
            m.pr_rank = rank;
            let mut said = format!("PR #{}{what}", p.number);
            if !p.title.is_empty() {
                said.push_str(": ");
                said.push_str(&p.title);
            }
            words.push(said);
        }
    }
    if !words.is_empty() {
        let head = local
            .and_then(|g| shown_branch(g.branch.as_deref()?))
            .unwrap_or_else(|| "HEAD".to_string());
        m.tip = format!("{head}: {}", words.join(", "));
    }
    m
}

/// Which marks a row keeps in `room` (css px beside the full name): a mark shows when it and every mark more urgent
/// than it fit, each with the `gap` before it. So whole marks drop, least urgent first, and a count is never cut.
/// `marks` are (width, rank) in drawing order. The sidebar does the same sum in `SideRow` (sidebar.slint); this is its
/// reference, held by the tests.
#[cfg(test)]
pub fn fit(marks: &[(f32, i32)], room: f32, gap: f32) -> Vec<bool> {
    marks
        .iter()
        .map(|&(_, rank)| {
            let need: f32 = marks
                .iter()
                .filter(|(_, r)| *r >= rank)
                .map(|(w, _)| w + gap)
                .sum();
            need <= room
        })
        .collect()
}

/// An owner's or a repo's name has only the characters GitHub allows.
fn repo_part(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `owner/repo` of a GitHub remote url (https, `git@github.com:o/r.git`, `ssh://git@github.com/o/r`); `None` for any
/// other host or a url that names no repo.
pub fn github_repo(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let path = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("ssh://"))
        .or_else(|| url.strip_prefix("git://"))
    {
        let (host, path) = rest.split_once('/')?;
        let host = host.rsplit('@').next()?;
        let host = host.split(':').next()?;
        if !host.eq_ignore_ascii_case("github.com") {
            return None;
        }
        path
    } else {
        // scp-like: [user@]github.com:owner/repo
        let (host, path) = url.split_once(':')?;
        let host = host.rsplit('@').next()?;
        if !host.eq_ignore_ascii_case("github.com") {
            return None;
        }
        path
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    (repo_part(owner) && repo_part(repo)).then(|| (owner.to_string(), repo.to_string()))
}

/// The `url` of `[remote "<name>"]` in a git config file's text.
pub fn remote_url(config: &str, remote: &str) -> Option<String> {
    let want = format!("[remote \"{remote}\"]");
    let mut inside = false;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == want;
            continue;
        }
        if inside
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("url")
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// One branch to ask GitHub about.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PrKey {
    pub owner: String,
    pub repo: String,
    pub branch: String,
}

/// The one GraphQL query for every branch, and its variables (`o0`, `r0`, `b0`, ...): names travel as variables, so a
/// branch name with a quote in it cannot break the query. With `news` each branch gets a second block, `w0`, `w1`, ...,
/// which [`crate::pr_news::parse`] reads; without it the query is what it always was.
pub fn graphql_query(keys: &[PrKey], news: bool) -> (String, Vec<(String, String)>) {
    let mut decl = Vec::new();
    let mut body = String::new();
    let mut vars = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        decl.push(format!("$o{i}:String!,$r{i}:String!,$b{i}:String!"));
        body.push_str(&format!(
            "p{i}:repository(owner:$o{i},name:$r{i}){{pullRequests(headRefName:$b{i},first:10,\
             orderBy:{{field:CREATED_AT,direction:DESC}}){{nodes{{number title state isDraft isCrossRepository \
             commits(last:1){{nodes{{commit{{statusCheckRollup{{state}}}}}}}}}}}}}}"
        ));
        if news {
            body.push_str(&crate::pr_news::block(i));
        }
        vars.push((format!("o{i}"), k.owner.clone()));
        vars.push((format!("r{i}"), k.repo.clone()));
        vars.push((format!("b{i}"), k.branch.clone()));
    }
    let fragment = if news { crate::pr_news::FRAGMENT } else { "" };
    (
        format!("query({}){{{body}}}{fragment}", decl.join(",")),
        vars,
    )
}

/// Why an answer was no use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhError {
    /// Not JSON, or JSON with no `data`.
    Bad,
    /// GitHub said to slow down.
    RateLimited,
    /// GitHub refused the login `gh` holds (it expired or was taken back).
    SignedOut,
}

/// The answer to [`graphql_query`]: the pull request of each key, in order (`None`: no pull request, or the repo was not
/// found). A pull request from a fork is never the branch's (a session on `main` would show a stranger's). Open first,
/// then merged, then closed; within each the newest.
pub fn parse_graphql(json: &str, n: usize) -> Result<Vec<Option<PrInfo>>, GhError> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| GhError::Bad)?;
    let limited = v["errors"].as_array().is_some_and(|errs| {
        errs.iter()
            .any(|e| e["type"].as_str() == Some("RATE_LIMITED"))
    });
    if limited {
        return Err(GhError::RateLimited);
    }
    let Some(data) = v.get("data").filter(|d| d.is_object()) else {
        return Err(if v["message"].as_str() == Some("Bad credentials") {
            GhError::SignedOut
        } else {
            GhError::Bad
        });
    };
    Ok((0..n)
        .map(|i| {
            let nodes = data[format!("p{i}")]["pullRequests"]["nodes"].as_array()?;
            let prs: Vec<PrInfo> = nodes
                .iter()
                .filter(|p| p["isCrossRepository"].as_bool() != Some(true))
                .filter_map(|p| {
                    let number = u32::try_from(p["number"].as_u64()?).ok()?;
                    let state = match p["state"].as_str()? {
                        "OPEN" => PrState::Open,
                        "MERGED" => PrState::Merged,
                        "CLOSED" => PrState::Closed,
                        _ => return None,
                    };
                    let rollup = p["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]
                        .as_str()
                        .unwrap_or("");
                    Some(PrInfo {
                        number,
                        title: clean_text(p["title"].as_str().unwrap_or(""), PR_TITLE_MAX),
                        state,
                        draft: p["isDraft"].as_bool().unwrap_or(false),
                        ci_failed: matches!(rollup, "FAILURE" | "ERROR"),
                    })
                })
                .collect();
            [PrState::Open, PrState::Merged, PrState::Closed]
                .into_iter()
                .find_map(|s| prs.iter().find(|p| p.state == s).cloned())
        })
        .collect())
}

/// How often GitHub is asked while all is well, and the longest wait after failures.
pub const GH_POLL: Duration = Duration::from_secs(180);
pub const GH_MAX_WAIT: Duration = Duration::from_secs(30 * 60);

/// The wait before the next GitHub call: the poll while all is well; after failures it doubles each time, up to
/// [`GH_MAX_WAIT`]. `gh` missing or logged out waits the longest at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    fails: u32,
}

impl Backoff {
    pub fn ok(&mut self) {
        self.fails = 0;
    }

    pub fn failed(&mut self) {
        self.fails = self.fails.saturating_add(1);
    }

    /// `gh` is not there or not logged in: no point asking soon.
    pub fn unavailable(&mut self) {
        self.fails = u32::MAX;
    }

    /// The last call worked, or there was none yet.
    pub fn is_clear(&self) -> bool {
        self.fails == 0
    }

    pub fn delay(&self) -> Duration {
        if self.fails == 0 {
            return GH_POLL;
        }
        let shift = self.fails.min(8);
        GH_POLL.saturating_mul(1 << shift).min(GH_MAX_WAIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "# branch.oid 1234567890abcdef1234567890abcdef12345678\n";

    #[test]
    fn porcelain_reads_ahead_and_behind() {
        let out = format!(
            "{OID}# branch.head feat/x\n# branch.upstream origin/feat/x\n# branch.ab +2 -3\n1 .M N... 100644 100644 100644 a b f.rs\n"
        );
        let g = parse_status_v2(&out).unwrap();
        assert_eq!(g.branch.as_deref(), Some("feat/x"));
        assert_eq!(g.upstream.as_deref(), Some("origin/feat/x"));
        assert_eq!((g.ahead, g.behind, g.counted), (2, 3, true));
    }

    #[test]
    fn porcelain_with_no_upstream_counts_nothing() {
        let g = parse_status_v2(&format!("{OID}# branch.head topic\n")).unwrap();
        assert_eq!(g.branch.as_deref(), Some("topic"));
        assert_eq!(g.upstream, None);
        assert!(!g.counted);
        assert!(marks_for(Some(&g), None, Ticks::ALL).is_empty());
    }

    #[test]
    fn porcelain_with_a_gone_upstream_counts_nothing() {
        let g = parse_status_v2(&format!(
            "{OID}# branch.head topic\n# branch.upstream origin/topic\n"
        ))
        .unwrap();
        assert_eq!(g.upstream.as_deref(), Some("origin/topic"));
        assert!(!g.counted);
        assert!(marks_for(Some(&g), None, Ticks::ALL).is_empty());
    }

    #[test]
    fn porcelain_detached_has_no_branch() {
        let g = parse_status_v2(&format!("{OID}# branch.head (detached)\n")).unwrap();
        assert_eq!(g.branch, None);
        assert!(!g.counted);
    }

    #[test]
    fn porcelain_of_no_repo_is_none() {
        assert_eq!(parse_status_v2(""), None);
        assert_eq!(
            parse_status_v2(
                "fatal: not a git repository (or any of the parent directories): .git\n"
            ),
            None
        );
        // An initial commit still is a repo.
        assert!(parse_status_v2("# branch.oid (initial)\n# branch.head main\n").is_some());
    }

    fn local(ahead: u32, behind: u32) -> LocalGit {
        LocalGit {
            branch: Some("feat/x".into()),
            upstream: Some("origin/feat/x".into()),
            ahead,
            behind,
            counted: true,
        }
    }

    fn pr(state: PrState, draft: bool, ci_failed: bool) -> PrInfo {
        PrInfo {
            number: 386,
            title: String::new(),
            state,
            draft,
            ci_failed,
        }
    }

    #[test]
    fn marks_say_push_pull_and_the_open_pr() {
        let m = marks_for(
            Some(&local(2, 3)),
            Some(&pr(PrState::Open, false, false)),
            Ticks::ALL,
        );
        assert_eq!(
            (m.push.as_str(), m.pull.as_str(), m.pr.as_str()),
            ("\u{2191}2", "\u{2193}3", "#386")
        );
        assert_eq!((m.pr_tone, m.pr_rank), (Tone::Neutral as i32, RANK_PR));
        assert_eq!(m.tip, "feat/x: 2 to push, 3 to pull, PR #386");
    }

    #[test]
    fn nothing_to_say_says_nothing() {
        let m = marks_for(Some(&local(0, 0)), None, Ticks::ALL);
        assert!(m.is_empty());
        assert_eq!(m.tip, "");
    }

    #[test]
    fn a_failed_pr_is_red_and_a_merged_one_purple() {
        let failed = marks_for(None, Some(&pr(PrState::Open, false, true)), Ticks::ALL);
        assert_eq!((failed.pr.as_str(), failed.pr_tone), ("#386", 1));
        assert_eq!(failed.pr_rank, RANK_FAILED);
        let merged = marks_for(None, Some(&pr(PrState::Merged, false, false)), Ticks::ALL);
        assert_eq!((merged.pr.as_str(), merged.pr_tone), ("#386", 2));
        assert_eq!(merged.pr_rank, RANK_MERGED);
    }

    #[test]
    fn drafts_and_closed_prs_are_a_plain_number() {
        for p in [
            pr(PrState::Open, true, true),
            pr(PrState::Closed, false, false),
        ] {
            let m = marks_for(None, Some(&p), Ticks::ALL);
            assert_eq!((m.pr.as_str(), m.pr_tone), ("#386", 0), "{p:?}");
        }
    }

    /// Rule 1532: the marks look alike for a draft, a closed and an open pull request; the tooltip names the state, then
    /// the title.
    #[test]
    fn the_tooltip_says_the_pull_requests_state_and_title() {
        let tip = |state, draft, ci_failed, t| {
            let p = PrInfo {
                title: "Fix the sidebar".into(),
                ..pr(state, draft, ci_failed)
            };
            marks_for(Some(&local(2, 0)), Some(&p), t).tip
        };
        for (state, draft, ci_failed, word) in [
            (PrState::Open, false, false, ""),
            (PrState::Open, true, false, " draft"),
            (PrState::Open, true, true, " draft"),
            (PrState::Open, false, true, " checks failed"),
            (PrState::Closed, false, false, " closed"),
            (PrState::Closed, true, true, " closed"),
            (PrState::Merged, false, false, " merged"),
        ] {
            assert_eq!(
                tip(state, draft, ci_failed, Ticks::ALL),
                format!("feat/x: 2 to push, PR #386{word}: Fix the sidebar"),
                "{state:?} draft {draft} failed {ci_failed}"
            );
        }
        // Failed checks not ticked: no word about them.
        let no_fail = Ticks {
            fail: false,
            ..Ticks::ALL
        };
        assert_eq!(
            tip(PrState::Open, false, true, no_fail),
            "feat/x: 2 to push, PR #386: Fix the sidebar"
        );
        // No mark for it: no word about it either.
        let no_merged = Ticks {
            merged: false,
            ..Ticks::ALL
        };
        assert_eq!(
            tip(PrState::Merged, false, false, no_merged),
            "feat/x: 2 to push"
        );
    }

    #[test]
    fn an_empty_title_leaves_the_line_as_it_was() {
        let tip = |p: &PrInfo| marks_for(Some(&local(0, 0)), Some(p), Ticks::ALL).tip;
        assert_eq!(tip(&pr(PrState::Open, false, false)), "feat/x: PR #386");
        assert_eq!(
            tip(&pr(PrState::Open, false, true)),
            "feat/x: PR #386 checks failed"
        );
        assert_eq!(
            tip(&pr(PrState::Merged, false, false)),
            "feat/x: PR #386 merged"
        );
    }

    /// The title is anyone's text: it cannot start a tooltip line of its own, hide characters or fill the screen.
    #[test]
    fn a_title_is_one_clean_line_cut_after_eighty_characters() {
        let title = |t: serde_json::Value| {
            let answer = serde_json::json!({"data": {"p0": {"pullRequests": {"nodes": [
                {"number": 1, "title": t, "state": "OPEN"}
            ]}}}});
            parse_graphql(&answer.to_string(), 1).unwrap()[0]
                .clone()
                .unwrap()
                .title
        };
        assert_eq!(
            title("  Fix\r\nFailed:\u{2028}\u{202E}all\u{200B}\u{7} ".into()),
            "Fix Failed: all"
        );
        assert_eq!(title("x".repeat(80).into()), "x".repeat(80));
        assert_eq!(
            title("x".repeat(81).into()),
            format!("{}...", "x".repeat(80))
        );
        assert_eq!(title(serde_json::Value::Null), "");
    }

    #[test]
    fn a_branch_with_hidden_characters_is_drawn_clean_and_never_offered_for_copy() {
        assert_eq!(shown_branch("feat/x").as_deref(), Some("feat/x"));
        assert_eq!(copy_branch("feat/x").as_deref(), Some("feat/x"));
        let hidden = "feat/\u{202E}x";
        assert_eq!(shown_branch(hidden).as_deref(), Some("feat/x"));
        assert_eq!(copy_branch(hidden), None);
        let g = LocalGit {
            branch: Some(hidden.into()),
            ..local(1, 0)
        };
        assert_eq!(
            marks_for(Some(&g), None, Ticks::ALL).tip,
            "feat/x: 1 to push"
        );
        // Nothing left to draw.
        assert_eq!(shown_branch("\u{200B}"), None);
        assert_eq!(copy_branch("\u{200B}"), None);
        assert_eq!(copy_branch(""), None);
        // Bytes that are not UTF-8 were lost in reading: drawn, but not the exact name.
        let lossy = "feat/caf\u{FFFD}";
        assert_eq!(shown_branch(lossy).as_deref(), Some(lossy));
        assert_eq!(copy_branch(lossy), None);
        // Too long to show whole: not copied either.
        let long = "b".repeat(BRANCH_MAX);
        assert_eq!(copy_branch(&long), Some(long.clone()));
        let longer = format!("{long}b");
        assert_eq!(shown_branch(&longer), Some(format!("{long}...")));
        assert_eq!(copy_branch(&longer), None);
    }

    #[test]
    fn a_pull_request_link_is_built_only_from_checked_parts() {
        let url = |owner: &str, repo: &str, number| {
            PrLink {
                owner: owner.into(),
                repo: repo.into(),
                number,
            }
            .url()
        };
        assert_eq!(
            url("o-1", "r_2.js", 386).as_deref(),
            Some("https://github.com/o-1/r_2.js/pull/386")
        );
        for bad in ["", ".", "..", "a/b", "a b", "a\"b", "a?b", "a#b", "a\nb"] {
            assert_eq!(url(bad, "r", 1), None, "owner {bad:?}");
            assert_eq!(url("o", bad, 1), None, "repo {bad:?}");
        }
        assert_eq!(url("o", "r", 0), None);
    }

    #[test]
    fn ticks_hide_their_marks() {
        let g = local(2, 3);
        let open = pr(PrState::Open, false, false);
        let no_push = Ticks {
            push: false,
            ..Ticks::ALL
        };
        assert_eq!(marks_for(Some(&g), Some(&open), no_push).push, "");
        let no_pull = Ticks {
            pull: false,
            ..Ticks::ALL
        };
        assert_eq!(marks_for(Some(&g), Some(&open), no_pull).pull, "");
        let no_pr = Ticks {
            pr: false,
            ..Ticks::ALL
        };
        assert_eq!(marks_for(Some(&g), Some(&open), no_pr).pr, "");
    }

    #[test]
    fn a_failed_or_merged_pr_shows_with_the_open_pr_tick_off() {
        let no_pr = Ticks {
            pr: false,
            ..Ticks::ALL
        };
        let failed = marks_for(None, Some(&pr(PrState::Open, false, true)), no_pr);
        assert_eq!((failed.pr.as_str(), failed.pr_tone), ("#386", 1));
        let merged = marks_for(None, Some(&pr(PrState::Merged, false, false)), no_pr);
        assert_eq!((merged.pr.as_str(), merged.pr_tone), ("#386", 2));
    }

    #[test]
    fn a_failed_pr_with_its_tick_off_falls_back_to_the_plain_number() {
        let no_fail = Ticks {
            fail: false,
            ..Ticks::ALL
        };
        let m = marks_for(None, Some(&pr(PrState::Open, false, true)), no_fail);
        assert_eq!((m.pr.as_str(), m.pr_tone), ("#386", 0));
        let neither = Ticks {
            fail: false,
            pr: false,
            ..Ticks::ALL
        };
        assert!(marks_for(None, Some(&pr(PrState::Open, false, true)), neither).is_empty());
        let no_merged = Ticks {
            merged: false,
            ..Ticks::ALL
        };
        assert!(marks_for(None, Some(&pr(PrState::Merged, false, false)), no_merged).is_empty());
    }

    #[test]
    fn a_detached_head_names_head_in_the_tip() {
        let g = LocalGit {
            branch: None,
            ..local(1, 0)
        };
        assert_eq!(marks_for(Some(&g), None, Ticks::ALL).tip, "HEAD: 1 to push");
    }

    #[test]
    fn narrow_rows_drop_the_open_pr_then_pull_then_push() {
        // push, pull, open PR: 20 px each with a 6 px gap.
        let marks = [(20.0, RANK_PUSH), (20.0, RANK_PULL), (20.0, RANK_PR)];
        assert_eq!(fit(&marks, 78.0, 6.0), [true, true, true]);
        assert_eq!(fit(&marks, 77.0, 6.0), [true, true, false]);
        assert_eq!(fit(&marks, 51.0, 6.0), [true, false, false]);
        assert_eq!(fit(&marks, 25.0, 6.0), [false, false, false]);
    }

    #[test]
    fn a_failed_or_merged_pr_outlasts_the_counts() {
        let failed = [(20.0, RANK_PUSH), (20.0, RANK_PULL), (24.0, RANK_FAILED)];
        assert_eq!(fit(&failed, 60.0, 6.0), [true, false, true]);
        assert_eq!(fit(&failed, 30.0, 6.0), [false, false, true]);
        let merged = [(20.0, RANK_PUSH), (24.0, RANK_MERGED)];
        assert_eq!(fit(&merged, 30.0, 6.0), [false, true]);
    }

    #[test]
    fn ranked_lists_the_marks_in_drawing_order() {
        let m = marks_for(
            Some(&local(2, 0)),
            Some(&pr(PrState::Open, false, true)),
            Ticks::ALL,
        );
        assert_eq!(
            m.ranked(),
            vec![("\u{2191}2", RANK_PUSH), ("#386", RANK_FAILED)]
        );
    }

    #[test]
    fn github_remotes_of_every_form() {
        let want = Some(("Maxaubert".to_string(), "Flare".to_string()));
        for url in [
            "https://github.com/Maxaubert/Flare.git",
            "https://github.com/Maxaubert/Flare",
            "https://github.com/Maxaubert/Flare/",
            "https://user@github.com/Maxaubert/Flare.git",
            "git@github.com:Maxaubert/Flare.git",
            "ssh://git@github.com/Maxaubert/Flare.git",
            "ssh://git@github.com:22/Maxaubert/Flare",
        ] {
            assert_eq!(github_repo(url), want, "{url}");
        }
        for url in [
            "https://gitlab.com/a/b.git",
            "git@example.com:a/b.git",
            "C:/repos/flare",
            "https://github.com/onlyowner",
            "https://github.com/a/b/c",
            "https://github.com/a b/c",
        ] {
            assert_eq!(github_repo(url), None, "{url}");
        }
    }

    #[test]
    fn remote_url_reads_the_named_remote() {
        let cfg = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://github.com/o/up.git\n\
                   [remote \"origin\"]\n\turl = git@github.com:o/r.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        assert_eq!(
            remote_url(cfg, "origin").as_deref(),
            Some("git@github.com:o/r.git")
        );
        assert_eq!(
            remote_url(cfg, "upstream").as_deref(),
            Some("https://github.com/o/up.git")
        );
        assert_eq!(remote_url(cfg, "fork"), None);
    }

    #[test]
    fn the_query_passes_names_as_variables() {
        let keys = [
            PrKey {
                owner: "o".into(),
                repo: "r".into(),
                branch: "feat/\"q\"".into(),
            },
            PrKey {
                owner: "o2".into(),
                repo: "r2".into(),
                branch: "main".into(),
            },
        ];
        let (q, vars) = graphql_query(&keys, false);
        assert!(q.starts_with("query($o0:String!,$r0:String!,$b0:String!,$o1:String!"));
        assert!(q.contains("p1:repository(owner:$o1,name:$r1)"));
        assert_eq!(q.matches("nodes{number title state ").count(), 2);
        assert!(!q.contains("feat/"), "names never sit in the query text");
        assert_eq!(vars[2], ("b0".to_string(), "feat/\"q\"".to_string()));
        assert_eq!(vars.len(), 6);
        assert_eq!(q.matches('{').count(), q.matches('}').count());
    }

    const ANSWER: &str = include_str!("git_marks/graphql_answer.json");

    #[test]
    fn the_answer_picks_open_then_merged_then_closed_and_skips_forks() {
        let prs = parse_graphql(ANSWER, 4).unwrap();
        // p0: an open PR with failed checks beside an older merged one.
        assert_eq!(
            prs[0],
            Some(PrInfo {
                number: 386,
                title: "Fix the sidebar".into(),
                state: PrState::Open,
                draft: false,
                ci_failed: true
            })
        );
        // p1: only a fork's PR and a merged one: the merged one.
        assert_eq!(
            prs[1].as_ref().map(|p| (p.number, p.state)),
            Some((19, PrState::Merged))
        );
        // p2: no PR at all.
        assert_eq!(prs[2], None);
        // p3: the repo was not found (null).
        assert_eq!(prs[3], None);
    }

    #[test]
    fn a_bad_or_limited_answer_is_an_error() {
        assert_eq!(parse_graphql("not json", 1), Err(GhError::Bad));
        assert_eq!(
            parse_graphql("{\"message\":\"Bad credentials\"}", 1),
            Err(GhError::SignedOut)
        );
        assert_eq!(
            parse_graphql("{\"message\":\"Server Error\"}", 1),
            Err(GhError::Bad)
        );
        assert_eq!(
            parse_graphql(
                "{\"data\":null,\"errors\":[{\"type\":\"RATE_LIMITED\",\"message\":\"API rate limit exceeded\"}]}",
                1
            ),
            Err(GhError::RateLimited)
        );
    }

    #[test]
    fn backoff_doubles_to_the_cap_and_resets() {
        let mut b = Backoff::default();
        assert_eq!(b.delay(), GH_POLL);
        assert!(b.is_clear());
        b.failed();
        assert!(!b.is_clear());
        assert_eq!(b.delay(), GH_POLL * 2);
        b.failed();
        assert_eq!(b.delay(), GH_POLL * 4);
        for _ in 0..20 {
            b.failed();
        }
        assert_eq!(b.delay(), GH_MAX_WAIT);
        b.ok();
        assert_eq!(b.delay(), GH_POLL);
        assert!(b.is_clear());
        b.unavailable();
        assert!(!b.is_clear());
        assert_eq!(b.delay(), GH_MAX_WAIT);
    }
}
