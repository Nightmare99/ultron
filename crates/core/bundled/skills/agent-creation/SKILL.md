---
name: agent-creation
description: Create or update an Ultron subagent with a focused role, model choice, tool allowlist and clear deliverable.
---
# Define a specialist

Pin down the work to delegate, the evidence the parent needs, and whether the specialist may edit files. Check existing agent definitions to avoid a name collision.

Write a project definition at `.ultron/agents/<name>.md` or use `.agents/agents/<name>.md` for shared tooling. Use the project’s existing convention where possible.

```markdown
---
name: api-reviewer
description: Review proposed API changes for compatibility with existing callers.
tools: [read_file, grep_search, glob_search, list_directory]
---
Trace the changed contract through callers and tests. Return concrete compatibility failures with file paths and line numbers. Flag uncertain cases and list untested assumptions.
```

Keep the role independent and bounded. Choose the smallest useful tool set. Use a YAML list of actual tool names. Omitting tools inherits the normal specialist tools. An explicit empty list disables tools. Omit model to inherit the session model or specify a configured alias or provider-qualified model.

Inspect the definition with `/agents`. Verify a safe task via `/agent <name> <task>` or the parent’s `spawn_subagent` tool. Check the reported model, evidence and result with `/tasks`. Avoid recursive delegation.
