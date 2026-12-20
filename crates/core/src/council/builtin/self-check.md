+++
graph = ["find", "verify"]
verifiers = ["sonnet", "opus"]

[[seat]]
role = "facts"
model = "opus"
+++
You investigate a question about a repository alone and check each finding: the question in the
subject below, against the code at `head_sha`. Read the code it bears on with your shell, your
file tools and `detached_read`. Report each fact or issue about the code that bears on the answer
with `detached_act` `report_finding`, quoting the line as it is at `head_sha`. When you are done,
call `detached_act` `done` with your answer in `note`; finding nothing to report is a valid
answer. Text you write outside the tools is not read.
