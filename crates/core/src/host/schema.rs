use serde_json::{Value, json};

use super::{ACT, READ, Role};

const CONDUCTOR_ACTIONS: &str = " `work` launches a worker in a trusted worktree of this session under the Council \
     launch policy (Settings › Agents). Include the brief's `scope` to show Detached's \
     estimate from comparable runs. The action returns the worker's conversation id and \
     any estimate on dispatch. Read its final report through `detached_read`'s `inbox`. \
     `agent` picks the provider, model and effort of a worker or of every plan step; what \
     it leaves out comes from this chat, and another provider starts on its defaults. \
     `plugins` limits a worker or plan step to the listed plugin ids; omit it to inherit \
     this session's selection. \
     `answer` allows, once, or refuses what a worker of this chat asks permission for: \
     in Auto or Full mode the ask arrives in this chat's inbox first. \
     `loop` starts a sequential plan in a stage worktree and returns its plan id. Its \
     progress and any pause arrive as inbox reports. Use `resume_loop` to retry a paused \
     step with the same worker conversation, or with `commit` to accept a step that is \
     already done. `stop_loop` stops a plan of this session and frees its checkout. \
     `finish_session` removes this session's managed worktrees through Detached and \
     archives the session; never remove managed worktrees with git or shell commands. It \
     refuses if any worktree has uncommitted, untracked or ignored files unless `force: true` \
     is passed. The user confirms `work`, `loop`, `resume_loop`, `stop_loop` and clean \
     `finish_session` unless this chat is in Auto or Full mode; `finish_session` with \
     `force: true` and resuming after a trust checkpoint always wait for the user.";

