mod args;

use serde_json::{Value, json};

use super::{ACT, READ, Role};

const SESSION_ACTIONS: &str = " `answer` allows, once, or refuses what a worker of this chat asks permission for: \
     in Auto or Full mode the ask arrives in this chat's inbox first. \
     `resume_loop` retries the paused step of a running plan with the same worker \
     conversation, or with `commit` accepts a step that is already done; `stop_loop` stops \
     the plan and frees its checkout. \
     `finish_session` removes this session's managed worktrees through Detached and \
     archives the session; never remove managed worktrees with git or shell commands. It \
     refuses if any worktree has uncommitted, untracked or ignored files unless `force: true` \
     is passed. Auto or Full skips eligible action confirmations; \
     `finish_session` with `force: true` and resuming after a trust checkpoint always wait \
     for the user.";

const WORKER_ACTIONS: &str = " `work` launches a worker in a trusted worktree of this session under the Council \
     launch policy. Include the brief's `scope` to show Detached's \
     estimate from comparable runs. The action returns the worker's conversation id and \
     any estimate on dispatch. Read its final report through `detached_read`'s `inbox`. \
     `agent` picks the provider, model and effort of a worker or of every plan step; what \
     it leaves out comes from this chat, and another provider starts on its defaults. \
     `plugins` limits a worker or plan step to the listed plugin ids; omit it to inherit \
     this session's selection. \
     `loop` starts a sequential plan in a stage worktree and returns its plan id. Its \
     progress and any pause arrive as inbox reports. The user confirms `work` and `loop` \
     unless this chat is in Auto or Full mode.";

const MISSION_ACTIONS: &str = " As the mission conductor, follow detached_read's `{ playbook(name: \"conductor\") }`. \
     `track` is this mission's list of tasks, and Detached runs it: a task in `next` starts by itself \
     once what it comes `after` is done and no running task changes the same `paths`, with a worker \
     in a worktree of its own off the mission's branch. Finished work is joined with the mission's \
     branch and checked; a failed check or a conflict goes back to the worker, five times at most. \
     You are woken when a worker asks, when a task is stuck and when nothing is left to start; \
     finished tasks wait for your next turn. Only you and the owner change the list; no approval \
     is needed. `track` answers with the list as it stands, and without arguments only reads it. \
     `name` names this mission once, in place of its first prompt; the \
     owner's name stays. `finish` proposes ending this session: it opens the owner's Finish \
     work form filled with `goal`, `result`, `checks` and `remaining` and waits for the owner \
     in every mode. It answers `finished` once the owner confirms, or says that the owner declined \
     or cancelled. Without a desktop to show the form it errors at once: report your summary instead.";

const CONDUCTOR_READS: &str = " As the mission conductor, follow \
             `{ playbook(name: \"conductor\") }`; recipes are in `{ playbook(name: \"cookbook\") }`. Answer a question directly when it only needs a reply. \
             Ask the owner only for what the repos, tracker and docs do not answer. \
             In Auto or Full routine work never asks. Pass `repo` with \
             a session checkout's path for its override of a playbook, or omit it for the built-in.";

const FORGE_ACTIONS: &str = " `forge` runs forge ops (`open_mr`, `comment`, `reply`, `resolve`, `unresolve`, \
         `retry_job`, `cancel_pipeline`, `run_pipeline`, `approve`, `merge`) through Detached's \
         account; `open_mr` needs the branch pushed already. Ops confirm unless Auto or Full; \
         `approve`, `merge` and a deploy wait for the user in every mode. `retry_job` needs `pipeline`.";

const READS: &str = "Reads Detached's data: its repos, their status, merge requests (with threads, pipelines \
         and paged diff), forge issues (`issue`), CI pipelines with jobs and job logs (`pipelines`), \
         tracker issues (`trackerIssue`, `trackerSearch`, `trackerProjects`, with `jiraIssue`/`jiraSearch`/`jiraProjects` aliases), \
         external docs plugins (`externalDocs`, `externalDoc`), skills, docs and defined processes with their logs, the agent sessions, \
         and this session's `inbox` and `group`. \
         Check skills for the task at hand with `{ skills(query: \"...\") { name description body files } }` \
         (or `{ skills { name source plugin description } }` to list all), and read extra files with `file(path)`. \
         Use `inboxPage` for large queues and reports. \
         A repo's `docs(query)` routes module docs by their index and searches plans and decisions \
         by text. `{ schema }` returns the schema. Recipes: `{ playbook(name: \"cookbook\") }`. \
         Queries only, without fragments, variables, directives or introspection; at most 8 deep \
         and 256 KB of result.";

const WORKER_ACTS: &str = "`proc` starts, stops or restarts a defined process where its definition lets agents: run servers and long builds this way, as they outlive a restart of this chat; `define` creates or changes one; `gate` runs a trusted checkout's agent-enabled `check` process and waits for its exit result and failure summary; `send` messages a session of this one's group; `watch` puts one message into this session's inbox when a process is ready or a pipeline ends; `title` titles this chat in Detached's lists.";

const STEP_ACTS: &str = "Manage a defined process with proc, report the committed SHA and a summary with report_step, or put a question to the lead of the mission with ask_lead.";

const PARTICIPANT_ACTS: &str = "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` at the end of the work.";

const CHAT_ACTS: &str = "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings \
         or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` \
         at the end of the work, which every turn of a council ends with; `proc` starts, stops or \
         restarts a defined process where its definition lets agents; `define` creates a repo's \
         defined process that agents may start, or changes one that already lets them; one its \
         owner keeps from agents is refused; `gate` runs a trusted checkout's agent-enabled \
         `check` process and waits for its exit result and failure summary. Use the returned \
         `logQuery` in `detached_read` for its log. `send` messages a session of \
         this one's group; `watch` puts one message into this session's inbox when a process is \
         ready or a pipeline ends; `council` starts a Council, several agents that review a branch, \
         MR, issue or document or argue a question, as the person's setting allows: it may ask them \
         first. Give the decision it informs (`intent`) and what to look for (`focus`); `depth` \
         sizes it. A run on the same head, mode, depth and lenses is reused, and the result \
         arrives in this session's inbox when the run ends: do not poll `councils`. A \
         Council's own participants cannot. `assemble` adds repositories in managed worktrees \
         to this chat's named session after the user confirms, unless this chat is in Auto or Full \
         mode. Call it with `repos: []` to list \
         its workspace's repositories. Include the proposed work's `scope` when assembling for a mission. \
         `tracker` (alias `jira`) acts on any connected issue tracker (`transition`, `comment`, `assign`, `create`) and \
         returns the issue key and new status. \
         The user confirms `council`, `assemble`, `tracker`/`jira` and `define` first unless this chat is in \
         Auto or Full mode; in those modes they run at once, so use them on your own whenever they \
         serve the task, without asking first. Giving a defined process a `profile`, stopping one this mission did not start \
         and a Council blocked on unaccepted agent settings wait for the user in every mode. \
         `title` titles this chat in Detached's lists; retitle it when its work changes.";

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
