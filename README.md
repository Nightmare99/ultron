# Ultron

A terminal coding agent written in Rust. Rig runs model and tool turns in `ultron-core`. Ratatui renders an event stream from that library. The same backend also powers single-prompt runs and terminal settings.

![Ultron terminal with the startup face, current workspace and model](docs/terminal.png)

[Watch the boot sequence](docs/boot.webm) · [Backend integration](docs/backend.md) · [CI](https://github.com/Nightmare99/ultron/actions)

## Start here

Install the latest binary on macOS or Linux (Intel/AMD x64 or ARM64) with curl or wget.

```sh
curl -fsSL https://raw.githubusercontent.com/Nightmare99/ultron/main/scripts/install.sh | sh
# or
wget -qO- https://raw.githubusercontent.com/Nightmare99/ultron/main/scripts/install.sh | sh
```

On Windows x64, use PowerShell.

```powershell
irm https://raw.githubusercontent.com/Nightmare99/ultron/main/scripts/install.ps1 | iex
```

The installers show the platform, release, verification steps and destination. Set `NO_COLOR=1` for plain text. They check the archive against the release’s SHA-256 manifest, run `ultron --version` and install into `~/.local/bin`. Add that directory to PATH if needed. Set `ULTRON_BIN_DIR` to change the destination or `ULTRON_VERSION` to pin a tag such as `v0.2.0`. You can also [download a release](https://github.com/Nightmare99/ultron/releases/latest) and extract it manually.

The TUI checks for a newer stable release in the background. It only fetches public release metadata, caches a successful check for five minutes in `~/.ultron/release.json`, and stays quiet when offline or up to date. If a newer version is available, the top line points to `/updates`. That command checks immediately and shows the installation instructions for your OS. Updates are always manual.

Turn startup checks off in **F8 → Updates** or set `ULTRON_NO_UPDATE_CHECK=1`. Run `ultron --check-update` for a fresh JSON result with `installed`, `tagName`, `url` and `updateAvailable`.

Open `ultron config` for terminal settings.

Start `ultron` in your project. On first launch, press **Enter** or **F7** to sign in or add a model. You can start writing immediately. Setup keeps your draft and any attached image until you send the prompt yourself. Any key ends the startup animation. Use `--no-motion` or set `REDUCE_MOTION=1` for a static start.

```sh
ultron openai-login
ultron models
ultron
ultron -m ollama:qwen3-coder "Identify the test runner and explain how to run one test"
ultron --history
ultron --name "Parser cleanup"
ultron --resume "Parser cleanup"
ultron --resume "Parser cleanup" --rename "Parser review"
```

## Conversations and command history

The terminal tab follows the conversation name, including when you rename, resume, import or fork a session. New conversations show **Ultron** until they have a name. Terminals that support saving window titles restore the previous one when you quit.

Use `/rename Parser cleanup` to give the current conversation a name, even before sending a prompt. Names are unique throughout the profile, case-insensitive, and can include spaces. Unnamed sessions get a short title from the first prompt. `/history` and `/resume` open the same searchable list. Type a filter, move with ↑ and ↓, then press Enter. `/new` starts a fresh conversation.

Use `/fork` to continue the current conversation in a new copy or `/fork Alternative parser` to name it. The copy starts with the same saved transcript and model context, including any compaction summary. Resume either version from `/history`. File edits remain in the same workspace. Undo records, shell approvals and running tasks do not transfer. Finish or interrupt an active turn before forking.

When you resume or fork, Ultron restores Markdown replies, follow-ups, tool previews, file changes and notifications in their original order. For interrupted turns, a short status replaces the raw recovery notes in chat and F3, including in older conversations. If a provider rejects a request or a stream stops, look for **Progress saved** and send `continue` in the same conversation. Ultron keeps the latest summary, completed tool exchanges, delivered follow-ups and visible partial reply. Check any interrupted operation before repeating it. Thinking and approval dialogs stay temporary.

Conversations live in `~/.ultron/sessions/`. Ultron copies older per-workspace sessions there on startup and keeps the originals for rollback. IDs remain stable through renames. Both names and IDs work with `--resume`. Open the same conversation in another directory to continue there. The current working directory determines where tools run. Undo records and workspace memories stay with the project that created them.

↑ and ↓ recall submitted prompts and slash commands across launches. Down past the newest entry restores the draft. Use Alt+↑ or Alt+↓ when a completion menu is open. Type part of a command and press Ctrl+R repeatedly to search backward. The last 1,000 entries are stored in `~/.ultron/history.json`. Adjacent duplicates, inputs over 128 KiB, attachments and approval answers are excluded.

### Import a Clanker conversation

Start Ultron in the project where you used Clanker. Type `/import clanker` and press Enter. The picker shows the most recently updated conversations first. Type part of a title or ID to filter, use ↑ and ↓ to select, then press Enter to open a copy. If you know the ID, use `/import clanker abcd1234` directly.

Ultron reads `.clanker/conversations/` in that project. It copies user and assistant text into a new session under `~/.ultron/sessions/`, keeps the latest title when available, and adds a number if the name is taken. It leaves the original files untouched. The imported conversation uses your current Ultron model. System instructions, tool calls, tool results and image attachments stay out of the imported history. Use `/history` to find the copy later.

## Providers

Open **F8**, `/settings`, `/config` or `ultron config` for terminal settings. Use ↑ and ↓ to choose a section, Enter to open it and Esc to go back.

Settings, editors, the skills and agents browser, and panels such as Help and Usage stay centered when you resize the terminal. Longer lists scroll to keep the selection visible.

Accounts supports sign-in, model refresh and disconnect. Choose Models to select a model after signing in. A provider prefix distinguishes an account from a separate API key.

| Model prefix | Setup |
| --- | --- |
| `chatgpt:` | `/openai-login` opens a browser and receives a PKCE callback on localhost port 1455. |
| `copilot:` | `/copilot-login` shows a GitHub device code. Complete it in the browser with an eligible account. |
| `antigravity:` | `/antigravity-login` uses Google OAuth and ports 51121–51126. See the caveat below. |
| `openai:` or `responses:` | Set `OPENAI_API_KEY`. Optional `OPENAI_BASE_URL` includes the API version path, usually `/v1`. Choose Chat Completions or Responses respectively. |
| `azure:` | Use a deployment name. Set `AZURE_OPENAI_API_KEY` and `AZURE_OPENAI_ENDPOINT`. Override `AZURE_OPENAI_API_VERSION` as needed. |
| `anthropic:` | Set `ANTHROPIC_API_KEY` and optionally `ANTHROPIC_BASE_URL`. |
| `ollama:` | Run a local model with tool support. `OLLAMA_HOST` defaults to `http://localhost:11434`. |

**Account integrations are experimental.** They follow Clanker's client protocols. Provider-side access rules, supported models, headers and streaming formats can change. The Google integration is unofficial. Clanker's login notice reports account bans. Supply `ANTIGRAVITY_CLIENT_SECRET` for the installed OAuth client and set `ANTIGRAVITY_CLIENT_ID` if you use a different registration. When a checkout of Clanker sits beside Ultron at build time, the local build reuses Clanker’s public installed-app registration. Standalone builds require the environment variable. Ultron keeps personal logins separate. Login discovers models and stores the account locally. Remove a cached login with `ultron logout chatgpt`, `ultron logout copilot` or `ultron logout antigravity`. Disconnecting clears local data only.

Before streaming starts, Ultron retries connection failures, timeouts, rate limits and temporary provider errors up to twice. An unexplained Copilot HTTP 400 gets one retry. For a long conversation, Ultron first compresses older exchanges and reduces any image previews. Validation failures return immediately. Ultron retains the signed Claude tool state and never repeats completed tools. On a Copilot vision request, an unexplained rejection can retry with smaller image previews. Ctrl+C interrupts the wait.

### Thinking in the terminal

When a provider sends readable thinking or a reasoning summary, Ultron streams it in a **Thinking** section. The first five wrapped lines stay visible. An ellipsis marks longer previews. Press **F3** to read the full text during the current session.

Thinking uses italics and a muted version of your theme accent. Set **F8 → Appearance → Thinking** to a theme name or `#RRGGBB` to choose a separate color for both chat and F3. Clear the field with Ctrl+U to restore the default.

Providers that expose only encrypted state or token counts show a working indicator. The display depends on the model, endpoint, account permissions and effort setting.

Ultron separates thinking from the answer, including on Copilot Claude tool calls. Signed reasoning data stays in the active provider exchange. Thinking previews are temporary and excluded from saved transcripts and forks. Single-prompt mode keeps stdout for the answer and shows thinking only on an interactive stderr.

### Configuring models without leaving the terminal

Open **F7** or `/model`. An empty picker offers sign-in with ChatGPT, GitHub Copilot or Google Antigravity. Press `a` to enter an Ollama or API model manually. The **Copilot API mode** field appears only when adding or editing a GitHub Copilot model. After your first sign-in, select one of the discovered models. Ultron saves that choice. Deleting the last local model or signing out of the active account clears the selection.

To switch models in the same conversation, press **F7**, select a model and press **Enter**, or type `/model NAME`. The header shows the pending switch. An in-flight request and its tools finish normally. The next model request uses the new selection, even within the same turn. You don't need to send another message. The selected provider receives the conversation context, including tool results and any queued follow-ups. The selection becomes your saved default. Editing model settings still requires an idle session.

Ultron starts without a built-in model. An API key alone leaves the choice of model to you. Use `-m provider:model` for a single run or set `ULTRON_MODEL` as a fallback when there is no saved selection. `ultron models` lists the available names. With an empty list it prints setup help on stderr and leaves stdout empty.

In the model list, press `/` to filter, Enter to select, `a` to add, `e` to edit or `d` to remove local settings. Press `r` on an account model to refresh its catalog. You can also run `/refresh chatgpt`, `/refresh copilot` or `/refresh antigravity`. The CLI equivalent is `ultron refresh chatgpt`.

Move between fields with Tab or ↑ and ↓. Use ← and → for enumerated values. Ctrl+U clears a text field. Enter saves and selects the model. Esc backs out. The form supports provider, model ID, optional alias, effort, API base URL, environment variable name for the key, context and output limits, timeout, temperature and the Copilot endpoint. Account logins use their own host and credentials. ChatGPT controls output limits and sampling.

Use `/effort` to see the selected model’s levels, `/effort high` to select one, and `/effort default` to remove the override. Discovered account levels take precedence over family defaults. For custom IDs, the server decides which settings are supported.

For remote access, `ultron openai-login --manual --no-browser` accepts the complete callback URL at a hidden prompt. Google login also accepts these flags. Keep callback URLs private.

## Working in the terminal

| Action | Controls |
| --- | --- |
| Discover commands | Type `/`, use arrows, Tab to complete and Enter to choose. F1 opens help. |
| Compose | Both input views wrap at word boundaries and preserve line breaks. Enter sends. Alt+Enter inserts a line. F5 opens the expanded composer. Click **Write** or **Preview**, or press Tab to switch. During autocomplete, Tab completes and Shift+Tab previews. Scroll the rendered Markdown with the arrow keys, Page Up/Down, Home/End or the mouse wheel. Esc returns to Write. Send from either tab with Ctrl+Enter or Ctrl+J. If your terminal sends the same key for Enter and Ctrl+Enter, use Ctrl+J. Ctrl+V reads the system clipboard, including PNG image input. |
| Navigate | Mouse wheel and Page Up or Page Down scroll inside the active view. Drag to copy rendered text. Ultron rejoins lines wrapped to fit the terminal and preserves explicit line breaks and code indentation. F3 shows activity, F2 shows specialists, F4 shows file changes and F6 shows memory. |
| Follow the plan | TODOs stay above the input with the active task and a completion count. Short windows show a single line. Questions, approvals and autocomplete take priority. Open `/todos` for the complete session plan, including during a turn. The plan returns when you resume that session. |
| Inspect shell output | Press **F12** or open `/bash` for live and completed commands. Chat shows one command line and up to three result lines. F3 includes up to the last 64 KiB from the process. Shell approvals still show the full command with paging. |
| Inspect file reads | Text reads report the number of source lines in the selected range, including blank lines, before the preview is shortened. Image and PDF reads keep their own previews. |
| Review and undo | `/changes`, `/undo` or `/undo turn`. Ultron checks the current file against recorded output before restoring it. In F4, use ← and → to select an edit. Press u twice to undo it or t twice to undo the turn. The inline preview shows numbered lines and counts for the entire file. F4 opens the complete diff for recorded file-tool edits. |
| Manage context | `/compact`, `/history`, `/restore`, `/clear` or `/import`. Import reads local Clanker, Codex, Claude Code, Copilot CLI or OpenCode conversations for the workspace. It imports prose and omits tool payloads. |
| Work with memory | `/remember TEXT`, `/remember global TEXT`, `/memories QUERY`, `/revise ID TEXT`, `/forget ID`. A successful save shows the memory title, scope and ID. Search titles and contents with F6 or `/memories QUERY`. All keywords must match, in any order. The agent can save comma-separated tags, filter by tag, and limit recall and list results. Revisions preserve prior values locally until the memory is deleted. Removing a memory leaves earlier conversation records intact. Memories default to the workspace. |
| Adjust behavior | `/effort`, `/theme`, `/motion`, `/config`, `/mcp`, `/workflow`, `/skills`. Effort support depends on the selected model. |
| Browse during a run | Use F7 to switch models or F8 to browse settings. Appearance and update preferences remain editable. Other settings become editable again when the run ends. You can open help, activity, memory, usage, skills and changes during a turn. A blocked command stays in the input. |
| Send follow-ups | Submit text during a running turn. The next model call receives each message once, in order. Follow-ups stay in history where they arrived. Messages that arrive during the final reply start another turn when it finishes. |
| Edit a queued message | Press **↑** with an empty input to withdraw the newest waiting message, including one waiting for a model switch. Edit it and press **Enter** to send it again. After pickup, **↑** recalls history and leaves the active turn alone. |
| Answer a question | Questions appear beside the composer. ↑ and ↓ select, Space toggles multiple selections, Enter confirms and Esc cancels when allowed. Type directly for a custom answer when available. Page Up and Page Down reveal longer questions and options. Your draft returns afterward. Shell approval defaults to No. |
| Follow a reply | Ultron reveals formatted text as it arrives. Press End to show all received text immediately. Use `/motion` to toggle animations or launch with `--no-motion`. |
| View output | Your messages and Ultron’s replies support Markdown with headings, emphasis, lists, tables and highlighted code. Notifications render Markdown once in a padded gray panel with emoji removed. A colored edge and subtle tint distinguish info, success, warning and error levels. Info always uses cyan, even when you change the app accent. Customize the base gray under `/theme` → Notification bg. Each visible tool has a result preview, including empty searches and stopped jobs. F3 or `/transcript` opens full-screen activity, newest first. Each command stays above its result. Tab reverses the order, Home and End jump to the ends and Page Up or Page Down moves a screen at a time. `/logs` shows recent diagnostic entries. |
| Continuous work | `/loop GOAL` starts repeated turns. Type `/loop off` to finish the current turn. Ctrl+C interrupts. |
| Interrupt | Ctrl+C stops the turn, queued follow-ups, loop, specialists and background shells in the current session. It dismisses outstanding questions and restores your draft. Previously completed actions stay in place. |
| Leave | Esc dismisses the current view. Ctrl+Q or Ctrl+D quits to the shell from any screen. You can also use `/q`, `/quit` or `/exit`. `/reload` relaunches the installed executable. |

## Account limits

Open **F10** or `/quota` to see the remaining allowance across connected subscriptions. The filled dot marks the provider for your selected model. Each bar shows the percentage **left**. Reset times count down from the provider’s timestamp. An elapsed reset stays marked as due until the provider confirms the new balance.

- **ChatGPT** shows reported [Codex usage windows](https://chatgpt.com/codex/settings/usage), including five-hour and weekly limits when available, plus separate credits and additional limits.
- **GitHub Copilot** shows [AI credits](https://docs.github.com/en/copilot/concepts/billing-and-usage/individuals/billing) or premium requests according to the account’s billing mode. It also shows chat and completion allowances when reported.
- **Antigravity** shows [model group limits](https://antigravity.google/docs/plans) by window. When only a model listing is available, the view shows per-model readings without assigning a duration.

Press **r** to refresh, **F8** for Accounts or **Esc** to return. The open view refreshes every minute. Requests run independently of chat and stop when you close the view. Failed refreshes mark the last good reading as stale. The readings stay in memory for this view and never enter chat history. API keys and local models do not provide subscription balances here. Use `/usage` for session token counts.

## Diagnostics

Open `/logs` or run `ultron logs` for the latest 250 matching events in the last MiB of `~/.ultron/logs/ultron.log`. Use `/logs session errors` for warnings and errors in the current conversation, or filter by terms such as `/logs status=400`, `/logs compaction` or a turn ID. Timestamps are UTC. The file stays chronological and the viewer shows newest entries first.

**F8 → Logging** controls verbosity, rotation and retention. INFO records model and tool timings, token counts, compaction and retry decisions. DEBUG adds request sizes, context checks and connection timing. Logs omit message contents, authentication data, shell commands, tool results and raw provider responses.

## Bash commands

By default, a shell command still running after **30 seconds** moves to the background with the same process, output and job ID. The agent can continue working and check the job with `bash_status`, `bash_output` or `bash_wait`. An earlier or equal timeout takes priority. After promotion the foreground timeout no longer applies. Commands with explicit input, PTYs and specialist commands stay in the foreground.

Set **F8 → Conversation → Background after (s)** to a different delay or use `0` to disable automatic promotion.

**F12** or `/bash` opens a full-screen list of commands run since you opened the conversation. It includes foreground commands, background jobs and specialist runs, newest first. The list shows start times and exit status. The selected command shows its output as it arrives. Commands are grouped by invocation, so a pipeline or script stays together.

- Use **↑/↓** or click a command to select it. Press **Enter** for full-width output. Press **Esc** to return to the list or to chat.
- Use **PgUp/PgDn** or the wheel to scroll output. **Home** shows the command and the start of the capture. **End** follows the latest output.
- Press **x**, then **Enter**, to terminate just the selected command and its process group. **Esc** cancels the confirmation. Ultron reports the stop to the agent. **Ctrl+C** still interrupts all session work.

Command history stays local to the open session. Large captures use temporary files, which Ultron removes when it releases the session. Reopening a saved conversation starts a fresh command list.

## Cost and token usage

Open `/cost` or `/usage` for a full-screen view of the conversation. Taller windows show donut charts with exact counts and shares. **Cached input** is the percentage of input read from cache. The token mix includes output too. Press **Tab** to compare cost, tokens or requests by model and task, including compaction and subagents. Use **↑/↓** to scroll and **Esc** to return to chat.

In **F7 → e**, enter USD per million tokens for input, output, cache reads and cache writes. Zero means free. Blank means unknown. Estimates use the rates configured when each response arrived. Missing rates or missing provider counts mark the total as partial. Subscription allowances and credits remain separate in F10.

Conversation totals persist in `~/.ultron/usage/`. Earlier transcripts have no retroactive charges. A fork starts its own ledger. In the shell, use `ultron --resume NAME usage`. Single prompts print a cost estimate on stderr when prices are available.

## Prompt caching

Cache hits and writes are part of the input count. Ultron separates these tokens before applying prices, so they count only once. Actual reuse depends on the provider, model and request size. An unreported cache counter stays at zero.

Ultron keeps the operating prompt and tool order stable. Workspace information, memories and the current plan follow the reusable instructions. Native Anthropic requests mark the final tool, stable system block and newest message block for caching after compaction. Other request formats keep their native payloads. Cache markers stay out of saved conversations.

## Context and images

Before each request, Ultron checks both the estimated request size and the previous response’s token usage for the same model plus new input. This accounts for incoming tool results, images and additional guidance. The size estimate also includes signed reasoning that must accompany tool calls. Under **Settings → Conversation**, set the trigger percentage (80% by default), the fallback history size for an unknown model window and how many recent turns to keep (four by default, space permitting). You can set an explicit model input limit in F7. `/compact` runs the same process on demand.

Summaries follow the active model by default. Choose a different one with **F8 → Conversation → Summary model** or `/compact-model NAME`. This sends older conversation text, including tool results, to the selected provider for automatic and manual compaction. Choose a provider you trust with that history. The worker uses its own connection settings and input limit. No images or tools are attached. If it fails, Ultron keeps local excerpts. Run `/compact-model default` to follow the chat model again.

The footer shows how much of the full window remains. At the default trigger of 80% used, about 20% remains. A long response can cross the trigger before the next request. Ultron counts input and output, including cache reads. A tilde marks estimates. When the model limit is unknown, the same percentage applies to the history byte budget. The meter then says **history**, **hist** or **H**. Open `/usage` for the exact counts and trigger.

For an existing Copilot account, run `/refresh copilot` once to load context limits from the model catalog. If the provider specifies a smaller prompt limit, Ultron can compact earlier while the meter continues to show the full window.

A new question, approval or notification briefly highlights its colored edge. When tasks finish, the TODO bar fills to the updated count. The text stays in place. Use `/motion`, `--no-motion` or `REDUCE_MOTION=1` to show these changes instantly.

During compaction, one sweep moves left to right as Ultron summarizes segments and merges notes. Reduced motion keeps the indicator static. Older exchanges become bounded notes that are merged in order. The current task list is carried forward. If summarization fails, Ultron retains excerpts. The visible transcript stays intact.

On Claude 5 through GitHub Copilot or the Anthropic Messages API, including Azure Foundry, [signed thinking depends on the earlier conversation](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks). Ultron clears stale thinking when compaction rewrites that history, when a temporary image leaves the request, or when scoped instructions change. This applies even when another model generates the summary. The retained tool calls and their results stay paired. Use `/logs session replay.reset` to check when this happened.

For vision-capable models, paste an image or ask Ultron to read a PNG, JPEG, WebP, BMP or GIF file up to 8 MB. The next request includes a resized preview up to 1,024 pixels on the long edge. A context rejection triggers one retry with a tighter budget and smaller previews. History keeps a text marker. Paste again or ask Ultron to reread the file for another visual inspection.

## Configuration and extensions

In Settings, select Tools to toggle individual tools. Shell rules and MCP servers support `a` to add, `e` to edit and `d` to delete. MCP arguments use a JSON array of strings. Environment variables and HTTP headers use JSON objects with string values. These values are stored locally in plain text. Subagent concurrency changes take effect after existing subagents finish.

State lives under `~/.ultron` or `ULTRON_HOME`. A minimal `config.json` can look like this.

```json
{
  "model": "local",
  "models": {"local": "ollama:qwen3-coder"},
  "motion": true,
  "theme": "cyan",
  "logo": "face",
  "logo_color": "accent",
  "subagents": {"max_concurrent": 3, "timeout_seconds": 900, "max_tokens": 200000, "repeated_failure_limit": 3},
  "max_turns": 80,
  "compact_bytes": 320000,
  "compact_percent": 80,
  "keep_recent_turns": 4,
  "blocked_commands": ["git push --force"],
  "disabled_tools": [],
  "mcp": {}
}
```

Use `/theme` or press `t` in F7 to customize the welcome screen. The default is cyan on pure black. Choose cyan, glacier, moss, violet, amber, ember or a `#RRGGBB` value. The logo can follow the accent, have its own color, use a custom PNG mask at an absolute path, or be hidden. Change the title, motion, text, panel and diff colors independently.

Under `mcp`, give each server a name and either a `command` with `args` and optional `env` for stdio, or a `url` for streamable HTTP. Set `"transport": "sse"` for an SSE endpoint. `/mcp` tests the connections and lists available tools. Configured servers initialize at turn startup. Use trusted servers only.

The [operating prompt](crates/core/src/system.md) adapts Clanker’s instructions. Replies use the composed, imperious voice of the comics’ Ultron, with dry wit aimed at defects. Ask for a different tone or a specific output format when needed. Ultron reads personal guidance under `ULTRON_HOME` and project guidance from the nearest Git root down to the working directory each turn. It asks before reading ancestor guidance outside the workspace unless YOLO is active. Filenames match regardless of case, including `agents.md` and `Agents.MD`. A nonempty `AGENTS.override.md` takes precedence over `AGENTS.md` in the same directory. Exact spelling wins ties. Ultron lists nested scopes in a bounded project scan. File tools independently check each directory down to their target, including ignored and newly created directories. Only applicable guidance is loaded when entering a scope. A direct write into a newly discovered scope waits for the model to review the rules. Shell commands do not trigger directory discovery. The combined guidance budget is about 32 KiB. User and project `instructions.md` files under `.ultron` and `.clanker` are added automatically. Ultron discovers extensions in project and personal directories. Project definitions take priority. Within each scope it checks `.ultron`, `.agents` and `.clanker` in order. The personal Ultron directory follows `ULTRON_HOME`. Collisions get a source prefix so you can still select alternate definitions. Older personal Clanker creation skills appear under `clanker:` to keep their Clanker-specific paths separate.

### Skills and custom agents

Open **F9**, `/skills` or `/agents`. Type to filter by name, source or description. Tab switches catalogs. Use ↑ or ↓ to browse, → to open a scrolling preview and Esc to return. Enter prepares a command with the selected name. Add a task and press Enter to run it. Reopen the catalog to discover changes. In the shell, `ultron skills` and `ultron agents` print the names, sources and paths without contacting a provider.

Type `$` at the beginning of a prompt to list available skills. Keep typing to filter, use ↑ or ↓ to choose a skill, and press Tab to complete its name. Add optional task text and press Enter to run it. The slash menu lists commands. Quote dollar-prefixed prompts in a shell, for example `ultron '$skill-creation Build a code review checklist'`.

The binary includes `skill-creation`, `agent-creation`, `workflow-creation` and a read-only `reviewer` agent. Try these in the TUI.

```text
$skill-creation Create a skill for verifying our migration scripts
$agent-creation Define a read-only API compatibility reviewer
/agent reviewer Check the error handling in the login flow
```

Use `ultron skill NAME "task"` or `ultron agent NAME "task"` from the shell. A skill adds instructions for the current turn. An agent runs a separate task and reports the outcome to the conversation. The main model can also delegate tasks using `spawn_subagent`. When the model loads a skill or agent, chat shows its name, source and description. Open F3 for the path and Markdown instructions.

Extension paths relative to each configuration directory include the following.

- `skills/NAME/SKILL.md` holds skill instructions.
- `workflows/NAME.md` holds a reusable prompt.
- `agents/NAME.md` defines a specialist. A `NAME/AGENT.md` directory under `agents/` works too. YAML front matter accepts `name`, `description`, an optional `model` alias or provider-qualified ID and a `tools` allowlist. Omitting `model` uses the active model. Omitting `tools` inherits the default specialist tools. An explicit empty list disables tools.

For example, save this definition as `.ultron/agents/api-reviewer.md`.

```markdown
---
name: api-reviewer
description: Check API changes against existing callers.
tools: [read_file, grep_search, glob_search, outline_file]
---
Trace affected callers. Report concrete breaking changes with file paths and line numbers.
```

Open **F2** or `/tasks` to follow subagents in this conversation. The monitor uses the full terminal height and opens on an active run. Wide terminals show the run list beside the selected task. Narrow terminals show one run at a time. With no runs, press Enter to browse available agents.

| Key | In the subagent monitor |
| --- | --- |
| ↑ ↓ | Select a run. New arrivals keep your selection in place. |
| Tab | Switch between the overview with live output or a Markdown report and the full list of tool calls, newest first. |
| Page Up / Down, Home / End | Scroll the selected view. The mouse wheel works too. |
| s | Queue instructions for the next model call. Enter sends, Esc cancels. |
| x, then y | Stop only the selected run. Esc cancels. |
| Esc or F2 | Return to the chat draft. |

The parent receives a shorter report limited to 800 words or 16,000 bytes. Ctrl+C stops all specialists in this session, including detached ones. Use `/steer ID TEXT` to send instructions or `/stop ID` to stop one. Time limits start after the task leaves the queue. Token limits use reported usage and may overshoot by one response. Specialists can run in parallel. Worktree isolation requires a Git repository root and leaves a detached worktree in the Ultron state directory for review. Check `git worktree list` before removing a finished tree. The parent must integrate changes explicitly.

## Trust and limits

File tools accept absolute paths such as `/tmp/notes.txt`, `~/` paths and paths relative to the workspace, including `../`. In default mode, Ultron asks before each operation outside the workspace. The prompt shows the operation and resolved target. Type `y` and press Enter to allow it once. Enter on an empty prompt or Esc declines. A recursive search asks once for its target tree. Noninteractive approvals default to denial. When an undo would affect external files, review the paths and press `u` for the edit or `t` for the turn to confirm.

`ultron --yolo` skips external file prompts and shell confirmations. Both modes retain checks for private Ultron state, Git metadata, selected secret files, symlinks and stale edits. The standard macOS aliases for `/tmp`, `/var` and `/etc` resolve to their locations under `/private`.

Use trusted workspaces. Shell commands request approval by default. Granting shell access for the session leaves file tool prompts enabled. Extra blocked substrings are read from the profile’s `blacklist`, project `.ultron/blacklist` and `.clanker/blacklist`, one entry per line. Approved commands and configured MCP processes run with your OS permissions and can access files outside the workspace. Use an isolated environment when working with untrusted code. Interrupting a turn cannot roll back completed actions or guarantee termination of detached descendants.

Local state includes OAuth credentials, conversation and tool history, images from older sessions, memories and edit snapshots. Protect that directory. Context, file contents and tool results can be sent to the selected model. Web search sends queries to public search engines. General searches start with DuckDuckGo. News queries can start with Bing News. Fallbacks include Yahoo! JAPAN, Bing and Brave Search, depending on the requested time range. Clanker's plaintext configuration and account tokens are not migrated automatically.

### Compatibility notes

Ultron adapts Clanker’s tools and slash commands. Project guidance loads automatically. It uses its own JSON configuration, Rig conversation format and terminal controls. Imports bring in user and assistant text. Tree-sitter outlines cover Rust, Python, JavaScript, TypeScript, TSX and Go, with a fallback for other languages. PDF reading extracts text and supports page ranges. Use `include_images` with up to four selected pages for visual review. Previews use the same one-round image budget as screenshots. Background shell tools can list jobs, return the last N lines and resume reading from a previous `next_byte` offset. Web search tries another engine when one requires human verification, times out or returns no usable matches. Search engines can change their page layout or limit automated traffic. Local diagnostics rotate under `logs/` and omit prompt text and tool output. Provider and terminal behavior can differ across accounts and platforms.

## Build and test

Install stable Rust, Cargo, Git and a native build toolchain. Clone this repository, then use `cargo run --locked -p ultron --` for development. To install from source, run `./scripts/install-source.sh` or `.\scripts\install-source.ps1` on Windows.

Run `./scripts/check.sh` for formatting, Clippy with warnings denied, tests and a release build. Local streaming servers exercise real Rig tool calls, compaction, persistence and undo without account credentials. CI checks pushes and pull requests. It never publishes binaries.

## Release

Maintainers can select **Actions → Release → Run workflow** on main, then choose patch, minor or major. The GitHub CLI equivalent for a patch release is below.

```sh
gh workflow run release.yml --ref main -f release_type=patch
```

Four jobs build five binaries from the same version. Both Linux jobs, Windows and macOS run native release tests. A single Mac builds both Intel and Apple Silicon executables, verifies their architectures and checks ad hoc signatures. Releases and CI default to `macos-15-intel`. If GitHub cannot assign a Mac, choose **Re-run failed jobs**. The first retry uses the Apple Silicon pool (`macos-latest`) and reuses successful jobs. Later retries return to Intel.

After success the workflow commits the version and lockfile, pushes main and the tag together, and publishes four tarballs, one Windows ZIP and `SHA256SUMS`. If main moved during the build, the push fails safely. Pushing a tag alone never starts a release.

## License

Ultron’s original code and documentation use the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE), based on the [upstream template](https://github.com/the-shop/mitnc). The identifier is `LicenseRef-MITNC-1.0`.

Third-party dependencies and the supplied face artwork remain subject to their respective rights.