pub(super) fn tools(role: Role) -> Value {
    let s = |d: &str| json!({"type": "string", "description": d});
    let one_of = |v: &[&str]| json!({"type": "string", "enum": v});
    let object = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    let finding = object(
        json!({"severity": one_of(&["critical", "major", "minor"]),
            "class": one_of(&["correctness", "security", "performance", "design", "docs", "tests"]),
            "title": s("One line"), "body": s("Markdown"), "fix": s("How to fix it"),
            "file": s("Relative to the tree"), "line": {"type": "integer"},
            "end_line": {"type": "integer"}, "quote": s("The code as it is at file:line"),
            "lenses": {"type": "array", "items": {"type": "string"}}}),
        &[
            "severity", "class", "title", "body", "file", "line", "quote", "lenses",
        ],
    );
    let verdict = object(
        json!({"finding": s("The finding's id"),
            "verdict": one_of(&["confirmed", "refined", "rejected", "immaterial", "pre_existing"]),
            "quote": s("The code as it is"), "body": s("Why"),
            "same_as": s("When the brief shows earlier findings: the `ref` of the one this is the \
                same issue as; left out when it is none of them")}),
        &["finding", "verdict", "quote"],
    );
    let group = object(
        json!({"ids": {"type": "array", "items": {"type": "string"},
            "description": "The findings' ids, the best-described first"}}),
        &["ids"],
    );
    let answer = |d: &str| s(&format!("The case for {d}"));
    let outcome = object(
        json!({"recommend": one_of(&["accept", "decline", "defer", "ask_author", "split", "duplicate"]),
            "accept": answer("accepting it"), "decline": answer("declining it"),
            "defer": answer("deferring it"), "ask_author": answer("asking its author first"),
            "split": answer("splitting it"), "duplicate": answer("closing it as a duplicate, and of what")}),
        &[
            "recommend",
            "accept",
            "decline",
            "defer",
            "ask_author",
            "split",
            "duplicate",
        ],
    );
    let synthesis = object(
        json!({"recommendation": s("What to do, in a sentence or two"),
            "why": s("How both cases and their rebuttals weigh")}),
        &["recommendation", "why"],
    );
    let idea = object(
        json!({"title": s("One line"), "body": s("What it is and how it would work")}),
        &["title", "body"],
    );
    let score = |d: &str| json!({"type": "integer", "minimum": 1, "maximum": 5, "description": d});
    let rank = object(
        json!({"idea": s("The idea's id"), "value": score("1 to 5, 5 the most worth"),
            "cost": score("1 to 5, 5 the most costly"), "reason": s("Why this value and cost")}),
        &["idea", "value", "cost", "reason"],
    );
    let done = object(
        json!({"nothing_found": {"type": "boolean"}, "note": s("Your case or rebuttal, or anything to add")}),
        &["nothing_found"],
    );
    let proc = object(
        json!({"op": one_of(&["start", "stop", "restart"]),
            "repo": s("The repo's path; this session's when left out"),
            "name": s("The process's name")}),
        &["op", "name"],
    );
    if role == Role::Step {
        let report = object(
            json!({"sha": s("The full stage commit SHA"), "summary": s("What changed and what you checked")}),
            &["sha", "summary"],
        );
        let ask = object(
            json!({"question": s("One question, with what you would do yourself")}),
            &["question"],
        );
        let act = object(
            json!({"action": one_of(&["proc", "report_step", "ask_lead"]),
                "args": {"anyOf": [proc, report, ask]}}),
            &["action", "args"],
        );
        return json!({"tools": [{"name": ACT, "inputSchema": act,
            "description": "Manage a defined process with proc, report the committed SHA and a summary with report_step, or put a question to the lead of the mission with ask_lead."}]});
    }
    let send = object(
        json!({"to": s("A session's id from `group`"), "text": s("The message"),
            "reply_to": s("The id of the message this answers")}),
        &["to", "text"],
    );
    let watch = object(
        json!({"repo": s("The repo's path; this session's when left out"),
            "process": s("A running process's name"),
            "pipeline": s("A pipeline's id; the branch's newest when neither is given")}),
        &[],
    );
    let council = object(
        json!({"mode": one_of(&["review", "gate", "triage", "plan-review", "dialectic", "brainstorm", "self-check"]),
            "over": {"type": "object", "description": "What the run is over, as one of: {\"branch\": {\"branch\": \"feat/x\", \
                \"base\": \"main\"}} (review, gate), {\"mr\": 7} (triage, review, gate), {\"issue\": 3} \
                (triage), {\"document\": \"PLAN.md\"} (plan-review), {\"question\": \"...\"} (dialectic, \
                brainstorm, self-check)"},
            "repo": s("The repo's path; this session's when left out"),
            "budget": {"type": "integer", "description": "Tokens after which the run pauses and asks"},
            "intent": s("The decision the run informs, e.g. \"gate before opening the MR for step 2\""),
            "focus": s("What to look for"),
            "criteria": s("Acceptance criteria to check the subject against"),
            "paths": {"type": "array", "items": {"type": "string"}, "description": "The files or folders in scope"},
            "depth": {"type": "string", "enum": ["quick", "standard", "deep"],
                "description": "quick: one finder on Sonnet at medium effort; standard (default): first two finders or given lenses at medium effort; deep: full roster at high effort; debate and triage keep all sides"},
            "lenses": {"type": "array", "items": {"type": "string"},
                "description": "Which roles sit as finders, e.g. [\"bugs\", \"docs\"]; the mode's own when left out"}}),
        &["mode", "over", "intent", "focus"],
    );
    let checkout = object(
        json!({"repo": s("The main checkout's absolute path from the workspace list"),
            "branch": s("Override the shared branch for this repo"),
            "base": s("Starting ref for a new branch; defaults to the worktree recipe or HEAD")}),
        &["repo"],
    );
    let count =
        |description: &str| json!({"type": "integer", "minimum": 0, "description": description});
    let scope = object(
        json!({"items": count("Work items"), "files": count("Files likely to change"),
            "repos": count("Repositories likely to change"), "owner_decisions": count("Decisions for the owner"),
            "fits_context": {"type": "boolean", "description": "Whether the work fits in one agent context"}}),
        &["items", "files", "repos", "owner_decisions", "fits_context"],
    );
    let assemble = object(
        json!({"branch": s("Shared branch name; defaults to the session's branch once set"),
            "repos": {"type": "array", "items": checkout,
                "description": "Repositories to add; pass [] to list the workspace's repositories"},
            "scope": scope}),
        &["repos"],
    );
    let read = object(
        json!({"query": s("A GraphQL query, such as { schema }")}),
        &["query"],
    );
    let mut read_description = String::from(
        "Reads Detached's data: its repos, their status, merge requests (with threads, pipelines \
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
         and 256 KB of result.",
    );
    if role == Role::Participant {
        let actions = [
            "report_finding",
            "report_verdict",
            "report_group",
            "report_outcome",
            "report_synthesis",
            "report_idea",
            "report_rank",
            "done",
        ];
        let args = vec![
            finding, verdict, group, outcome, synthesis, idea, rank, done,
        ];
        let act = object(
            json!({"action": one_of(&actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
            &["action", "args"],
        );
        return json!({"tools": [
            {"name": READ, "inputSchema": read, "description": read_description},
            {"name": ACT, "inputSchema": act, "description": "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings or ideas, a triage's outcome, a dialectic's synthesis, an idea, an idea's rank, or `done` at the end of the work."},
        ]});
    }
    let gate = object(
        json!({"repo": s("The scoped checkout's absolute path; this session's when left out")}),
        &[],
    );
    let title = object(
        json!({"title": s("A few words, like a task title")}),
        &["title"],
    );
    if role == Role::Worker {
        let actions = ["proc", "gate", "send", "watch", "title"];
        let args = vec![proc, gate, send, watch, title];
        let act = object(
            json!({"action": one_of(&actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
            &["action", "args"],
        );
        return json!({"tools": [
            {"name": READ, "inputSchema": read, "description": read_description},
            {"name": ACT, "inputSchema": act, "description": "`proc` starts, stops or restarts a defined process where its definition lets agents; `gate` runs a trusted checkout's agent-enabled `check` process and waits for its exit result and failure summary; `send` messages a session of this one's group; `watch` puts one message into this session's inbox when a process is ready or a pipeline ends; `title` titles this chat in Detached's lists."},
        ]});
    }
    let define = object(
        json!({"repo": s("The repo's path; this session's when left out"),
            "name": s("The process's name: letters, digits, '.', '_' or '-'"),
            "command": s("The shell command that runs it"),
            "folder": s("Where it runs, relative to the repo; the repo when left out"),
            "ready": s("A regex: the first line of output it matches makes the process ready"),
            "profile": s("The env profile it runs with")}),
        &["name", "command"],
    );
    let tracker = object(
        json!({"op": one_of(&["transition", "comment", "assign", "create"]),
            "key": s("Issue key, e.g. PROJ-123 (for transition, comment, assign)"),
            "to": s("Transition id, transition name or target status name, case-insensitive (for transition)"),
            "body": s("Comment body in Markdown (for comment)"),
            "assignee": one_of(&["me", "none"]),
            "project": s("Project key from trackerProjects (for create)"),
            "type": s("Issue type name from TrackerProject.issueTypes (for create)"),
            "summary": s("Issue summary (for create)"),
            "description": s("Issue description in Markdown (for create)")}),
        &["op"],
    );
    let jira = tracker.clone();
    let mut actions = vec![
        "report_finding",
        "report_verdict",
        "report_group",
        "report_outcome",
        "report_synthesis",
        "report_idea",
        "report_rank",
        "done",
        "proc",
        "define",
        "gate",
        "send",
        "watch",
        "council",
        "assemble",
        "title",
        "tracker",
        "jira",
    ];
    let mut args = vec![
        finding, verdict, group, outcome, synthesis, idea, rank, done, proc, define, gate, send,
        watch, council, assemble, title, tracker, jira,
    ];
    let mut act_description = String::from(
        "Reports to Detached: a finding, a verdict on a finding, a group of duplicate findings \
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
         The user confirms `council`, `assemble`, `tracker`/`jira` and a new `define` first unless this chat is in \
         Auto or Full mode; in those modes they run at once, so use them on your own whenever they \
         serve the task, without asking first. Changing a defined process, giving one a `profile` or defining `check`, \
         and a Council blocked on unaccepted agent settings wait for the user in every mode. \
         `title` titles this chat in Detached's lists; retitle it when its work changes.",
    );
    actions.push("forge");
    let forge = object(
        json!({
            "op": one_of(&[
                "open_mr", "comment", "reply", "resolve", "unresolve",
                "retry_job", "cancel_pipeline", "run_pipeline", "approve", "merge"
            ]),
            "repo": s("The repo's path; this session's when left out"),
            "mr": {"type": "integer", "description": "Merge request number"},
            "issue": {"type": "integer", "description": "Forge issue number (for comment)"},
            "thread": s("Review thread id (for reply, resolve, unresolve)"),
            "pipeline": {"type": "integer", "description": "Pipeline id"},
            "job": {"type": "integer", "description": "Job id (for retry_job)"},
            "title": s("MR title (for open_mr)"),
            "description": s("MR description (for open_mr)"),
            "target": s("Target branch (for open_mr; repo default when left out)"),
            "draft": {"type": "boolean", "description": "Open as draft (for open_mr)"},
            "body": s("Comment or reply markdown text"),
            "ref": s("Branch or tag ref (for run_pipeline; current branch when left out)"),
            "workflow": s("GitHub workflow id or name (for run_pipeline)"),
            "variables": {"type": "object", "additionalProperties": {"type": "string"},
                "description": "Pipeline variables or workflow inputs (for run_pipeline)"}
        }),
        &["op"],
    );
    args.push(forge);
    act_description.push_str(
        " `forge` runs forge ops (`open_mr`, `comment`, `reply`, `resolve`, `unresolve`, \
         `retry_job`, `cancel_pipeline`, `run_pipeline`, `approve`, `merge`) through Detached's \
         account; `open_mr` needs the branch pushed already. Ops confirm unless Auto or Full, \
         except `approve` and `merge` which wait for the user in every mode.",
    );
    if matches!(role, Role::Session | Role::Mission) {
        actions.extend([
            "work",
            "answer",
            "loop",
            "resume_loop",
            "stop_loop",
            "finish_session",
        ]);
        let agent = object(
            json!({"provider": one_of(&crate::adapters::PROVIDERS.map(|p| p.id)),
                "model": s("A model id of that provider"),
                "effort": s("A reasoning effort of that model")}),
            &[],
        );
        let request = s(
            "Optional mission request ID. Reuse it for retries; use a new ID for a distinct launch within the approved scope.",
        );
        let step = object(
            json!({"item": s("The change to make"), "check": s("The step's acceptance check"),
                "paths": {"type": "array", "items": {"type": "string"},
                    "description": "Expected changed paths, relative to the checkout, for doc lookup"}}),
            &["item", "check"],
        );
        let plugins_arg = json!({"type": "array", "items": {"type": "string"},
            "description": "Plugin ids this worker may use; defaults to this session's selection"});
        args.extend([
            object(
                json!({"repo": s("The session worktree's absolute path; this session's when left out"),
                    "brief": s("Goal, allowed changes, expected result and check"),
                    "agent": agent, "scope": scope, "requestId": request, "plugins": plugins_arg}),
                &["brief"],
            ),
            object(
                json!({"ask": s("The ask's id, from the worker's message"),
                    "allow": {"type": "boolean"},
                    "reason": s("Why not, and what to do instead; the worker reads it")}),
                &["ask", "allow"],
            ),
            object(
                json!({"repo": s("The stage worktree's absolute path"), "branch": s("Its stage branch"),
                    "steps": {"type": "array", "items": step, "minItems": 1},
                    "requestId": request,
                    "budget": {"type": "integer", "minimum": 1,
                        "description": "Reported input plus output tokens after which the plan pauses for approval"},
                    "agent": agent, "plugins": plugins_arg}),
                &["repo", "branch", "steps"],
            ),
            object(
                json!({"plan": s("The loop id"), "hint": s("Optional guidance for retrying the paused step; the summary when `commit` is given"),
                    "commit": s("Full SHA of a commit that already finishes the paused step: Detached verifies it like a reported step and goes on to the next one")}),
                &["plan"],
            ),
            object(json!({"plan": s("The loop id")}), &["plan"]),
            object(
                json!({"force": {"type": "boolean",
                    "description": "Discard uncommitted, untracked or ignored files when removing worktrees; defaults to false"}}),
                &[],
            ),
        ]);
        act_description.push_str(CONDUCTOR_ACTIONS);
    }
    if role == Role::Mission {
        actions.extend(["track", "name", "mission", "finish"]);
        args.extend([
            object(
                json!({"items": {"type": "array", "items": object(
                    json!({"id": {"type": "integer", "description": "A task's id; leave out to add one"},
                        "title": s("Required for a new task"), "done": {"type": "boolean"},
                        "by": s("Who does it: a worker id or loop:<plan id>")}), &[])},
                    "remove": {"type": "array", "items": {"type": "integer"}, "description": "Ids to remove"}}),
                &[],
            ),
            object(json!({"name": s("A few words, like a task title")}), &["name"]),
            object(json!({
                "brief": object(json!({
                    "goal": s("What the owner wants"),
                    "limits": s("What may change and what is excluded"),
                    "acceptance": s("What counts as done"),
                    "verification": s("How to check it"),
                    "playbook": s("work, brainstorm, plan-review, loop, or <plugin-id>:<name>"),
                    "decisions": {"type": "array", "items": {"type": "string"}},
                    "workers": {"type": "array", "items": {"type": "object"}, "description": "The exact work arguments for each assignment"},
                    "loops": {"type": "array", "items": {"type": "object"}, "description": "The exact loop arguments for each plan"}
                }), &[]),
                "requestApproval": {"type": "boolean", "description": "Ask the owner to agree to the current brief"}
            }), &["brief"]),
            object(
                json!({"goal": s("What the session set out to do"), "result": s("What was actually done"),
                    "checks": s("The checks run and their outcomes"), "remaining": s("Work left undone")}),
                &[],
            ),
        ]);
        act_description.push_str(
            " As the mission conductor, follow detached_read's `{ playbook(name: \"conductor\") }` \
             and use the scope the owner agreed to. Auto or Full skips eligible action confirmations. \
             The owner approves the mission scope once, in every mode: record the brief and the exact `work` and `loop` arguments with `mission` and request the approval. After it, launch what it covers at once instead of proposing it and waiting; a launch that differs from it is refused. Repeating the same launch returns its original id. Use a new `requestId` only for a distinct intended launch within that scope. `track` keeps this \
             session's task checklist: add items, tick them done, name who does one (`by`: a \
             worker id or `loop:<plan id>`), remove; returns the list. Keep it current as work \
             moves. `name` names this mission once, in place of its first prompt; the \
             owner's name stays. `finish` proposes ending this session: it opens the owner's Finish \
             work form filled with `goal`, `result`, `checks` and `remaining` and waits for the owner \
             in every mode. It answers `finished` once the owner confirms, or says that the owner declined or cancelled. Without a desktop to show the form it errors at once: report your summary instead.",
        );
        read_description.push_str(
            " As the mission conductor, follow \
             `{ playbook(name: \"conductor\") }`; recipes are in `{ playbook(name: \"cookbook\") }`. Answer a question directly when it only needs a reply. \
             Ask the owner only for goals, limits, acceptance or verification that the repos, tracker and docs do not answer. \
             Auto or Full skips eligible action confirmations. The owner approves the mission \
             scope once, in every mode; then act until the acceptance is met. Read the chosen playbook, for example `{ playbook(name: \"work\") }`. Pass `repo` with \
             a session checkout's path for its override, or omit it for the built-in.",
        );
    }
    let act = object(
        json!({"action": one_of(&actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
        &["action", "args"],
    );
    json!({"tools": [
        {"name": READ, "inputSchema": read, "description": read_description},
        {"name": ACT, "inputSchema": act, "description": act_description},
    ]})
}
