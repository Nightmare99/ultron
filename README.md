# Ultron

A terminal coding agent written in Rust. Rig runs model and tool turns in `ultron-core`. Ratatui renders an event stream from that library. The same backend also powers single-prompt runs and a local settings page.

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
ultron --resume SESSION_ID
```

## Providers

Run `ultron config` to open the loopback settings page. It lists accounts and model names, supports login and disconnect, and edits the default model and advanced JSON settings. Stop it with Ctrl+C. In the terminal, type `/model` and select a model after signing in. A provider prefix distinguishes an account from a separate API key.

| Model prefix | Setup |
| --- | --- |
| `chatgpt:` | `/openai-login` opens a browser and receives a PKCE callback on localhost port 1455. |
| `copilot:` | `/copilot-login` shows a GitHub device code. Complete it in the browser with an eligible account. |
| `antigravity:` | `/antigravity-login` uses Google OAuth and ports 51121–51126. See the caveat below. |
| `openai:` or `responses:` | Set `OPENAI_API_KEY`. Optional `OPENAI_BASE_URL` includes the API version path, usually `/v1`. Choose Chat Completions or Responses respectively. |
| `azure:` | Use a deployment name. Set `AZURE_OPENAI_API_KEY` and `AZURE_OPENAI_ENDPOINT`. Override `AZURE_OPENAI_API_VERSION` as needed. |
| `anthropic:` | Set `ANTHROPIC_API_KEY` and optionally `ANTHROPIC_BASE_URL`. |
| `ollama:` | Run a local model with tool support. `OLLAMA_HOST` defaults to `http://localhost:11434`. |

**Account integrations are experimental.** They follow Clanker's client protocols. Provider-side access rules, supported models, headers and streaming formats can change. The Google integration is unofficial. Clanker's login notice reports account bans. Supply `ANTIGRAVITY_CLIENT_SECRET` for the installed OAuth client and set `ANTIGRAVITY_CLIENT_ID` if you use a different registration. No client secret is bundled. Login discovers models and stores the account locally. Remove a cached login with `ultron logout chatgpt`, `ultron logout copilot` or `ultron logout antigravity`. Disconnecting clears local data only.

## Working in the terminal

| Action | Controls |
| --- | --- |
| Discover commands | Type `/`, use arrows, Tab to complete and Enter to choose. F1 opens help. |
| Compose | Enter sends. Alt+Enter inserts a line. F5 expands the editor. Use Ctrl+Enter where supported, or F5 followed by Enter. Ctrl+V reads the system clipboard, including PNG image input. |
| Navigate | Up and Down recall prompts. Page Up and Page Down scroll. F3 shows activity, F2 shows specialists, F4 shows file changes and F6 shows memory. |
| Review and undo | `/changes`, `/undo` or `/undo turn`. Ultron checks the current file against recorded output before restoring it. Only file-tool edits are recorded. |
| Manage context | `/compact`, `/history`, `/restore`, `/clear` or `/import`. Import reads local Codex, Claude Code, Copilot CLI or OpenCode conversations for the workspace. It imports prose and omits tool payloads. |
| Work with memory | `/remember TEXT`, `/memories QUERY`, `/forget ID`. Memories default to the workspace. The agent can also save global preferences. |
| Adjust behavior | `/effort`, `/theme`, `/motion`, `/config`, `/mcp`, `/workflow`, `/skill`. Effort support depends on the selected model. |
| Continuous work | `/loop GOAL` starts repeated turns. Type `/loop off` to finish the current turn. Ctrl+C interrupts. |
| Leave | Esc dismisses, Ctrl+C interrupts, Ctrl+D quits. `/reload` relaunches the installed executable. |

## Configuration and extensions

State lives under `~/.ultron` or `ULTRON_HOME`. A minimal `config.json` can look like this.

```json
{
  "model": "local",
  "models": {"local": "ollama:qwen3-coder"},
  "motion": true,
  "theme": "ember",
  "max_turns": 80,
  "compact_bytes": 320000,
  "blocked_commands": ["git push --force"],
  "disabled_tools": [],
  "mcp": {}
}
```

Themes are `ember`, `glacier` and `moss`. The optional `banner` replaces the title line. Under `mcp`, give each server a name and either a `command` with `args` and optional `env` for stdio, or a `url` for streamable HTTP. Configured servers initialize at turn startup. Use trusted servers only.

The [operating prompt](crates/core/src/system.md) comes from Clanker. Workspace `AGENTS.md` guidance is available through the project-instructions tool. User and project `instructions.md` files under `.ultron` and `.clanker` are added automatically. Ultron looks for these extensions under project and personal `.ultron`, then `.clanker` and `.agents` directories.

- `skills/NAME/SKILL.md` holds skill instructions.
- `workflows/NAME.md` holds a reusable prompt.
- `agents/NAME.md` defines a specialist. YAML front matter accepts `name`, `description`, `model` and a `tools` allowlist.

Specialists can run in parallel. Worktree isolation requires a Git repository root and leaves a detached worktree in the Ultron state directory for review. Check `git worktree list` before removing a finished tree. The parent must integrate changes explicitly.

## Trust and limits

Use trusted workspaces. File tools reject traversal, symlinks, selected secret paths and stale edits. Shell commands request approval by default. `--yolo` skips shell confirmations. Approved commands and configured MCP processes run with your OS permissions and can access files outside the workspace. Use an isolated environment when working with untrusted code. Interrupting a turn cannot roll back completed actions or guarantee termination of detached descendants.

Local state includes OAuth credentials, conversation and tool history, pasted images, memories and edit snapshots. Protect that directory. Context, file contents and tool results can be sent to the selected model. Web search sends queries to DuckDuckGo and depends on its HTML interface. Clanker's plaintext configuration and account tokens are not migrated automatically.

This is an initial Rust port. Remaining differences include a regex-based symbol outline, simpler Markdown rendering and theme options, text-only session imports, and a session activity view in place of Clanker's full logging interface. Live account compatibility requires verification with each provider.

## Build and test

Run `./scripts/check.sh` for formatting, Clippy with warnings denied, tests and the release build. The end-to-end test uses a local streaming server. It exercises real Rig tool calls, persistence and undo without account credentials. CI builds Linux, macOS and Windows artifacts. Pushing a version tag such as `v0.1.0` also packages the binaries and checksums into a GitHub release. `ultron --check-update` uses the authenticated GitHub CLI to display the latest release.

Clanker's MIT notice is retained in [LICENSE](LICENSE). The supplied face artwork is included for this private project.
