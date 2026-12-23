use serde_json::{Value, json};

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

pub(super) fn one_of(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}

pub(super) fn object(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

/// The tool that acts, of the named actions with their arguments.
pub(super) fn act(actions: &[&str], args: Vec<Value>) -> Value {
    object(
        json!({"action": one_of(actions), "args": {"anyOf": args, "description": "The action's arguments"}}),
        &["action", "args"],
    )
}

pub(super) fn finding() -> Value {
    object(
        json!({"severity": one_of(&["critical", "major", "minor"]),
            "class": one_of(&["correctness", "security", "performance", "design", "docs", "tests"]),
            "title": text("One line"), "body": text("Markdown"), "fix": text("How to fix it"),
            "file": text("Relative to the tree"), "line": {"type": "integer"},
            "end_line": {"type": "integer"}, "quote": text("The code as it is at file:line"),
            "lenses": {"type": "array", "items": {"type": "string"}}}),
        &[
            "severity", "class", "title", "body", "file", "line", "quote", "lenses",
        ],
    )
}

pub(super) fn verdict() -> Value {
    object(
        json!({"finding": text("The finding's id"),
            "verdict": one_of(&["confirmed", "refined", "rejected", "immaterial", "pre_existing"]),
            "quote": text("The code as it is"), "body": text("Why"),
            "same_as": text("When the brief shows earlier findings: the `ref` of the one this is the \
                same issue as; left out when it is none of them")}),
        &["finding", "verdict", "quote"],
    )
}

pub(super) fn group() -> Value {
    object(
        json!({"ids": {"type": "array", "items": {"type": "string"},
            "description": "The findings' ids, the best-described first"}}),
        &["ids"],
    )
}

pub(super) fn outcome() -> Value {
    let answer = |d: &str| text(&format!("The case for {d}"));
    object(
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
    )
}

pub(super) fn synthesis() -> Value {
    object(
        json!({"recommendation": text("What to do, in a sentence or two"),
            "why": text("How both cases and their rebuttals weigh")}),
        &["recommendation", "why"],
    )
}

pub(super) fn idea() -> Value {
    object(
        json!({"title": text("One line"), "body": text("What it is and how it would work")}),
        &["title", "body"],
    )
}

pub(super) fn rank() -> Value {
    let score = |d: &str| json!({"type": "integer", "minimum": 1, "maximum": 5, "description": d});
    object(
        json!({"idea": text("The idea's id"), "value": score("1 to 5, 5 the most worth"),
            "cost": score("1 to 5, 5 the most costly"), "reason": text("Why this value and cost")}),
        &["idea", "value", "cost", "reason"],
    )
}

pub(super) fn done() -> Value {
    object(
        json!({"nothing_found": {"type": "boolean"}, "note": text("Your case or rebuttal, or anything to add")}),
        &["nothing_found"],
    )
}

pub(super) fn proc() -> Value {
    object(
        json!({"op": one_of(&["start", "stop", "restart"]),
            "repo": text("The repo's path; this session's when left out"),
            "name": text("The process's name")}),
        &["op", "name"],
    )
}

pub(super) fn report() -> Value {
    object(
        json!({"sha": text("The full stage commit SHA"), "summary": text("What changed and what you checked")}),
        &["sha", "summary"],
    )
}

pub(super) fn ask_lead() -> Value {
    object(
        json!({"question": text("One question, with what you would do yourself")}),
        &["question"],
    )
}

pub(super) fn send() -> Value {
    object(
        json!({"to": text("A session's id from `group`"), "text": text("The message"),
            "reply_to": text("The id of the message this answers")}),
        &["to", "text"],
    )
}

pub(super) fn watch() -> Value {
    object(
        json!({"repo": text("The repo's path; this session's when left out"),
            "process": text("A running process's name"),
            "pipeline": text("A pipeline's id; the branch's newest when neither is given")}),
        &[],
    )
}

pub(super) fn council() -> Value {
    object(
        json!({"mode": one_of(&["review", "gate", "triage", "plan-review", "dialectic", "brainstorm", "self-check"]),
            "over": {"type": "object", "description": "What the run is over, as one of: {\"branch\": {\"branch\": \"feat/x\", \
                \"base\": \"main\"}} (review, gate), {\"mr\": 7} (triage, review, gate), {\"issue\": 3} \
                (triage), {\"document\": \"PLAN.md\"} (plan-review), {\"question\": \"...\"} (dialectic, \
                brainstorm, self-check)"},
            "repo": text("The repo's path; this session's when left out"),
            "budget": {"type": "integer", "description": "Tokens after which the run pauses and asks"},
            "intent": text("The decision the run informs, e.g. \"gate before opening the MR for step 2\""),
            "focus": text("What to look for"),
            "criteria": text("Acceptance criteria to check the subject against"),
            "paths": {"type": "array", "items": {"type": "string"}, "description": "The files or folders in scope"},
            "depth": {"type": "string", "enum": ["quick", "standard", "deep"],
                "description": "quick: one finder on Sonnet at medium effort; standard (default): first two finders or given lenses at medium effort; deep: full roster at high effort; debate and triage keep all sides"},
            "lenses": {"type": "array", "items": {"type": "string"},
                "description": "Which roles sit as finders, e.g. [\"bugs\", \"docs\"]; the mode's own when left out"}}),
        &["mode", "over", "intent", "focus"],
    )
}

pub(super) fn scope() -> Value {
    let count =
        |description: &str| json!({"type": "integer", "minimum": 0, "description": description});
    object(
        json!({"items": count("Work items"), "files": count("Files likely to change"),
            "repos": count("Repositories likely to change"), "owner_decisions": count("Decisions for the owner"),
            "fits_context": {"type": "boolean", "description": "Whether the work fits in one agent context"}}),
        &["items", "files", "repos", "owner_decisions", "fits_context"],
    )
}

pub(super) fn assemble() -> Value {
    let checkout = object(
        json!({"repo": text("The main checkout's absolute path from the workspace list"),
            "branch": text("Override the shared branch for this repo"),
            "base": text("What the branch starts from: `origin/main`, a release branch, another mission's branch; \
                the worktree recipe's or what the main checkout stands on when left out. For a repository already in the \
                mission it moves a branch with no work of its own there")}),
        &["repo"],
    );
    object(
        json!({"branch": text("Shared branch name; defaults to the session's branch once set"),
            "repos": {"type": "array", "items": checkout,
                "description": "Repositories to add; pass [] to list the workspace's repositories"},
            "scope": scope()}),
        &["repos"],
    )
}

pub(super) fn read() -> Value {
    object(
        json!({"query": text("A GraphQL query, such as { schema }")}),
        &["query"],
    )
}

pub(super) fn gate() -> Value {
    object(
        json!({"repo": text("The scoped checkout's absolute path; this session's when left out")}),
        &[],
    )
}

pub(super) fn title() -> Value {
    object(
        json!({"title": text("A few words, like a task title")}),
        &["title"],
    )
}

pub(super) fn define() -> Value {
    object(
        json!({"repo": text("The repo's path; this session's when left out"),
            "name": text("The process's name: letters, digits, '.', '_' or '-'"),
            "command": text("The shell command that runs it"),
            "folder": text("Where it runs, relative to the repo; the repo when left out"),
            "ready": text("A regex: the first line of output it matches makes the process ready"),
            "profile": text("The env profile it runs with")}),
        &["name", "command"],
    )
}

pub(super) fn tracker() -> Value {
    object(
        json!({"op": one_of(&["transition", "comment", "assign", "create"]),
            "key": text("Issue key, e.g. PROJ-123 (for transition, comment, assign)"),
            "to": text("Transition id, transition name or target status name, case-insensitive (for transition)"),
            "body": text("Comment body in Markdown (for comment)"),
            "assignee": one_of(&["me", "none"]),
            "project": text("Project key from trackerProjects (for create)"),
            "type": text("Issue type name from TrackerProject.issueTypes (for create)"),
            "summary": text("Issue summary (for create)"),
            "description": text("Issue description in Markdown (for create)")}),
        &["op"],
    )
}

pub(super) fn forge() -> Value {
    object(
        json!({
            "op": one_of(&[
                "open_mr", "comment", "reply", "resolve", "unresolve",
                "retry_job", "cancel_pipeline", "run_pipeline", "approve", "merge"
            ]),
            "repo": text("The repo's path; this session's when left out"),
            "mr": {"type": "integer", "description": "Merge request number"},
            "issue": {"type": "integer", "description": "Forge issue number (for comment)"},
            "thread": text("Review thread id (for reply, resolve, unresolve)"),
            "pipeline": {"type": "integer", "description": "Pipeline id"},
            "job": {"type": "integer", "description": "Job id (for retry_job)"},
            "title": text("MR title (for open_mr)"),
            "description": text("MR description (for open_mr)"),
            "target": text("Target branch (for open_mr; repo default when left out)"),
            "draft": {"type": "boolean", "description": "Open as draft (for open_mr)"},
            "body": text("Comment or reply markdown text"),
            "ref": text("Branch or tag ref (for run_pipeline; current branch when left out)"),
            "workflow": text("GitHub workflow id or name (for run_pipeline)"),
            "variables": {"type": "object", "additionalProperties": {"type": "string"},
                "description": "Pipeline variables or workflow inputs (for run_pipeline)"}
        }),
        &["op"],
    )
}

pub(super) fn answer() -> Value {
    object(
        json!({"ask": text("The ask's id, from the worker's message"),
                    "allow": {"type": "boolean"},
                    "reason": text("Why not, and what to do instead; the worker reads it")}),
        &["ask", "allow"],
    )
}

pub(super) fn resume_loop() -> Value {
    object(
        json!({"plan": text("The loop id"), "hint": text("Optional guidance for retrying the paused step; the summary when `commit` is given"),
                    "commit": text("Full SHA of a commit that already finishes the paused step: Detached verifies it like a reported step and goes on to the next one")}),
        &["plan"],
    )
}

pub(super) fn stop_loop() -> Value {
    object(json!({"plan": text("The loop id")}), &["plan"])
}

pub(super) fn finish_session() -> Value {
    object(
        json!({"force": {"type": "boolean",
                    "description": "Discard uncommitted, untracked or ignored files when removing worktrees; defaults to false"}}),
        &[],
    )
}

pub(super) fn agent() -> Value {
    object(
        json!({"provider": one_of(&crate::adapters::PROVIDERS.map(|p| p.id)),
            "model": text("A model id of that provider"),
            "effort": text("A reasoning effort of that model")}),
        &[],
    )
}

pub(super) fn work() -> Value {
    object(
        json!({"repo": text("The session worktree's absolute path; this session's when left out"),
                    "brief": text("Goal, allowed changes, expected result and check"),
                    "agent": agent(), "scope": scope(), "requestId": request(), "plugins": plugins()}),
        &["brief"],
    )
}

pub(super) fn run_loop() -> Value {
    let step = object(
        json!({"item": text("The change to make"), "check": text("The step's acceptance check"),
                "paths": {"type": "array", "items": {"type": "string"},
                    "description": "Expected changed paths, relative to the checkout, for doc lookup"}}),
        &["item", "check"],
    );
    object(
        json!({"repo": text("The stage worktree's absolute path"), "branch": text("Its stage branch"),
                    "steps": {"type": "array", "items": step, "minItems": 1},
                    "requestId": request(),
                    "budget": {"type": "integer", "minimum": 1,
                        "description": "Reported input plus output tokens after which the plan pauses for approval"},
                    "agent": agent(), "plugins": plugins()}),
        &["repo", "branch", "steps"],
    )
}

pub(super) fn name() -> Value {
    object(
        json!({"name": text("A few words, like a task title")}),
        &["name"],
    )
}

pub(super) fn finish() -> Value {
    object(
        json!({"goal": text("What the session set out to do"), "result": text("What was actually done"),
                    "checks": text("The checks run and their outcomes"), "remaining": text("Work left undone")}),
        &[],
    )
}

pub(super) fn track() -> Value {
    let ints = |d: &str| json!({"type": "array", "items": {"type": "integer"}, "description": d});
    let texts = |d: &str| json!({"type": "array", "items": {"type": "string"}, "description": d});
    let item = json!({
        "id": {"type": "integer", "description": "A task's id; leave out to add one"},
        "title": text("What to do, in a line; required for a new task"),
        "brief": text("What the worker has to know beyond the title: what may change, what was decided, where to look"),
        "check": text("How the worker proves it is done"),
        "repo": text("The repository's name or path; needed when the mission has several"),
        "after": ints("Tasks that have to be done first; -1 is the first item of this call, -2 the second"),
        "paths": texts("Files and folders it changes, relative to the repository; without them it runs alone in the repository"),
        "agent": agent(),
        "state": {"type": "string", "enum": ["later", "next", "now", "done", "waiting", "stuck"],
            "description": "next (the default) starts by itself, now at once, later not until you say, waiting needs the owner's decision"},
        "why": text("With waiting: the decision the owner has to make, with your recommendation"),
        "note": text("Words for its worker: an answer, a correction, help for a stuck task, which then goes on"),
        "before": {"type": "integer", "description": "Move it before that task, 0 for the end"},
        "by": text("Who does it when it is not Detached's worker, such as you"),
    });
    json!({"type": "object", "properties": {
        "goal": text("What the mission is for; workers read it"),
        "decided": texts("Decisions made since the last call, one line each; workers read them"),
        "stopped": text("Where the mission stands and what comes next, for a fresh conversation"),
        "items": {"type": "array", "items": {"type": "object", "properties": item}},
        "remove": ints("Ids to drop; a running one is stopped"),
        "paused": {"type": "boolean", "description": "Nothing new starts while true"},
    }, "required": []})
}

fn request() -> Value {
    text("Reuse it to retry a launch; a new one starts the same work again")
}

fn plugins() -> Value {
    json!({"type": "array", "items": {"type": "string"},
        "description": "Plugin ids this worker may use; defaults to this session's selection"})
}
