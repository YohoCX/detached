//! The CLI's control requests to its host.

use super::*;
use crate::said::Rule;

/// The tools whose acts may be on the list of those that always ask.
const GUARDED: &str = "Bash|Monitor|PowerShell|Read|Grep|Write|Edit|MultiEdit|NotebookEdit";
/// In seconds: a hook that times out lets the call through, and the owner may be asleep.
const GUARD_WAIT: u64 = 7 * 24 * 3600;

pub(super) fn initialize(spec: &Spec) -> Value {
    let mut init = json!({"subtype": "initialize"});
    if spec.kind == Kind::Chat && spec.trusted {
        init["hooks"]["ConfigChange"] = json!([{"hookCallbackIds": ["config"]}]);
    }
    if spec.guard.is_some() {
        init["hooks"]["PreToolUse"] = json!([{
            "matcher": GUARDED, "hookCallbackIds": ["guard"], "timeout": GUARD_WAIT
        }]);
    }
    if spec.tools.is_some() {
        init["sdkMcpServers"] = json!([SERVER]);
    }
    init
}

impl Client {
    /// The CLI's own control requests: an ask, a hook, the host's tools; others it gets an error.
    pub(super) fn asked(self: &Arc<Self>, v: &Value) {
        let (rid, r) = (&v["request_id"], &v["request"]);
        let tools = self.tools.as_ref().filter(|_| r["server_name"] == SERVER);
        match (r["subtype"].as_str().unwrap_or_default(), tools) {
            ("can_use_tool", _) => self.ask(rid.clone(), r),
            ("hook_callback", _) if r["input"]["hook_event_name"] == "PreToolUse" => {
                let (me, rid, call) = (self.clone(), rid.clone(), r["input"].clone());
                thread::spawn(move || me.guarded(rid, &call));
            }
            ("hook_callback", _) => {
                let i = &r["input"];
                let change = i["hook_event_name"] == "ConfigChange";
                let block = change && BLOCKED.contains(&i["source"].as_str().unwrap_or_default());
                let reason = "Detached loads changed project settings once you trust them";
                let answer = match block {
                    true => json!({"decision": "block", "reason": reason}),
                    false => json!({}),
                };
                self.respond(rid, answer);
                if change {
                    self.update(Update::Trust);
                }
            }
            ("mcp_message", Some(tools)) => {
                let (me, rid, tools, message) = (
                    self.clone(),
                    rid.clone(),
                    tools.clone(),
                    r["message"].clone(),
                );
                let is_list = message["method"] == "tools/list";
                if is_list {
                    self.state.lock().unwrap().tools_lists += 1;
                }
                thread::spawn(move || {
                    let response = backend::with_end(&me.ended, || tools(message));
                    me.respond(&rid, json!({"mcp_response": response}));
                    if is_list {
                        let mut st = me.state.lock().unwrap();
                        st.tools_lists -= 1;
                        me.flush_reconnect(&mut st);
                    }
                });
            }
            _ => {
                let error = json!({"subtype": "error", "request_id": rid,
                    "error": "Unsupported by Detached"});
                self.send(json!({"type": "control_response", "response": error}));
            }
        }
    }

    /// Holds a tool call until the owner allows what in it is on the list.
    fn guarded(self: &Arc<Self>, rid: Value, call: &Value) {
        let (id, input) = (text(&call["tool_use_id"]), &call["tool_input"]);
        let act = Act::read(input, Path::new(&text(&call["cwd"])));
        if let Some(why) = self.guard.as_ref().and_then(|g| g.refuses(&act)) {
            return self.decide(&rid, "deny", &why);
        }
        let Some(danger) = self.guard.as_ref().and_then(|g| {
            g.begin(&id, &act);
            g.check(&id, &act)
        }) else {
            return self.respond(&rid, json!({}));
        };
        let (me, guard) = (Arc::downgrade(self), self.guard.clone());
        let ask = Ask::of(tool(&id, &text(&call["tool_name"]), input), danger);
        let reply = Reply::new(move |answer| {
            let (decision, why) = match answer {
                Answer::Allow | Answer::Answers(_) => ("allow", "The owner allowed it.".into()),
                Answer::Reject => ("deny", "The owner declined this.".into()),
                Answer::Refuse(why) => ("deny", why),
                Answer::Cancel => ("deny", "The turn was stopped.".into()),
            };
            if let Some(guard) = guard.filter(|_| decision == "allow") {
                guard.pass(&id);
            }
            if let Some(c) = me.upgrade() {
                c.decide(&rid, decision, &why);
            }
        });
        self.emit(Event::Ask(Box::new(ask), reply));
    }

    fn decide(&self, rid: &Value, decision: &str, why: &str) {
        self.respond(
            rid,
            json!({"hookSpecificOutput": {"hookEventName": "PreToolUse",
            "permissionDecision": decision, "permissionDecisionReason": why}}),
        );
    }

    fn ask(self: &Arc<Self>, rid: Value, r: &Value) {
        let (name, input) = (text(&r["tool_name"]), r["input"].clone());
        let id = r["tool_use_id"]
            .as_str()
            .map_or_else(|| text(&rid), String::from);
        let questions = match name.as_str() {
            "AskUserQuestion" => list(&input["questions"], question),
            _ => vec![],
        };
        let (key, always) = always_rule(&name, &input);
        let ask = Ask {
            tool: tool(&id, &name, &input),
            key,
            always,
            options: vec![],
            questions,
            danger: None,
        };
        let me: Weak<Client> = Arc::downgrade(self);
        let reply = Reply::new(move |a| {
            let deny = |m: &str| json!({"behavior": "deny", "message": m});
            let answer = match a {
                Answer::Allow => json!({"behavior": "allow", "updatedInput": input}),
                Answer::Answers(picked) => {
                    let mut input = input;
                    input["answers"] = json!(picked);
                    json!({"behavior": "allow", "updatedInput": input})
                }
                Answer::Reject => deny("The user declined this."),
                Answer::Refuse(why) => deny(&why),
                Answer::Cancel => {
                    json!({"behavior": "deny", "message": "The turn was stopped.", "interrupt": true})
                }
            };
            if let Some(c) = me.upgrade() {
                c.respond(&rid, answer);
            }
        });
        self.emit(Event::Ask(Box::new(ask), reply));
    }
}

pub(super) fn always_rule(name: &str, input: &Value) -> (Option<String>, Option<Rule>) {
    match name {
        "AskUserQuestion" => (None, None),
        "Bash" if input["command"].is_string() => (
            Some(json!([name, input["command"]]).to_string()),
            Some(Rule::Exact("this exact command in this session".into())),
        ),
        _ => (
            Some(canonical(json!([name, input]))),
            Some(Rule::Exact(format!(
                "this exact {} call with the same input in this session",
                tool::label(name)
            ))),
        ),
    }
}

/// `v` with its keys sorted: the app's serde_json keeps them in the CLI's order.
pub(super) fn canonical(mut v: Value) -> String {
    v.sort_all_objects();
    v.to_string()
}
