//! The file of the remembered closes (rule 2078). What the worker does with them is in `remote_link_tests.rs`, over its
//! fake host.

use super::*;

struct Nobody;

impl Connector for Nobody {
    fn connect(&self, _machine: &str) -> Result<Box<dyn Link>, LinkError> {
        Err(LinkError::Down("no route to host".into()))
    }
}

#[test]
fn the_file_reads_back_and_a_bad_or_old_entry_goes_alone() {
    let c = PendingClose {
        machine: "pc".into(),
        open_id: "o-1".into(),
        opened: false,
        at: 1000,
    };
    let one = std::slice::from_ref(&c);
    assert_eq!(parse(&to_json(one.iter()), 2000), one);
    let raw = r#"{"closes":[{"machine":"pc","open_id":"a b","at":1000},{"open_id":"o-2","at":1000},7,
        {"machine":"pc","open_id":"o-3"},{"machine":"pc","open_id":"o-1","opened":false,"at":1000}]}"#;
    assert_eq!(parse(raw, 2000), [c]);
    assert!(parse(raw, 1000 + KEPT_FOR.as_secs()).is_empty(), "too old");
    for bad in ["", "[]", "{", r#"{"closes":7}"#] {
        assert!(parse(bad, 0).is_empty(), "{bad}");
    }
}

/// A close made before the file was read joins what is in it, and a file that is not JSON is set aside, not lost.
#[test]
fn a_flush_before_the_read_keeps_what_the_file_holds() {
    let dir = tempfile::tempdir().unwrap();
    let open = || Closes::new(dir.path(), Arc::new(Nobody), Times::default());
    let a = open();
    a.add("pc", "o-1", true);
    a.flush();
    let b = open();
    b.add("pc", "o-2", true);
    b.flush();
    let c = open();
    c.load(&[]);
    let ids: Vec<String> = c.pending().into_iter().map(|c| c.open_id).collect();
    assert_eq!(ids, ["o-1", "o-2"]);

    std::fs::write(dir.path().join("remote-closes.json"), "{half").unwrap();
    let d = open();
    d.load(&[]);
    assert!(d.pending().is_empty());
    let kept = std::fs::read_to_string(dir.path().join("remote-closes.json.bad"));
    assert_eq!(kept.unwrap(), "{half");
}

#[test]
fn the_list_has_a_cap_and_the_oldest_goes_first() {
    let dir = tempfile::tempdir().unwrap();
    let c = Closes::new(dir.path(), Arc::new(Nobody), Times::default());
    for i in 0..=MAX_CLOSES {
        c.add("pc", &format!("o-{i}"), true);
    }
    let p = c.pending();
    assert_eq!(p.len(), MAX_CLOSES);
    assert_eq!(p[0].open_id, "o-1");
}
