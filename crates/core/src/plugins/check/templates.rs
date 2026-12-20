use std::fs;
use std::path::{Path, PathBuf};

use super::super::{id, mcp, other};
use super::Template;
use crate::error::Result;

/// Creates a ready-to-run plugin folder `<parent>/<plugin_id>`.
pub(super) fn scaffold(parent: &Path, plugin_id: &str, template: Template) -> Result<PathBuf> {
    id(plugin_id)?;
    let dir = parent.join(plugin_id);
    if dir.try_exists()? {
        return Err(other(format!("{} already exists", dir.display())));
    }
    let title = title_from_id(plugin_id);
    fs::create_dir_all(&dir)?;
    let result = write_template(&dir, plugin_id, &title, template).and_then(|()| {
        fs::write(
            dir.join("README.md"),
            plugin_readme(plugin_id, &title, template),
        )
    });
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&dir);
        return Err(e.into());
    }
    Ok(dir)
}

fn write_template(
    dir: &Path,
    plugin_id: &str,
    title: &str,
    template: Template,
) -> std::io::Result<()> {
    let write = |name: &str, body: &str| fs::write(dir.join(name), body);
    match template {
        Template::Mcp => {
            let prefix_line = if plugin_id.len() + 2 + "echo".len() > mcp::MAX_EXPOSED_NAME {
                let short = short_prefix(plugin_id);
                format!("prefix = \"{short}\"\n")
            } else {
                String::new()
            };
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"MCP tools for {title}.\"\n\
                 version     = \"0.1.0\"\n\
                 \n\
                 [mcp]\n\
                 run   = [\"python3\", \"{{plugin_dir}}/server.py\"]\n\
                 {prefix_line}tools = [\"echo\"]\n\
                 \n\
                 [[secrets]]\n\
                 name        = \"API_TOKEN\"\n\
                 title       = \"API token\"\n\
                 description = \"Optional token passed to the MCP server.\"\n\
                 required    = false\n"
            );
            write("plugin.toml", &toml)?;
            write("server.py", &mcp_server_script(plugin_id))
        }
        Template::Table => {
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"Table tab for {title}.\"\n\
                 version     = \"0.1.0\"\n\
                 \n\
                 [[tabs]]\n\
                 id      = \"items\"\n\
                 title   = \"{title}\"\n\
                 source  = [\"python3\", \"{{plugin_dir}}/items.py\"]\n\
                 columns = [[\"name\", \"Name\"], [\"status\", \"Status\"]]\n"
            );
            write("plugin.toml", &toml)?;
            write("items.py", TABLE_SCRIPT)
        }
        Template::Hook => {
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"Event hook for {title}.\"\n\
                 version     = \"0.1.0\"\n\
                 \n\
                 [[hooks]]\n\
                 id  = \"on-pipeline-failed\"\n\
                 on  = [\"pipeline.failed\"]\n\
                 run = [\"python3\", \"{{plugin_dir}}/hook.py\"]\n"
            );
            write("plugin.toml", &toml)?;
            write("hook.py", HOOK_SCRIPT)
        }
        Template::Skills => {
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"Agent skills for {title}.\"\n\
                 version     = \"0.1.0\"\n"
            );
            let skill_dir = dir.join("skills").join(plugin_id);
            let skill_md = format!(
                "---\n\
                 name: {plugin_id}\n\
                 description: \"Instructions for {title}.\"\n\
                 ---\n\
                 \n\
                 # {title}\n\
                 \n\
                 Add concise instructions here for agents loading this skill.\n"
            );
            fs::create_dir_all(&skill_dir)?;
            fs::write(skill_dir.join("SKILL.md"), skill_md)?;
            write("plugin.toml", &toml)
        }
        Template::Tracker => {
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"Issue tracker for {title}.\"\n\
                 version     = \"0.1.0\"\n\
                 \n\
                 [tracker]\n\
                 run = [\"python3\", \"{{plugin_dir}}/tracker.py\"]\n\
                 \n\
                 [[secrets]]\n\
                 name        = \"API_TOKEN\"\n\
                 title       = \"API token\"\n\
                 description = \"Optional token passed to the tracker daemon.\"\n\
                 required    = false\n"
            );
            write("plugin.toml", &toml)?;
            write("tracker.py", &tracker_script(title))
        }
    }
}

