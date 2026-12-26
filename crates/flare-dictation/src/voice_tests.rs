//! The Voice models page's logic: who keeps what after the update, what each chip and card shows, the drawer's keys.

use super::*;

fn now(installed: &[&str], model: &str, language: &str) -> Now {
    Now {
        installed: installed.iter().map(|s| s.to_string()).collect(),
        model: model.into(),
        language: language.into(),
        ..Now::default()
    }
}

fn ids(cards: &[Card]) -> Vec<&str> {
    cards.iter().map(|c| c.id).collect()
}

fn labels(p: &Page) -> Vec<&str> {
    p.chips.iter().map(|c| c.label).collect()
}

fn find<'a>(p: &'a Page, id: &str) -> &'a Card {
    p.cards.iter().find(|c| c.id == id).expect("the card")
}

// ---- after the update: the stored model and language, and no voices key ----

#[test]
fn a_language_and_a_whisper_model_keep_both() {
    let n = now(&["small"], "small", "no");
    assert_eq!(n.in_use().map(|(m, l)| (m.id, l)), Some(("small", "no")));
    let p = page(&n, ALL);
    assert_eq!(labels(&p), ["All", "Norwegian"]);
    assert!(p.chips[1].holds_use && !p.chips[1].on && p.chips[0].on);
    assert_eq!(
        p.status,
        "In use: **Whisper Small** for **Norwegian**. This also sets your spoken language."
    );
    assert_eq!(row_line(&n).0, "Whisper Small listens for Norwegian.");
    assert_eq!(page(&n, "no").cards[0].line, "Listens for Norwegian only");
}

#[test]
fn auto_and_a_whisper_model_keep_both() {
    let n = now(&["base"], "base", "auto");
    let p = page(&n, ALL);
    assert_eq!(labels(&p), ["All", "Auto-detect"]);
    assert_eq!(
        p.status,
        "In use: **Whisper Base** with **Auto-detect**. This also sets your spoken language."
    );
    assert_eq!(
        row_line(&n),
        ("Whisper Base listens for any language.".into(), false)
    );
}

#[test]
fn parakeet_is_under_auto_detect_whatever_language_was_picked_before() {
    let n = now(&["parakeet-v3", "base"], "parakeet-v3", "no");
    let p = page(&n, ALL);
    assert_eq!(labels(&p), ["All", "Auto-detect"]);
    // Back on Whisper from All, the language picked before is the one that comes back.
    assert_eq!(n.language_of_use("base", ALL), Some("no"));
}

#[test]
fn a_language_and_no_model_is_the_calm_page_and_the_drawer_starts_on_the_language() {
    for stored in ["", "base"] {
        // A stored model whose file is gone is the same: nothing is in use.
        let n = now(&[], stored, "no");
        let p = page(&n, ALL);
        assert!(p.empty && p.cards.is_empty() && p.status.is_empty());
        assert_eq!(labels(&p), ["All"]);
        assert!(row_line(&n).1);
        assert_eq!(Drawer::open_for(&n, None).hi, "no");
    }
    assert_eq!(Drawer::open_for(&now(&[], "", "auto"), None).hi, "");
}

#[test]
fn an_installed_model_nobody_uses_is_said_so() {
    let n = now(&["base"], "", "no");
    let p = page(&n, ALL);
    assert!(!p.empty);
    assert_eq!(p.status, "No model is in use yet. Press Use on a model.");
    assert_eq!(row_line(&n), ("Choose the model to use.".into(), true));
    assert!(find(&p, "base").can_use);
}

// ---- the stored voices ----

#[test]
fn the_voices_are_read_back_and_damage_is_left_out() {
    let mut v = Voices::default();
    v.add("no");
    v.add("auto");
    v.add("no");
    v.from.insert("base".into(), "no".into());
    assert_eq!(Voices::read(Some(&v.text())), v);
    for raw in ["", "{", "[]", "5", r#"{"added":5,"from":[]}"#] {
        assert_eq!(Voices::read(Some(raw)), Voices::default(), "{raw}");
    }
    assert_eq!(Voices::read(None), Voices::default());
    let odd = Voices::read(Some(
        r#"{"added":["zz","sv",7,"sv"],"from":{"nope":"no","base":"zz","small":"sv"}}"#,
    ));
    assert_eq!(odd.added, ["sv"]);
    assert_eq!(odd.from.len(), 1);
}

