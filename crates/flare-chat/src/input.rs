//! What a step was given ([`crate::Event::Step`]), bounded: a tool that writes a whole file sends all of it. Pure.

use serde_json::{Map, Value};

/// Most text of one step's input, names and values together.
pub const MAX: usize = 32 * 1024;
/// Most of one text when the whole is too long: the others (a path, the new text beside the old one) keep their room.
const ONE_MAX: usize = MAX / 4;
/// What a value costs beside its text.
const COST: usize = 8;

/// The tool's own fields ("file_path", "command"), for what draws the step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Input {
    pub value: Value,
    /// Something was left out of it.
    pub cut: bool,
}

impl Input {
    pub fn of(v: &Value) -> Input {
        let mut left = MAX;
        if let Some(value) = copy(v, &mut left, MAX, false) {
            return Input { value, cut: false };
        }
        let mut left = MAX;
        let value = copy(v, &mut left, ONE_MAX, true).unwrap_or_default();
        Input { value, cut: true }
    }
}

/// A copy of `v` that takes no more than `left`. Without `may_cut` nothing may go: `None` when it does not fit.
fn copy(v: &Value, left: &mut usize, one: usize, may_cut: bool) -> Option<Value> {
    if *left < COST {
        return None;
    }
    *left -= COST;
    Some(match v {
        Value::String(s) => {
            let most = one.min(*left);
            if s.len() > most && !may_cut {
                return None;
            }
            let mut at = s.len().min(most);
            while !s.is_char_boundary(at) {
                at -= 1;
            }
            *left -= at;
            Value::from(&s[..at])
        }
        Value::Array(a) => {
            let mut out = Vec::new();
            for v in a {
                match copy(v, left, one, may_cut) {
                    Some(v) => out.push(v),
                    None if may_cut => break,
                    None => return None,
                }
            }
            Value::Array(out)
        }
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                let room = left.checked_sub(k.len());
                let kept = room.and_then(|room| {
                    *left = room;
                    copy(v, left, one, may_cut)
                });
                match kept {
                    Some(v) => drop(out.insert(k.clone(), v)),
                    None if may_cut => break,
                    None => return None,
                }
            }
            Value::Object(out)
        }
        small => small.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_small_input_is_whole() {
        let v =
            json!({"file_path": "a", "edits": [{"old": "x", "n": 3, "all": true, "none": null}]});
        assert_eq!(
            Input::of(&v),
            Input {
                value: v,
                cut: false
            }
        );
    }

    #[test]
    fn a_big_one_is_cut_and_every_field_keeps_some_room() {
        let long = "\u{e6}".repeat(MAX);
        let v = json!({"old_string": long, "file_path": "C:\\a.txt", "new_string": long});
        let i = Input::of(&v);
        assert!(i.cut);
        assert_eq!(i.value["file_path"], "C:\\a.txt");
        let len = |k: &str| i.value[k].as_str().map_or(0, str::len);
        assert_eq!((len("old_string"), len("new_string")), (ONE_MAX, ONE_MAX));
        // Many small ones.
        let i = Input::of(&json!({"list": vec!["abc"; MAX]}));
        let n = i.value["list"].as_array().map_or(0, Vec::len);
        assert!(i.cut && n > 1000 && n * 3 < MAX, "{n}");
        // Many names.
        let many: Map<String, Value> = (0..MAX).map(|n| (n.to_string(), json!(n))).collect();
        let i = Input::of(&Value::Object(many));
        assert!(i.cut && i.value.to_string().len() < 2 * MAX);
    }
}
