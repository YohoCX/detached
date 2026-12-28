mod args;

use serde_json::{Value, json};

use super::{ACT, READ, Role};

const SESSION_ACTIONS: &str = " `answer` allows or refuses a worker's permission ask; \
     `finish_session` ends the session once the owner says so: it removes managed worktrees, keeps \
     the branches and archives the session with `goal`, `result`, `checks` and `remaining` as its \
     note (refuses dirty, untracked or ignored files without `force: true`).";

const WORKER_ACTIONS: &str = " `work` starts a worker in a trusted worktree and returns its id \
     and any estimate (final report arrives in `inbox`). Omitted `agent` fields and `plugins` \
     inherit this chat's.";

const MISSION_ACTIONS: &str = " As the mission conductor, follow `{ playbook(name: \"conductor\") }`. \
     `track` updates and returns the task list (`{}` reads it; running tasks cannot be redefined \
     and `title` is at most 80 characters); \
     `name` names the mission and its branch once, as soon as the task is clear and before the first \
     commit (refused if the owner named them).";

const CONDUCTOR_READS: &str = " As the mission conductor, follow `{ playbook(name: \"conductor\") }`; \
     pass `repo` for a checkout's override, or omit it for the built-in.";

const FORGE_ACTIONS: &str = " `forge` runs `open_mr` (branch must be pushed), `set_draft`, \
     `close_mr`, `reopen_mr`, `comment`, `reply`, `resolve`, `unresolve`, `retry_job` (needs \
     `pipeline`), `cancel_pipeline`, `run_pipeline`, `approve` or `merge`.";

const READS: &str = "GraphQL reads of Detached's data: `workspace`, `repo` (status, diff, log, \
     search, `mrs`/`mr`, `issue`, `pipelines`, `docs(query)`, `skills`, `processes`), `agents`, \
     `sessions`, `councils`, `inbox`/`inboxPage`, `group`, `watches`, `trackerIssue`/`trackerSearch`/`trackerProjects` \
     (`jira*` aliases), `externalDocs`/`externalDoc`, `skills(query: \"...\")` and `usage`. \
     `{ schema }` lists every field; recipes: `{ playbook(name: \"cookbook\") }`. Queries only \
     (no fragments, variables, directives or introspection); max depth 8, 256 KB result.";

const WORKER_ACTS: &str = "`proc` starts, stops or restarts a defined process; \
     `define` creates or replaces one (refused if its owner closed it); \
     `gate` runs `check` and returns `passed`, `exitCode`, `summary` and `logQuery`; \
     `send` messages `group`; \
     `watch` notifies `inbox` when ready or done, or cancels one with `stop`; \
     `title` titles this chat.";

const ENV_ACT: &str = " `env` makes, changes or deletes an environment of variables for a repo or, at `level` \
     workspace, for all (`repo { environments }` names them, a value is never read); a process gets it as \
     `profile` of `define`; `restart` those the answer names. Refused if the owner closed it to agents.";

const STEP_ACTS: &str = "Manage a defined process with proc, report the committed SHA and a summary with report_step, or put a question to the lead of the mission with ask_lead.";

const PARTICIPANT_ACTS: &str = "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` at the end of the work.";

const ASSEMBLE_ACTION: &str =
    " `assemble` adds repo worktrees (`repos: []` lists workspace repos).";

const CHAT_ACTS: &str = "`proc` starts, stops or restarts a defined process; \
     `define` creates or replaces one (both refused if its owner closed it to agents); \
     `gate` runs the `check` process where agents may work and returns `passed`, `exitCode`, `summary` \
     and `logQuery` for `detached_read`; \
     `send` messages a session of `group`; \
     `watch` posts one inbox message when a process is ready or a pipeline ends, or cancels one with `stop`; \
     `council` starts a Council (same head, mode, depth, lenses and participants are reused; result arrives in \
     `inbox`; participants are refused); \
     `tracker` (alias `jira`) runs `transition`, `comment`, `assign` or `create` and returns `key` \
     and `status`; \
     `title` titles this chat.";

const REPORTS: &[&str] = &[
    "report_finding",
    "report_verdict",
    "report_group",
    "report_outcome",
    "report_synthesis",
    "report_idea",
    "report_rank",
    "done",
];