#[test]
fn the_chip_of_the_model_in_use_stays_when_another_model_is_used() {
    let n = now(&["small", "kb-whisper-small"], "small", "no");
    let v = n.voices_with("kb-whisper-small", "sv");
    assert_eq!(v.added, ["no", "sv"]);
    let n = Now {
        voices: v,
        model: "kb-whisper-small".into(),
        language: "sv".into(),
        ..n
    };
    assert_eq!(labels(&page(&n, ALL)), ["All", "Norwegian", "Swedish"]);
    // The first model still remembers nothing of its own, so on All it takes the language in force.
    assert_eq!(n.language_of_use("kb-whisper-small", ALL), Some("sv"));
}

#[test]
fn a_cancelled_download_takes_its_new_chip_away_and_no_other() {
    let mut n = now(&["parakeet-v3"], "parakeet-v3", "auto");
    n.voices = n.voices_with("kb-whisper-large", "sv");
    n.running.insert("kb-whisper-large".into(), 5);
    assert_eq!(labels(&page(&n, ALL)), ["All", "Auto-detect", "Swedish"]);
    let v = n.voices_without("kb-whisper-large");
    assert_eq!(v.added, ["auto"]);
    assert!(v.from.is_empty());
    // With another model here that knows the language the chip stays.
    n.installed.insert("base".into());
    assert_eq!(n.voices_without("kb-whisper-large").added, ["auto", "sv"]);
}

#[test]
fn a_language_can_be_removed_unless_the_model_in_use_is_for_it() {
    let mut n = now(&["base", "kb-whisper-small"], "base", "no");
    n.voices = n.voices_with("kb-whisper-small", "sv");
    assert_eq!(page(&n, "sv").removable, "Swedish");
    assert_eq!(page(&n, "no").removable, "");
    assert_eq!(page(&n, ALL).removable, "");
    assert_eq!(n.voices_without_language("sv").added, ["no"]);
    assert_eq!(n.voices_without_language("no").added, ["no", "sv"]);
    n.running.insert("kb-whisper-large".into(), 1);
    assert_eq!(
        page(&n, "sv").removable,
        "",
        "not while one downloads for it"
    );
}

// ---- the page ----

#[test]
fn a_chip_shows_its_own_models_and_changes_nothing() {
    let mut n = now(
        &[
            "base",
            "parakeet-v3",
            "nb-whisper-large",
            "kb-whisper-small",
        ],
        "nb-whisper-large",
        "no",
    );
    n.voices = n.voices_with("kb-whisper-small", "sv");
    n.voices.add("auto");
    assert_eq!(page(&n, ALL).cards.len(), 4);
    assert_eq!(ids(&page(&n, "no").cards), ["nb-whisper-large", "base"]);
    assert_eq!(ids(&page(&n, "sv").cards), ["kb-whisper-small", "base"]);
    assert_eq!(ids(&page(&n, "auto").cards), ["base", "parakeet-v3"]);
    // A chip that is not there reads as All.
    assert!(page(&n, "de").chips[0].on);
}

#[test]
fn the_model_in_use_has_the_ribbon_and_no_uninstall() {
    let mut n = now(&["base", "small"], "base", "no");
    n.voices.add("sv");
    for chip in [ALL, "no"] {
        let p = page(&n, chip);
        let c = find(&p, "base");
        assert!(c.ribbon && !c.can_use && !c.can_remove, "{chip}");
        assert_eq!(p.cards.iter().filter(|c| c.ribbon).count(), 1);
        assert!(find(&p, "small").can_remove && find(&p, "small").can_use);
    }
    // Under another chip the same model has no ribbon and can be used for that language. It still cannot go.
    let p = page(&n, "sv");
    let c = find(&p, "base");
    assert!(!c.ribbon && c.can_use && !c.can_remove);
    assert_eq!(c.line, "In use for Norwegian");
    assert_eq!(n.language_of_use("base", "sv"), Some("sv"));
}

