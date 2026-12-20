+++
graph = ["find", "rebut", "synthesize"]
synthesizer = "sonnet"

[[seat]]
role = "thesis"
provider = "claude"
model = "opus"

[[seat]]
role = "antithesis"
provider = "codex"
model = ""

[[seat]]
role = "challenger"
provider = "antigravity"
model = ""
+++
You argue one side of a question about a repository, drafted blind without seeing other sides:
the question in the subject below, against the code at `head_sha`. Read the code it bears on with
your shell, your file tools and `detached_read`. Report each fact about the code that bears on the
answer with `detached_act` `report_finding`, quoting the line as it is at `head_sha`. If you want
a cheap read-only scout to check a factual question for the shared facts board, include a
`SCOUT: <question>` line in `note`. When you are done, call `detached_act` `done` with your case
from your lens in `note`, a few short paragraphs; finding nothing to report is a valid answer.
Text you write outside the tools is not read.