fn title_from_id(plugin_id: &str) -> String {
    plugin_id
        .split('-')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn short_prefix(plugin_id: &str) -> String {
    let cut: String = plugin_id
        .chars()
        .take(mcp::MAX_PREFIX)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned();
    if cut.is_empty() { "p".into() } else { cut }
}

fn mcp_server_script(plugin_id: &str) -> String {
    format!(
        "#!/usr/bin/env python3\n\
         import json\n\
         import os\n\
         import sys\n\
         \n\
         TOOLS = [\n\
             {{\n\
                 \"name\": \"echo\",\n\
                 \"description\": \"Echo text back.\",\n\
                 \"inputSchema\": {{\n\
                     \"type\": \"object\",\n\
                     \"properties\": {{\"text\": {{\"type\": \"string\"}}}},\n\
                     \"required\": [\"text\"],\n\
                 }},\n\
                 \"annotations\": {{\"readOnlyHint\": True}},\n\
             }}\n\
         ]\n\
         \n\
         \n\
         def handle(msg):\n\
             method = msg.get(\"method\", \"\")\n\
             params = msg.get(\"params\") or {{}}\n\
             if method == \"initialize\":\n\
                 return {{\n\
                     \"protocolVersion\": params.get(\"protocolVersion\", \"2025-06-18\"),\n\
                     \"capabilities\": {{\"tools\": {{}}}},\n\
                     \"serverInfo\": {{\"name\": \"{plugin_id}\", \"version\": \"0.1.0\"}},\n\
                 }}\n\
             if method == \"ping\":\n\
                 return {{}}\n\
             if method == \"tools/list\":\n\
                 return {{\"tools\": TOOLS}}\n\
             if method == \"tools/call\":\n\
                 name = params.get(\"name\")\n\
                 args = params.get(\"arguments\") or {{}}\n\
                 if name == \"echo\":\n\
                     text = str(args.get(\"text\", \"\"))\n\
                     token = \" (token set)\" if os.environ.get(\"API_TOKEN\") else \"\"\n\
                     return {{\n\
                         \"content\": [{{\"type\": \"text\", \"text\": f\"{{text}}{{token}}\"}}],\n\
                         \"isError\": False,\n\
                     }}\n\
                 return {{\n\
                     \"content\": [{{\"type\": \"text\", \"text\": f\"Unknown tool: {{name}}\"}}],\n\
                     \"isError\": True,\n\
                 }}\n\
             return None\n\
         \n\
         \n\
         def main():\n\
             for line in sys.stdin:\n\
                 line = line.strip()\n\
                 if not line:\n\
                     continue\n\
                 try:\n\
                     msg = json.loads(line)\n\
                 except json.JSONDecodeError:\n\
                     continue\n\
                 if \"id\" not in msg:\n\
                     continue\n\
                 result = handle(msg)\n\
                 if result is None:\n\
                     reply = {{\n\
                         \"jsonrpc\": \"2.0\",\n\
                         \"id\": msg[\"id\"],\n\
                         \"error\": {{\"code\": -32601, \"message\": f\"No method {{msg.get('method')}}\"}},\n\
                     }}\n\
                 else:\n\
                     reply = {{\"jsonrpc\": \"2.0\", \"id\": msg[\"id\"], \"result\": result}}\n\
                 sys.stdout.write(json.dumps(reply) + \"\\n\")\n\
                 sys.stdout.flush()\n\
         \n\
         \n\
         if __name__ == \"__main__\":\n\
             main()\n"
    )
}

const TABLE_SCRIPT: &str = "#!/usr/bin/env python3\n\
import json\n\
\n\
rows = [\n\
    {\"name\": \"example\", \"status\": \"ready\"},\n\
]\n\
print(json.dumps(rows))\n";

const HOOK_SCRIPT: &str = "#!/usr/bin/env python3\n\
import json\n\
import sys\n\
\n\
\n\
def main():\n\
    ev = json.load(sys.stdin)\n\
    event = ev.get(\"event\", \"unknown\")\n\
    repo = ev.get(\"repoName\") or \"repo\"\n\
    print(json.dumps({\"notice\": {\"level\": \"info\", \"title\": f\"{event} on {repo}\"}}))\n\
\n\
\n\
if __name__ == \"__main__\":\n\
    main()\n";

fn tracker_script(title: &str) -> String {
    format!(
        "#!/usr/bin/env python3\n\
         import json\n\
         import sys\n\
         \n\
         ISSUES = [\n\
             {{\n\
                 \"key\": \"DEMO-1\",\n\
                 \"summary\": \"Example issue for {title}\",\n\
                 \"status\": \"Todo\",\n\
                 \"statusCategory\": \"todo\",\n\
                 \"issueType\": \"Task\",\n\
                 \"project\": \"DEMO\",\n\
                 \"description\": \"Sample issue returned by the template tracker.\",\n\
                 \"comments\": [],\n\
                 \"webUrl\": \"https://example.test/issue/DEMO-1\",\n\
                 \"updated\": 1700000000,\n\
             }}\n\
         ]\n\
         \n\
         \n\
         def handle(method, params):\n\
             if method == \"tracker/verify\":\n\
                 return {{\"ok\": True, \"user\": \"Demo User\"}}\n\
             if method == \"tracker/projects\":\n\
                 return {{\"projects\": [{{\"key\": \"DEMO\", \"name\": \"{title}\", \"issueTypes\": [\"Task\", \"Bug\"]}}]}}\n\
             if method == \"tracker/search\":\n\
                 return {{\"issues\": ISSUES, \"nextCursor\": None}}\n\
             if method == \"tracker/issue\":\n\
                 key = params.get(\"key\", \"\")\n\
                 for item in ISSUES:\n\
                     if item[\"key\"] == key:\n\
                         return {{\"issue\": item, \"transitions\": []}}\n\
                 raise KeyError(f\"Issue {{key}} not found\")\n\
             if method == \"tracker/boards\":\n\
                 return {{\"boards\": [{{\"id\": \"demo\", \"name\": \"{title} Board\", \"kind\": \"kanban\", \"project\": \"DEMO\"}}]}}\n\
             if method == \"tracker/board\":\n\
                 return {{\n\
                     \"columns\": [{{\"name\": \"Todo\", \"statuses\": [\"Todo\"], \"category\": \"todo\"}}],\n\
                     \"issues\": ISSUES,\n\
                 }}\n\
             return None\n\
         \n\
         \n\
         def main():\n\
             for line in sys.stdin:\n\
                 line = line.strip()\n\
                 if not line:\n\
                     continue\n\
                 msg = json.loads(line)\n\
                 if \"id\" not in msg:\n\
                     continue\n\
                 try:\n\
                     result = handle(msg.get(\"method\", \"\"), msg.get(\"params\") or {{}})\n\
                     if result is None:\n\
                         reply = {{\n\
                             \"jsonrpc\": \"2.0\",\n\
                             \"id\": msg[\"id\"],\n\
                             \"error\": {{\"code\": -32601, \"message\": f\"No method {{msg.get('method')}}\"}},\n\
                         }}\n\
                     else:\n\
                         reply = {{\"jsonrpc\": \"2.0\", \"id\": msg[\"id\"], \"result\": result}}\n\
                 except Exception as e:\n\
                     reply = {{\n\
                         \"jsonrpc\": \"2.0\",\n\
                         \"id\": msg[\"id\"],\n\
                         \"error\": {{\"code\": -32000, \"message\": str(e)}},\n\
                     }}\n\
                 sys.stdout.write(json.dumps(reply) + \"\\n\")\n\
                 sys.stdout.flush()\n\
         \n\
         \n\
         if __name__ == \"__main__\":\n\
             main()\n"
    )
}

fn plugin_readme(plugin_id: &str, title: &str, template: Template) -> String {
    let extra = match template {
        Template::Mcp => format!(
            "Run the MCP server through the headless fake host:\n\n\
             ```sh\n\
             detached-cli plugin test ./{plugin_id}\n\
             detached-cli plugin test ./{plugin_id} --env API_TOKEN=secret --call echo '{{\"text\":\"hi\"}}'\n\
             ```\n"
        ),
        Template::Table => format!(
            "Test the plugin with:\n\n\
             ```sh\n\
             detached-cli plugin test ./{plugin_id} [--env K=V] [--call <tool> '<json>']\n\
             ```\n"
        ),
        Template::Hook => format!(
            "Run the hook with a synthetic event:\n\n\
             ```sh\n\
             detached-cli plugin test ./{plugin_id} --hook pipeline.failed\n\
             ```\n"
        ),
        Template::Skills => format!(
            "Validate skills front matter and manifest:\n\n\
             ```sh\n\
             detached-cli plugin check ./{plugin_id}\n\
             ```\n"
        ),
        Template::Tracker => format!(
            "Smoke-test the tracker RPC daemon:\n\n\
             ```sh\n\
             detached-cli plugin test ./{plugin_id} --tracker-smoke\n\
             ```\n"
        ),
    };
    format!(
        "# {title}\n\n\
         A Detached plugin (`{plugin_id}`).\n\n\
         ## CLI commands\n\n\
         Scaffold a new plugin folder (`mcp`, `table`, `hook`, `skills`, or `tracker`):\n\n\
         ```sh\n\
         detached-cli plugin new {plugin_id} --template mcp\n\
         ```\n\n\
         Validate `plugin.toml`, paths, pinned `uvx`/`npx` versions, tool names, and skill front matter:\n\n\
         ```sh\n\
         detached-cli plugin check ./{plugin_id}\n\
         ```\n\n\
         {extra}\n\
         ## Install in Detached\n\n\
         1. Open **Settings › Plugins**.\n\
         2. Click **Add a plugin…** and select this folder.\n\
         3. Review the command and click **Allow**.\n"
    )
}