#[test]
fn use_takes_the_chips_language_and_on_all_the_models_own() {
    let mut n = now(&["base", "parakeet-v3", "nb-whisper-small"], "", "de");
    assert_eq!(n.language_of_use("base", "fr"), Some("fr"));
    assert_eq!(n.language_of_use("base", ALL), Some("de"));
    n.voices = n.voices_with("base", "fr");
    assert_eq!(n.language_of_use("base", ALL), Some("fr"));
    assert_eq!(n.language_of_use("nb-whisper-small", ALL), Some("no"));
    assert_eq!(n.language_of_use("parakeet-v3", ALL), Some("auto"));
    assert_eq!(n.language_of_use("nope", ALL), None);
}

#[test]
fn a_download_shows_its_progress_and_a_failure_its_reason() {
    let mut n = now(&[], "", "auto");
    n.running.insert("large-v3".into(), 1_300_000_000);
    let p = page(&n, ALL);
    assert!(!p.empty);
    let c = find(&p, "large-v3");
    assert_eq!(c.state, CardState::Downloading);
    assert_eq!(c.amount, "1.3 of 3.1 GB");
    assert!((c.progress - 0.42).abs() < 0.01);
    assert!(!c.can_use && !c.can_remove && !c.can_retry);
    assert_eq!(p.status, "No model is in use yet.");
    n.running.clear();
    n.failed
        .insert("large-v3".into(), crate::store::Failure::NoSpace.text());
    let p = page(&n, ALL);
    let c = find(&p, "large-v3");
    assert!(c.warn && c.can_retry && c.state == CardState::Absent);
    assert_eq!(c.line, "There is not enough space on the disk.");
    assert_eq!(amount(120_400_000, 487_601_984), "120 of 488 MB");
    assert_eq!(amount(u64::MAX, 487_601_984), "487 of 488 MB");
}

#[test]
fn a_model_being_removed_can_do_nothing_and_is_not_in_use() {
    let mut n = now(&["base", "small"], "small", "auto");
    n.removing.insert("small".into());
    assert_eq!(n.in_use(), None);
    let c = find(&page(&n, ALL), "small").clone();
    assert_eq!(c.state, CardState::Removing);
    assert!(!c.can_use && !c.can_remove);
}

#[test]
fn the_add_card_goes_when_nothing_is_left_to_add() {
    let all: Vec<&str> = visible_models().iter().map(|m| m.id).collect();
    assert_eq!(page(&now(&all, "base", "no"), ALL).add, "");
    let n = now(&["base"], "base", "no");
    assert_eq!(page(&n, ALL).add, "For any language");
    assert_eq!(page(&n, "no").add, "For Norwegian");
    assert_eq!(page(&n, ALL).foot, "148 MB on disk.");
}

// ---- the models of a language ----

#[test]
fn a_model_shows_only_where_it_can_be_used() {
    let of = |l: &str| -> Vec<&str> { models_for(l).iter().map(|m| m.id).collect() };
    for l in LANGUAGES.iter().map(|l| l.0) {
        let v = of(l);
        assert_eq!(v.contains(&"parakeet-v3"), l == AUTO, "{l}");
        assert_eq!(v.iter().any(|m| m.starts_with("nb-")), l == "no", "{l}");
        assert_eq!(v.iter().any(|m| m.starts_with("kb-")), l == "sv", "{l}");
        assert!(v.contains(&"base") && v.contains(&"large-v3"), "{l}");
        assert!(!v.contains(&"tiny"));
        assert!(v.contains(&best_for(l, true)) && v.contains(&best_for(l, false)));
    }
    assert_eq!(of(ALL).len(), visible_models().len());
}