const WORKER_LIST: &[&str] = &["proc", "define", "env", "gate", "send", "watch", "title"];
const STEP_LIST: &[&str] = &["proc", "report_step", "ask_lead"];
const CHAT_LIST: &[&str] = &[
    "proc", "define", "env", "gate", "send", "watch", "council", "title", "tracker", "jira",
    "forge",
];
const SESSION_LIST: &[&str] = &[
    "proc",
    "define",
    "env",
    "gate",
    "send",
    "watch",
    "council",
    "assemble",
    "title",
    "tracker",
    "jira",
    "forge",
    "answer",
    "finish_session",
    "work",
];
const MISSION_LIST: &[&str] = &[
    "proc",
    "define",
    "env",
    "gate",
    "send",
    "watch",
    "council",
    "assemble",
    "title",
    "tracker",
    "jira",
    "forge",
    "answer",
    "finish_session",
    "track",
    "name",
];

fn arg_schema(action: &str) -> Value {
    match action {
        "report_finding" => args::finding(),
        "report_verdict" => args::verdict(),
        "report_group" => args::group(),
        "report_outcome" => args::outcome(),
        "report_synthesis" => args::synthesis(),
        "report_idea" => args::idea(),
        "report_rank" => args::rank(),
        "done" => args::done(),
        "proc" => args::proc(),
        "define" => args::define(),
        "env" => args::env(),
        "gate" => args::gate(),
        "send" => args::send(),
        "watch" => args::watch(),
        "council" => args::council(),
        "assemble" => args::assemble(),
        "title" => args::title(),
        "tracker" | "jira" => args::tracker(),
        "forge" => args::forge(),
        "answer" => args::answer(),
        "finish_session" => args::finish_session(),
        "work" => args::work(),
        "track" => args::track(),
        "name" => args::name(),
        "report_step" => args::report(),
        "ask_lead" => args::ask_lead(),
        other => unreachable!("unknown action schema: {other}"),
    }
}

#[cfg(test)]
pub(super) fn tools(role: Role) -> Value {
    tools_for(role, None)
}

pub(super) fn tools_for(role: Role, can: Option<&[&str]>) -> Value {
    let base = match role {
        Role::Draft => &[][..],
        Role::Step => STEP_LIST,
        Role::Participant => REPORTS,
        Role::Worker => WORKER_LIST,
        Role::Chat => CHAT_LIST,
        Role::Session => SESSION_LIST,
        Role::Mission => MISSION_LIST,
    };
    let actions: Vec<&str> = base
        .iter()
        .copied()
        .filter(|a| can.is_none_or(|c| c.contains(a)))
        .collect();
    if role == Role::Step {
        let tools = if actions.is_empty() {
            vec![]
        } else {
            let args = actions.iter().map(|a| arg_schema(a)).collect();
            vec![
                json!({"name": ACT, "inputSchema": args::act(&actions, args), "description": STEP_ACTS}),
            ]
        };
        return json!({"tools": tools});
    }
    let mut reads = READS.to_owned();
    if role == Role::Mission {
        reads.push_str(CONDUCTOR_READS);
    }
    let read_tool = json!({"name": READ, "inputSchema": args::read(), "description": reads});
    if actions.is_empty() {
        return json!({"tools": [read_tool]});
    }
    let mut acts = match role {
        Role::Participant => PARTICIPANT_ACTS.to_owned(),
        Role::Worker => [WORKER_ACTS, ENV_ACT].concat(),
        Role::Chat | Role::Session | Role::Mission => [CHAT_ACTS, ENV_ACT, FORGE_ACTIONS].concat(),
        Role::Draft | Role::Step => String::new(),
    };
    if actions.contains(&"assemble") {
        acts.push_str(ASSEMBLE_ACTION);
    }
    if matches!(role, Role::Session | Role::Mission) {
        acts.push_str(SESSION_ACTIONS);
    }
    if role == Role::Session {
        acts.push_str(WORKER_ACTIONS);
    } else if role == Role::Mission {
        acts.push_str(MISSION_ACTIONS);
    }
    let args = actions.iter().map(|a| arg_schema(a)).collect();
    json!({"tools": [
        read_tool,
        {"name": ACT, "inputSchema": args::act(&actions, args), "description": acts},
    ]})
}
