//! Rule 1683: Claude Code 2.1.351's form, its raw output as measured (tools/question-probe, `question_form3_raw.json`),
//! fed through Flare's own terminal model reads exactly as the measured screens do (pyte's, in flare-agent's fixture):
//! the same page, tabs, options, ticks and cursor at every shot, and the same prompt kind and words.

use flare_agent::form_widget::read_form;
use flare_agent::live_prompt::live_prompt;
use flare_term::emulator::Emulator;
use serde_json::Value;

#[test]
fn flares_terminal_reads_the_measured_form_as_measured() {
    let raw: Value =
        serde_json::from_str(include_str!("fixtures/question_form3_raw.json")).unwrap();
    let screens: Value = serde_json::from_str(include_str!(
        "../../flare-agent/tests/fixtures/question_screens_measured.json"
    ))
    .unwrap();
    let cols = raw["_about"]["cols"].as_u64().unwrap() as usize;
    let rows = raw["_about"]["rows"].as_u64().unwrap() as usize;
    let text: Vec<char> = raw["raw"].as_str().unwrap().chars().collect();
    let mut marks: Vec<(&String, usize)> = raw["marks"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k, v.as_u64().unwrap() as usize))
        .collect();
    marks.sort_by_key(|(_, at)| *at);
    let mut emu = Emulator::new(cols, rows);
    let mut fed = 0;
    let mut forms = 0;
    for (name, at) in marks {
        let chunk: String = text[fed..at].iter().collect();
        emu.feed(chunk.as_bytes());
        fed = at;
        let ours = emu.watch_rows();
        let theirs: Vec<String> = screens[format!("form3/{name}")]
            .as_array()
            .unwrap_or_else(|| panic!("no measured shot {name}"))
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(read_form(&ours), read_form(&theirs), "{name}");
        let (a, b) = (live_prompt(&ours), live_prompt(&theirs));
        assert_eq!(
            a.as_ref().map(|p| (p.kind, p.text.clone(), p.rows.clone())),
            b.as_ref().map(|p| (p.kind, p.text.clone(), p.rows.clone())),
            "{name}"
        );
        forms += usize::from(read_form(&ours).is_some());
    }
    assert!(forms >= 20, "{forms} shots read as a form");
}