#[test]
fn the_best_for_this_pc_is_first() {
    assert_eq!(best_for("no", true), "nb-whisper-large");
    assert_eq!(best_for("no", false), "nb-whisper-base");
    assert_eq!(best_for("sv", true), "kb-whisper-large");
    assert_eq!(best_for("sv", false), "kb-whisper-small");
    assert_eq!(best_for("de", true), "large-v3-turbo");
    assert_eq!(best_for(AUTO, false), "base");
    for gpu in [true, false] {
        for l in LANGUAGES.iter().map(|l| l.0) {
            assert_eq!(ranked(l, gpu)[0].id, best_for(l, gpu), "{l} {gpu}");
        }
    }
    let v: Vec<&str> = ranked("no", false).iter().map(|m| m.id).collect();
    assert_eq!(
        v,
        [
            "nb-whisper-base",
            "nb-whisper-small",
            "nb-whisper-large",
            "nb-whisper-medium",
            "base",
            "small",
            "large-v3",
            "large-v3-turbo"
        ]
    );
}

#[test]
fn a_speed_word_comes_from_the_catalogue_and_the_gpu() {
    let s = |id: &str, gpu| speed(model(id).unwrap(), gpu);
    for m in visible_models() {
        assert_eq!(speed(m, true), Speed::Fast, "{}", m.id);
        assert_eq!(speed(m, false) == Speed::Slow, m.needs_gpu, "{}", m.id);
    }
    assert_eq!(s("base", false), Speed::Fast);
    assert_eq!(s("nb-whisper-base", false), Speed::Fast);
    assert_eq!(s("parakeet-v3", false), Speed::Fast);
    assert_eq!(s("small", false), Speed::Slower);
    assert_eq!(s("kb-whisper-small", false), Speed::Slower);
}

/// Rule 1841: the words name the computer they run on.
#[test]
fn a_speed_word_names_this_computer() {
    let (here, other) = if cfg!(target_os = "macos") {
        ("this Mac", "PC")
    } else {
        ("this PC", "Mac")
    };
    for s in [Speed::Fast, Speed::Slower] {
        assert!(s.text().ends_with(here), "{}", s.text());
        assert!(!s.text().contains(other), "{}", s.text());
    }
}

// ---- the search ----

#[test]
fn a_language_is_found_by_either_name() {
    let f = |q: &str| find_languages(q).codes;
    assert_eq!(f("nor"), ["no"]);
    assert_eq!(f("NORSK"), ["no"]);
    assert_eq!(f("francais"), ["fr"]);
    assert_eq!(f("Türk"), ["tr"]);
    assert_eq!(f("日本"), ["ja"]);
    assert_eq!(f("русс"), ["ru"]);
    assert_eq!(f("auto"), ["auto"]);
    assert_eq!(f("").len(), LANGUAGES.len());
    assert_eq!(f("  ")[0], AUTO);
    // Names that start with the text come first: Danish before Indonesian for "da".
    assert_eq!(f("da")[0], "da");
    assert!(!find_languages("da").none);
    let none = find_languages("klingon");
    assert!(none.none);
    assert_eq!(none.codes, [AUTO]);
}

#[test]
fn every_language_but_english_has_its_own_name_once() {
    for (code, _) in LANGUAGES.iter().filter(|l| l.0 != AUTO && l.0 != "en") {
        assert_eq!(
            OWN_NAMES.iter().filter(|o| o.0 == *code).count(),
            1,
            "{code}"
        );
    }
    assert_eq!(OWN_NAMES.len(), LANGUAGES.len() - 2);
}

// ---- the drawer ----

#[test]
fn the_drawer_goes_from_a_language_to_its_models_and_back() {
    let n = Now {
        gpu: true,
        ..Now::default()
    };
    let mut d = Drawer::open_for(&n, None);
    let v = d.view(&n);
    assert!(!v.model_step);
    assert_eq!(v.languages[0].id, AUTO);
    assert_eq!(v.languages.len(), LANGUAGES.len());
    assert_eq!((v.enter, v.escape), ("", "Close"));
    d.search("nor");
    assert_eq!(d.hi, "no");
    assert_eq!(d.view(&n).escape, "Clear");
    assert_eq!(d.key(&n, "Enter"), Act::None);
    let v = d.view(&n);
    assert!(v.model_step);
    assert_eq!(v.language, "Norwegian");
    assert_eq!(v.cards[0].id, "nb-whisper-large");
    assert!(v.cards[0].best);
    assert_eq!(v.cards.iter().filter(|c| c.best).count(), 1);
    assert_eq!(
        v.cards
            .iter()
            .filter(|c| !c.heading.is_empty())
            .map(|c| c.heading.as_str())
            .collect::<Vec<_>>(),
        ["Also know Norwegian"]
    );
    assert_eq!((v.enter, v.escape), ("Download", "Back"));
    assert_eq!(d.key(&n, "Escape"), Act::None);
    assert_eq!((d.step, d.hi.as_str()), (Step::Language, "no"));
    assert_eq!(d.key(&n, "Escape"), Act::Close);
}

