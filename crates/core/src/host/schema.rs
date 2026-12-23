mod args;

use serde_json::{Value, json};

use super::{ACT, READ, Role};

const SESSION_ACTIONS: &str = " `answer` allows or refuses a worker's permission ask; \
     `resume_loop` retries a paused plan step, or with `commit` verifies and accepts a finished one; \
     `stop_loop` stops a plan and frees its checkout; \
     `finish_session` removes managed worktrees and archives the session (refuses dirty, untracked \
     or ignored files without `force: true`).";

const WORKER_ACTIONS: &str = " `work` starts a worker in a trusted worktree and returns its id \
     and any estimate (final report arrives in `inbox`); \
     `loop` starts a sequential plan in a stage worktree and returns its plan id (progress and \
     pauses arrive in `inbox`). Omitted `agent` fields and `plugins` inherit this chat's.";

const MISSION_ACTIONS: &str = " As the mission conductor, follow `{ playbook(name: \"conductor\") }`. \
     `track` updates and returns the task list (`{}` reads it; running tasks cannot be redefined \
     and `title` is at most 80 characters); \
     `name` names the mission once (refused if the owner named it); \
     `finish` opens the owner's Finish form with `goal`, `result`, `checks` and `remaining` and \
     returns `finished` or declined/cancelled (errors without a desktop).";

const CONDUCTOR_READS: &str = " As the mission conductor, follow `{ playbook(name: \"conductor\") }`; \
     pass `repo` for a checkout's override, or omit it for the built-in.";

const FORGE_ACTIONS: &str = " `forge` runs `open_mr` (branch must be pushed), `comment`, `reply`, \
     `resolve`, `unresolve`, `retry_job` (needs `pipeline`), `cancel_pipeline`, `run_pipeline`, \
     `approve` or `merge`.";

const READS: &str = "GraphQL reads of Detached's data: `workspace`, `repo` (status, diff, log, \
     search, `mrs`/`mr`, `issue`, `pipelines`, `docs(query)`, `skills`, `processes`), `agents`, \
     `sessions`, `councils`, `inbox`/`inboxPage`, `group`, `trackerIssue`/`trackerSearch`/`trackerProjects` \
     (`jira*` aliases), `externalDocs`/`externalDoc`, `skills(query: \"...\")` and `usage`. \
     `{ schema }` lists every field; recipes: `{ playbook(name: \"cookbook\") }`. Queries only \
     (no fragments, variables, directives or introspection); max depth 8, 256 KB result.";

const WORKER_ACTS: &str = "`proc` starts, stops or restarts an agent-enabled process; \
     `define` creates or replaces one (refused if owner-locked); \
     `gate` runs `check` and returns `passed`, `exitCode`, `summary` and `logQuery`; \
     `send` messages `group`; \
     `watch` notifies `inbox` when ready or done; \
     `title` titles this chat.";

const STEP_ACTS: &str = "Manage a defined process with proc, report the committed SHA and a summary with report_step, or put a question to the lead of the mission with ask_lead.";

const PARTICIPANT_ACTS: &str = "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` at the end of the work.";

const CHAT_ACTS: &str = "Council reports (`report_finding`, `report_verdict`, `report_group`, \
     `report_outcome`, `report_synthesis`, `report_idea`, `report_rank`, `done`); \
     `proc` starts, stops or restarts an agent-enabled defined process; \
     `define` creates or replaces one (refused when its owner keeps it from agents); \
     `gate` runs a trusted checkout's `check` process and returns `passed`, `exitCode`, `summary` \
     and `logQuery` for `detached_read`; \
     `send` messages a session of `group`; \
     `watch` posts one inbox message when a process is ready or a pipeline ends; \
     `council` starts a Council (same head, mode, depth and lenses are reused; result arrives in \
     `inbox`; participants are refused); \
     `assemble` adds repo worktrees (`repos: []` lists workspace repos); \
     `tracker` (alias `jira`) runs `transition`, `comment`, `assign` or `create` and returns `key` \
     and `status`; \
     `title` titles this chat.";

const REPORTS: [&str; 8] = [
    "report_finding",
    "report_verdict",
    "report_group",
    "report_outcome",
    "report_synthesis",
    "report_idea",
    "report_rank",
    "done",
];

fn reports() -> Vec<Value> {
    vec![
        args::finding(),
        args::verdict(),
        args::group(),
        args::outcome(),
        args::synthesis(),
        args::idea(),
        args::rank(),
        args::done(),
    ]
}

pub(super) fn tools(role: Role) -> Value {
    match role {
        Role::Step => step(),
        Role::Participant => listed(READS, PARTICIPANT_ACTS, args::act(&REPORTS, reports())),
        Role::Worker => worker(),
        Role::Chat | Role::Session | Role::Mission => chat(role),
    }
}

fn listed(reads: &str, acts: &str, act: Value) -> Value {
    json!({"tools": [
        {"name": READ, "inputSchema": args::read(), "description": reads},
        {"name": ACT, "inputSchema": act, "description": acts},
    ]})
}

fn step() -> Value {
    let act = args::object(
        json!({"action": args::one_of(&["proc", "report_step", "ask_lead"]),
            "args": {"anyOf": [args::proc(), args::report(), args::ask_lead()]}}),
        &["action", "args"],
    );
    json!({"tools": [{"name": ACT, "inputSchema": act, "description": STEP_ACTS}]})
}

fn worker() -> Value {
    let actions = ["proc", "define", "gate", "send", "watch", "title"];
    let args = vec![
        args::proc(),
        args::define(),
        args::gate(),
        args::send(),
        args::watch(),
        args::title(),
    ];
    listed(READS, WORKER_ACTS, args::act(&actions, args))
}

fn chat(role: Role) -> Value {
    let mut actions = REPORTS.to_vec();
    actions.extend([
        "proc", "define", "gate", "send", "watch", "council", "assemble", "title", "tracker",
        "jira", "forge",
    ]);
    let mut args = reports();
    args.extend([
        args::proc(),
        args::define(),
        args::gate(),
        args::send(),
        args::watch(),
        args::council(),
        args::assemble(),
        args::title(),
        args::tracker(),
        args::tracker(),
        args::forge(),
    ]);
    let mut reads = READS.to_owned();
    let mut acts = [CHAT_ACTS, FORGE_ACTIONS].concat();
    if matches!(role, Role::Session | Role::Mission) {
        actions.extend(["answer", "resume_loop", "stop_loop", "finish_session"]);
        args.extend([
            args::answer(),
            args::resume_loop(),
            args::stop_loop(),
            args::finish_session(),
        ]);
        acts.push_str(SESSION_ACTIONS);
    }
    if role == Role::Session {
        actions.extend(["work", "loop"]);
        args.extend([args::work(), args::run_loop()]);
        acts.push_str(WORKER_ACTIONS);
    } else if role == Role::Mission {
        actions.extend(["track", "name", "finish"]);
        args.extend([args::track(), args::name(), args::finish()]);
        acts.push_str(MISSION_ACTIONS);
        reads.push_str(CONDUCTOR_READS);
    }
    listed(&reads, &acts, args::act(&actions, args))
}
