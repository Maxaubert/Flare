//! The control channel's half of the browser panel in remote tabs, on the host: which calls of a hidden session's agent
//! go to the computer that shows the session, and the three methods that computer takes and answers them with
//! ([`crate::remote_web`] keeps the calls).
//!
//! Only a call with the agent's own grant goes there. A plugin that names the tab hears what it always heard, or it
//! would learn that the session exists (rule 1306). While no viewer said `remote.web.ready` for the tab, every call goes
//! on to the window's refusal (rule 1302).
//!
//! The checks here give the agent a quick answer. They guard nothing: the viewer checks each call again itself.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Instant;

use flare_ctl::remote::{WEB_ID_MAX, WEB_PARAMS_MAX};
use flare_ctl::{CallContext, CtlError, Grant, Method, code};
use serde_json::{Map, Value, json};

use super::{
    AppDispatcher, STOP_SLICE, agent_op, count_param, nav_param, only_fields, open_param,
    point_req, remote_tab, str_param,
};

/// The params of a call as the viewer gets them, once they pass the checks a call on this screen gets: the fields the
/// method takes and no other, so nothing else of this computer leaves it. None for a method that stays here.
fn web_params(method: Method, params: &Value) -> Option<Result<Value, CtlError>> {
    let (fields, check): (&[&str], fn(Method, &Value) -> Result<(), CtlError>) = match method {
        Method::BrowserOpen => (&["url"], |_, p| open_param(p).map(drop)),
        Method::BrowserNavigate => (&["url", "action", "size", "rotated"], |_, p| {
            nav_param(p).map(drop)
        }),
        Method::BrowserPoint => (&["ref", "x", "y", "label", "clear"], |_, p| {
            point_req(p).map(drop)
        }),
        Method::BrowserLook => (&[], |m, p| agent_op(m, p).map(drop)),
        Method::BrowserClick => (&["ref", "x", "y", "button", "double"], |m, p| {
            agent_op(m, p).map(drop)
        }),
        Method::BrowserType => (&["text", "ref"], |m, p| agent_op(m, p).map(drop)),
        Method::BrowserPress => (&["key", "modifiers"], |m, p| agent_op(m, p).map(drop)),
        Method::BrowserScroll => (&["dx", "dy", "ref"], |m, p| agent_op(m, p).map(drop)),
        Method::BrowserWait => (&["text", "selector", "ms", "timeout_ms"], |m, p| {
            agent_op(m, p).map(drop)
        }),
        Method::BrowserEval => (&["expression"], |m, p| agent_op(m, p).map(drop)),
        Method::PanelClose => (&[], |_, _| Ok(())),
        // `browser_state` only. The hooks' own `panel.state` and their question for what the person marked stay here.
        Method::PanelState
            if params["tool"].as_bool() == Some(true)
                && params["context"].as_bool() != Some(true) =>
        {
            (&["tool"], |_, _| Ok(()))
        }
        _ => return None,
    };
    Some(check(method, params).and_then(|()| {
        let kept: Map<String, Value> = fields
            .iter()
            .filter_map(|k| Some(((*k).to_string(), params.get(*k)?.clone())))
            .filter(|(_, v)| !v.is_null())
            .collect();
        let kept = Value::Object(kept);
        if kept.to_string().len() > WEB_PARAMS_MAX {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "the call's fields are too long",
            ));
        }
        Ok(kept)
    }))
}

impl AppDispatcher {
    /// Hands an agent's browser call to the viewer that shows its hidden session, and waits for the answer. None when
    /// the call stays here: another caller, another method, or no viewer that takes calls for this tab.
    pub(super) fn forward_web(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Option<Result<Value, CtlError>> {
        let web = self.remote.as_ref()?.web();
        let Grant::Agent { eval } = ctx.grant else {
            return None;
        };
        let tab = ctx.tab.as_deref()?;
        // This computer's own switch for scripts. The channel asked it already.
        if (method == Method::BrowserEval && !eval) || !web.is_ready(tab) {
            return None;
        }
        let params = match web_params(method, params)? {
            Ok(p) => p,
            Err(e) => return Some(Err(e)),
        };
        // None when the viewer went since: the call goes on as if it had never been there.
        let call = match web.submit(tab, method, params, Instant::now())? {
            Ok(c) => c,
            Err(e) => return Some(Err(e)),
        };
        loop {
            // sync-ok: the agent call's own worker waits for the viewer, never the UI thread; `settle` ends the wait
            match call.answer.recv_timeout(STOP_SLICE) {
                Ok(answer) => return Some(answer),
                Err(RecvTimeoutError::Disconnected) => {
                    return Some(Err(CtlError::new(code::INTERNAL, "the call was dropped")));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            let why = if self.stopping.load(Ordering::SeqCst) {
                "Flare is shutting down"
            } else if ctx.cancel.is_set() {
                "the caller went away"
            } else {
                web.settle(tab, Instant::now());
                continue;
            };
            web.cancel(tab, &call.id);
            return Some(Err(CtlError::new(code::UNAVAILABLE, why)));
        }
    }

    /// `remote.web.ready`, `remote.web.take` and `remote.web.answer`, for the connection that follows the tab.
    pub(super) fn remote_web_call(
        &self,
        host: &Arc<crate::remote_host::RemoteHost>,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m);
        let fields: &[&str] = match method {
            Method::RemoteWebReady => &["tab", "on"],
            Method::RemoteWebTake => &["tab"],
            _ => &["tab", "id", "part", "parts", "text"],
        };
        only_fields(params, fields, method.name())?;
        let tab = remote_tab(params)?;
        match method {
            Method::RemoteWebReady => {
                let on = params
                    .get("on")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| bad("on is true or false"))?;
                if !on {
                    host.web().unbind(&tab, ctx.conn);
                } else if !host.web_ready(&tab, ctx.conn) {
                    return Err(CtlError::new(
                        code::NO_TAB,
                        "that tab is not followed: send remote.attach first",
                    ));
                }
                Ok(json!({"tab": tab, "on": on}))
            }
            Method::RemoteWebTake => {
                let calls: Vec<Value> = host
                    .web()
                    .take(&tab, ctx.conn, Instant::now())?
                    .into_iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "method": c.method,
                            "params": c.params,
                            "left_ms": c.left_ms,
                        })
                    })
                    .collect();
                Ok(json!({"tab": tab, "calls": calls}))
            }
            _ => {
                let id = str_param(params, "id")?
                    .filter(|i| !i.is_empty() && i.len() <= WEB_ID_MAX)
                    .ok_or_else(|| bad("id is the id of a call remote.web.take gave"))?;
                let part = count_param(params, "part", true)?.unwrap_or(0);
                let parts = count_param(params, "parts", true)?.unwrap_or(0);
                let text = str_param(params, "text")?.ok_or_else(|| bad("text is required"))?;
                let wanted = host.web().answer(
                    &tab,
                    ctx.conn,
                    id,
                    part,
                    parts,
                    text.to_string(),
                    Instant::now(),
                )?;
                Ok(json!({"tab": tab, "id": id, "wanted": wanted}))
            }
        }
    }
}