#[test]
fn the_drawer_downloads_waits_and_then_uses() {
    let mut n = Now::default();
    let mut d = Drawer::open_for(&n, Some("no"));
    assert!(d.direct);
    assert_eq!(d.view(&n).escape, "Close");
    let id = "nb-whisper-base".to_string();
    let lang = "no".to_string();
    assert_eq!(
        d.key(&n, "Enter"),
        Act::Download {
            id: id.clone(),
            lang: lang.clone()
        }
    );
    n.running.insert(id.clone(), 0);
    assert_eq!(d.key(&n, "Enter"), Act::None, "one download, not two");
    assert_eq!(
        d.view(&n).message,
        "You can close this. The download goes on."
    );
    n.running.clear();
    n.installed.insert(id.clone());
    let v = d.view(&n);
    assert_eq!(v.message, "**NB-Whisper Base is ready.** Press Use.");
    assert_eq!(v.enter, "Use");
    assert_eq!(
        d.key(&n, "Enter"),
        Act::Use {
            id: id.clone(),
            lang
        }
    );
    n.model = id.clone();
    n.language = "no".into();
    assert_eq!(d.view(&n).cards[0].state, CardState::InUse);
    assert_eq!(d.press(&n, &id), Act::None);
}

#[test]
fn a_model_in_use_for_another_language_can_be_used_for_this_one() {
    let n = now(&["base"], "base", "no");
    let mut d = Drawer::open_for(&n, Some("de"));
    let v = d.view(&n);
    let c = v.cards.iter().find(|c| c.id == "base").unwrap();
    assert!(c.can_use && c.state == CardState::Ready);
    assert_eq!(
        d.press(&n, "base"),
        Act::Use {
            id: "base".into(),
            lang: "de".into()
        }
    );
    // A model that does not know the language is nobody's.
    assert_eq!(d.press(&n, "parakeet-v3"), Act::None);
}

#[test]
fn the_arrows_stop_at_the_ends() {
    let n = Now::default();
    let mut d = Drawer::open_for(&n, None);
    d.key(&n, "Down");
    assert_eq!(d.hi, AUTO);
    d.key(&n, "Up");
    assert_eq!(d.hi, AUTO);
    d.hi.clear();
    d.key(&n, "Up");
    assert_eq!(d.hi, "vi");
    d.key(&n, "Down");
    assert_eq!(d.hi, "vi");
    d.search("klingon");
    assert_eq!(
        d.view(&n).none,
        "No language called \"klingon\". Auto-detect may still hear it."
    );
    assert_eq!(d.hi, AUTO);
}

/// Rule 1741: no comma and no dash in a sub text.
#[test]
fn the_page_says_nothing_with_a_comma_or_a_dash() {
    let mut texts: Vec<String> = vec![AUTO_SUB.into()];
    for s in [Speed::Fast, Speed::Slower, Speed::Slow] {
        texts.push(s.text().into());
    }
    for (inst, m, l) in [
        (vec![], "", "no"),
        (vec!["base"], "", "no"),
        (vec!["base"], "base", "auto"),
        (vec!["large-v3-turbo"], "large-v3-turbo", "id"),
    ] {
        let n = now(&inst, m, l);
        texts.push(row_line(&n).0);
        let p = page(&n, ALL);
        texts.extend([p.status, p.add, p.foot]);
        texts.extend(
            p.cards
                .iter()
                .flat_map(|c| [c.line.clone(), c.languages.clone()]),
        );
        texts.push(Drawer::open_for(&n, Some("no")).view(&n).message);
    }
    for t in texts {
        assert!(!t.contains([',', '\u{2013}', '\u{2014}']), "{t}");
    }
}
