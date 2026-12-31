mod args;

use serde_json::{Value, json};

use super::{ACT, READ, Role};

const SESSION_ACTIONS: &str = " `assemble` adds repo worktrees (`repos: []` lists workspace repos); \
     `answer` allows or refuses a worker's permission ask; \
     `finish_session` ends the session once the owner says so: it stops its other agents, tasks and \
     processes, removes managed worktrees, keeps the branches and archives the session with `goal`, \
     `result`, `checks` and `remaining` as its note (refuses uncommitted work without `force: true`, \
     and while a Council or a command in a terminal runs).";

const WORKER_ACTIONS: &str = " `work` starts a worker in a trusted worktree and returns its id \
     and any estimate (final report arrives in `inbox`). Omitted `agent` fields and `plugins` \
     inherit this chat's.";

const MISSION_ACTIONS: &str = " As the mission conductor, follow `{ playbook(name: \"conductor\") }`. \
     `track` updates and returns the task list (`{}` reads it; running tasks cannot be redefined \
     and `title` is at most 80 characters); \
     `name` names the mission (and its branch once, before the first commit) as soon as the task \
     is clear (refused if the owner named the mission).";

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
     `define` creates one, or changes of it what you give (refused if its owner closed it); \
     `gate` runs `check` and returns `passed`, `exitCode`, `summary` and `logQuery`; \
     `send` messages `group`; \
     `watch` notifies `inbox` when ready or done, or cancels one with `stop`; \
     `title` titles this chat.";

const ENV_ACT: &str = " `env` makes, changes or deletes an environment of variables for a repo or, at `level` \
     workspace, for all (`repo { environments }` names them, a value is never read); a process gets it as \
     `profile` of `define`; `restart` those the answer names. Refused if the owner closed it to agents.";

const STEP_ACTS: &str = "Manage a defined process with proc, report the committed SHA and a summary with report_step, or put a question to the lead of the mission with ask_lead.";

const PARTICIPANT_ACTS: &str = "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` at the end of the work.";

const CHAT_ACTS: &str = "`proc` starts, stops or restarts a defined process; \
     `define` creates one, or changes of it what you give (both refused if its owner closed it to agents); \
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
const SESSION_LIST: &[&str] = &["assemble", "answer", "finish_session"];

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
        other => unreachable!("no such action: {other}"),
    }
}

/// The tools of `role`, with the actions of `can` alone when it is given.
pub(super) fn tools(role: Role, can: Option<&[&str]>) -> Value {
    let chat = [CHAT_ACTS, ENV_ACT, FORGE_ACTIONS].concat();
    let (mut actions, acts) = match role {
        Role::Draft => (vec![], String::new()),
        Role::Step => (STEP_LIST.to_vec(), STEP_ACTS.into()),
        Role::Participant => (REPORTS.to_vec(), PARTICIPANT_ACTS.into()),
        Role::Worker => (WORKER_LIST.to_vec(), [WORKER_ACTS, ENV_ACT].concat()),
        Role::Chat => (CHAT_LIST.to_vec(), chat),
        Role::Session => (
            [CHAT_LIST, SESSION_LIST, &["work"]].concat(),
            [&chat, SESSION_ACTIONS, WORKER_ACTIONS].concat(),
        ),
        Role::Mission => (
            [CHAT_LIST, SESSION_LIST, &["track", "name"]].concat(),
            [&chat, SESSION_ACTIONS, MISSION_ACTIONS].concat(),
        ),
    };
    actions.retain(|action| can.is_none_or(|can| can.contains(action)));
    let reads = match role {
        Role::Mission => [READS, CONDUCTOR_READS].concat(),
        _ => READS.into(),
    };
    let mut tools = vec![];
    if role != Role::Step {
        tools.push(json!({"name": READ, "inputSchema": args::read(), "description": reads}));
    }
    if !actions.is_empty() {
        let args = actions.iter().map(|action| arg_schema(action)).collect();
        let act = args::act(&actions, args);
        tools.push(json!({"name": ACT, "inputSchema": act, "description": acts}));
    }
    json!({"tools": tools})
}
