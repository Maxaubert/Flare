//! `flare-mcp --login` (rule 1604): the plugin's hooks module runs it when the person types "/login" in a Claude tab of
//! Flare. It asks the tab's Flare to start the sign-in (`accounts.login`) and prints one word the module reads:
//!
//! - Flare's answer: `opening`, `open`, `here` or `elsewhere` (`docs/surfaces/protocol.md`).
//! - `outside`: no Flare tab is there (no token, Flare has ended, or the tab is closed): the module leaves "/login" to
//!   Claude.
//! - `failed`: Flare is there and did not take it: the module says so, and nothing is signed in.
//!
//! It reads no stdin, writes no file and never sees an account.

use std::time::Duration;

use flare_ctl::{Method, code};
use serde_json::{Value, json};

use crate::{Channel, ChannelError, FlareChannel};

/// The argument.
pub const LOGIN_FLAG: &str = "--login";
/// How long Flare may take: the answer comes before the account is checked.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5);

/// The word to print.
pub fn run_login(channel: &mut dyn Channel) -> &'static str {
    match channel.call(Method::AccountsLogin, json!({})) {
        Ok(v) => match v.get("result").and_then(Value::as_str) {
            Some("opening") => "opening",
            Some("open") => "open",
            Some("here") => "here",
            Some("elsewhere") => "elsewhere",
            _ => "failed",
        },
        Err(ChannelError::NotRunning(_)) => "outside",
        Err(ChannelError::Remote { code: c, .. }) if c == code::NO_TAB => "outside",
        Err(_) => "failed",
    }
}

/// As `main` runs it.
pub fn login_main() {
    let mut channel = FlareChannel::from_env().with_timeout(LOGIN_TIMEOUT);
    println!("{}", run_login(&mut channel));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Option<Result<Value, ChannelError>>);
    impl Channel for Fake {
        fn call(&mut self, method: Method, params: Value) -> Result<Value, ChannelError> {
            assert_eq!((method, params), (Method::AccountsLogin, json!({})));
            self.0.take().expect("one call")
        }
    }

    /// Rule 1604: Flare's word is passed on; without Flare or the tab it is `outside`; any other trouble is `failed`.
    #[test]
    fn the_word_says_who_answers_the_login() {
        let ask = |r| run_login(&mut Fake(Some(r)));
        for w in ["opening", "open", "here", "elsewhere"] {
            assert_eq!(ask(Ok(json!({ "result": w }))), w);
        }
        assert_eq!(ask(Ok(json!({"result": "new"}))), "failed");
        let remote = |c: &str| {
            Err(ChannelError::Remote {
                code: c.into(),
                message: String::new(),
            })
        };
        assert_eq!(ask(remote(code::NO_TAB)), "outside");
        assert_eq!(ask(remote(code::UNAVAILABLE)), "failed");
        assert_eq!(ask(Err(ChannelError::NotRunning("x".into()))), "outside");
        assert_eq!(ask(Err(ChannelError::Failed("x".into()))), "failed");
    }
}
