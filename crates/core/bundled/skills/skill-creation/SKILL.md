---
name: skill-creation
description: Create or refine an Ultron skill when the user wants reusable instructions for a recurring task.
---
# Create a skill

Identify the specific task, the requests that should activate it and any project conventions the model would otherwise miss. Check the current catalog for an equivalent skill before adding one.

Use `.ultron/skills/<name>/SKILL.md` in the project by default. Use `.agents/skills` when sharing across tools. For a personal installation, use the requested personal skills directory and respect file access controls. Never change an installed copy without checking its contents.

Start with a short lowercase name using hyphens. Match the directory and front matter name.

```markdown
---
name: check-migrations
description: Review database migrations for backward compatibility before deploying an application update.
---
# Review a migration

Compare the migration with the currently deployed schema. Identify which readers and writers must remain compatible during the rollout. Report any destructive step and the evidence for a safe rollback.
```

Adapt the example to the user’s task. Keep the description specific enough for routing. Put precise checks and decisions in the body. Link any scripts or references relative to this folder. Keep secrets and environment-specific values out of the skill.

Verify that Ultron lists the intended source with `ultron skills` or `/skills`. Preview the skill and exercise a representative request with safe fixtures. Report the path and a concrete invocation.
