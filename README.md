# Ultron

A terminal coding agent written in Rust. Rig runs model and tool turns in `ultron-core`. Ratatui renders an event stream from that library. The same backend also powers single-prompt runs and terminal settings.

![Ultron terminal with the startup face, current workspace and model](docs/terminal.png)

[Watch the boot sequence](docs/boot.webm) · [Backend integration](docs/backend.md) · [CI](https://github.com/Nightmare99/ultron/actions)

## Start here

Install stable Rust with Cargo, a native build toolchain, Git and the GitHub CLI. The private repository requires GitHub access.

```sh
gh repo clone Nightmare99/ultron
cd ultron
./scripts/install.sh
ultron config
```

The installer builds the locked workspace and installs to `~/.local/bin`. Set `ULTRON_BIN_DIR` to change the destination. On Windows use `.\scripts\install.ps1` in PowerShell. For development, run `cargo run --locked -p ultron --` from the clone.

Connect an account or set a provider key, then launch Ultron from the project you want it to work on. The launch screen accepts input immediately. Any key ends the animation. Use `--no-motion` or set `REDUCE_MOTION=1` for a static start.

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

Use `/rename Parser cleanup` to give the current conversation a name, even before sending a prompt. Names are unique throughout the profile, case-insensitive, and can include spaces. Unnamed sessions get a short title from the first prompt. `/history` and `/resume` open the same searchable list. Type a filter, move with ↑ and ↓, then press Enter. `/new` starts a fresh conversation.

Conversations live in `~/.ultron/sessions/`. Ultron copies older per-workspace sessions there on startup and keeps the originals for rollback. IDs remain stable through renames. Both names and IDs work with `--resume`. Open the same conversation in another directory to continue there. The current working directory determines where tools run. Undo records and workspace memories stay with the project that created them.

↑ and ↓ recall submitted prompts and slash commands across launches. Down past the newest entry restores the draft. Use Alt+↑ or Alt+↓ when a completion menu is open. Type part of a command and press Ctrl+R repeatedly to search backward. The last 1,000 entries are stored in `~/.ultron/history.json`. Adjacent duplicates, inputs over 128 KiB, attachments and approval answers are excluded.

## Providers

Open **F8**, `/settings`, `/config` or `ultron config` for terminal settings. Use ↑ and ↓ to choose a section, Enter to open it and Esc to go back. Accounts supports sign-in, model refresh and disconnect. Choose Models to select a model after signing in. A provider prefix distinguishes an account from a separate API key.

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

### Configuring models without leaving the terminal

Open **F7** or `/model`. Press `/` to filter, Enter to select, `a` to add, `e` to edit or `d` to remove local settings. Press `r` on an account model to refresh its catalog. You can also run `/refresh chatgpt`, `/refresh copilot` or `/refresh antigravity`. The CLI equivalent is `ultron refresh chatgpt`.

Move between fields with Tab or ↑ and ↓. Use ← and → for enumerated values. Ctrl+U clears a text field. Enter saves and selects the model. Esc backs out. The form supports provider, model ID, optional alias, effort, API base URL, environment variable name for the key, context and output limits, timeout, temperature and the Copilot endpoint. Account logins use their own host and credentials. ChatGPT controls output limits and sampling.

Use `/effort` to see the selected model’s levels, `/effort high` to select one, and `/effort default` to remove the override. Discovered account levels take precedence over family defaults. For custom IDs, the server decides which settings are supported.

For remote access, `ultron openai-login --manual --no-browser` accepts the complete callback URL at a hidden prompt. Google login also accepts these flags. Keep callback URLs private.

## Working in the terminal

| Action | Controls |
| --- | --- |
| Discover commands | Type `/`, use arrows, Tab to complete and Enter to choose. F1 opens help. |
| Compose | Enter sends. Alt+Enter inserts a line. F5 expands the editor. Use Ctrl+Enter where supported, or F5 followed by Enter. Ctrl+V reads the system clipboard, including PNG image input. |
| Navigate | Mouse wheel and Page Up or Page Down scroll inside the active view. Drag to copy text. F3 shows activity, F2 shows specialists, F4 shows file changes and F6 shows memory. |
| Review and undo | `/changes`, `/undo` or `/undo turn`. Ultron checks the current file against recorded output before restoring it. In F4, use ← and → to select an edit. Press u twice to undo it or t twice to undo the turn. The inline preview shows numbered lines and counts for the entire file. F4 opens the complete diff for recorded file-tool edits. |
| Manage context | `/compact`, `/history`, `/restore`, `/clear` or `/import`. Import reads local Codex, Claude Code, Copilot CLI or OpenCode conversations for the workspace. It imports prose and omits tool payloads. |
| Work with memory | `/remember TEXT`, `/remember global TEXT`, `/memories QUERY`, `/revise ID TEXT`, `/forget ID`. A successful save shows the memory title, scope and ID. Search titles and contents with F6 or `/memories QUERY`. All keywords must match, in any order. Removing a memory leaves earlier conversation records intact. Memories default to the workspace. |
| Adjust behavior | `/effort`, `/theme`, `/motion`, `/config`, `/mcp`, `/workflow`, `/skill`. Effort support depends on the selected model. |
| Send follow-ups | Submit text during a running turn. Ultron queues it until the next model call or starts another turn when the current reply finishes. |
| Answer a question | ↑ and ↓ select, Space toggles multiple selections, Enter confirms and Esc cancels when allowed. Shell approval defaults to No. |
| View output | Markdown replies support headings, emphasis, lists, tables and highlighted code. Notifications render Markdown once in a padded, muted panel with emoji removed. Change the color under `/theme` → Notification bg. F3 shows activity and `/logs` shows recent diagnostic entries. |
| Continuous work | `/loop GOAL` starts repeated turns. Type `/loop off` to finish the current turn. Ctrl+C interrupts. |
| Leave | Esc dismisses, Ctrl+C interrupts, Ctrl+D quits. `/reload` relaunches the installed executable. |

## Context and images

Ultron checks the estimated input size before each inference, including tool rounds. Under **Settings → Conversation**, set the trigger percentage (80% by default), the fallback history size for an unknown model window and how many recent turns to keep (four by default, space permitting). You can set an explicit model input limit in F7. `/compact` runs the same process on demand.

Older exchanges become bounded notes that are merged in order. The current task list is carried forward. If summarization fails, Ultron retains excerpts. The visible transcript stays intact.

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

The [operating prompt](crates/core/src/system.md) adapts Clanker’s instructions. Replies use the composed, imperious voice of the comics’ Ultron, with dry wit aimed at defects. Ask for a different tone or a specific output format when needed. Workspace `AGENTS.md` guidance is available through the project-instructions tool. User and project `instructions.md` files under `.ultron` and `.clanker` are added automatically. Ultron looks for these extensions under project and personal `.ultron`, then `.clanker` and `.agents` directories.

- `skills/NAME/SKILL.md` holds skill instructions.
- `workflows/NAME.md` holds a reusable prompt.
- `agents/NAME.md` defines a specialist. YAML front matter accepts `name`, `description`, `model` and a `tools` allowlist.

Use F2 or `/tasks` to see specialist progress, evidence and results. Use `/steer ID TEXT` to send instructions or `/stop ID` to stop one. Time limits start after the task leaves the queue. Token limits use reported usage and may overshoot by one response. Specialists can run in parallel. Worktree isolation requires a Git repository root and leaves a detached worktree in the Ultron state directory for review. Check `git worktree list` before removing a finished tree. The parent must integrate changes explicitly.

## Trust and limits

File tools accept absolute paths such as `/tmp/notes.txt`, `~/` paths and paths relative to the workspace, including `../`. In default mode, Ultron asks before each operation outside the workspace. The prompt shows the operation and resolved target. Type `y` and press Enter to allow it once. Enter on an empty prompt or Esc declines. A recursive search asks once for its target tree. Noninteractive approvals default to denial. When an undo would affect external files, review the paths and press `u` for the edit or `t` for the turn to confirm.

`ultron --yolo` skips external file prompts and shell confirmations. Both modes retain checks for private Ultron state, Git metadata, selected secret files, symlinks and stale edits. The standard macOS aliases for `/tmp`, `/var` and `/etc` resolve to their locations under `/private`.

Use trusted workspaces. Shell commands request approval by default. Granting shell access for the session leaves file tool prompts enabled. Extra blocked substrings are read from the profile’s `blacklist`, project `.ultron/blacklist` and `.clanker/blacklist`, one entry per line. Approved commands and configured MCP processes run with your OS permissions and can access files outside the workspace. Use an isolated environment when working with untrusted code. Interrupting a turn cannot roll back completed actions or guarantee termination of detached descendants.

Local state includes OAuth credentials, conversation and tool history, images from older sessions, memories and edit snapshots. Protect that directory. Context, file contents and tool results can be sent to the selected model. Web search sends queries to DuckDuckGo and depends on its HTML interface. Clanker's plaintext configuration and account tokens are not migrated automatically.

### Compatibility notes

Ultron includes the tools listed in Clanker’s tool guide and its slash commands. It uses its own JSON configuration, Rig conversation format and terminal controls. Imports bring in user and assistant text. Tree-sitter outlines cover Rust, Python, JavaScript, TypeScript, TSX and Go, with a fallback for other languages. PDF reading extracts text and supports page ranges. It does not perform OCR. Web search uses DuckDuckGo’s HTML endpoint. Local diagnostics rotate under `logs/` and omit prompt text and tool output. Provider and terminal behavior can differ across accounts and platforms.

## Build and test

Run `./scripts/check.sh` for formatting, Clippy with warnings denied, tests and the release build. The end-to-end test uses a local streaming server. It exercises real Rig tool calls, persistence and undo without account credentials. CI builds Linux, macOS and Windows artifacts. Pushing a version tag such as `v0.1.0` also packages the binaries and checksums into a GitHub release. `ultron --check-update` uses the authenticated GitHub CLI to display the latest release.

## License

Ultron’s original code and documentation use the [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE), based on the [upstream template](https://github.com/the-shop/mitnc). The identifier is `LicenseRef-MITNC-1.0`.

Clanker material retains its [original MIT notice](LICENSE-CLANKER). Third-party dependencies and the supplied face artwork remain subject to their respective rights.
