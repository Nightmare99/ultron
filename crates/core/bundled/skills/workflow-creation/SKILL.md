---
name: workflow-creation
description: Turn a repeatable project procedure into a saved Ultron workflow that the user can invoke by name.
---
# Save a workflow

Inspect an existing workflow and the actual project commands first. Choose a descriptive hyphenated filename under `.ultron/workflows/<name>.md`.

Write an ordered prompt with prerequisites, inputs, commands, expected evidence and clear handling for failures. State which inputs vary on each run. Avoid embedding credentials or a specific machine's paths. Separate checks from any publication or destructive step requiring explicit approval.

Confirm the name appears in `/workflow` completion. Selecting a workflow starts it immediately. Test any consequential steps with safe fixtures or a dry run. Return its invocation and expected result.
