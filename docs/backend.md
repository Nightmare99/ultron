# Embedding Ultron

The `ultron-core` crate owns model selection, account access, tool execution and storage. It depends on Tokio and Rig. Ratatui, terminal input, the clipboard and the settings page live in the `ultron` binary crate.

`Backend::open` works with an empty profile. `Backend::models()` lists discovered account models, local aliases, model options and explicit selections. The saved selection takes priority over the `ULTRON_MODEL` fallback. An empty `Backend::model` means that the user has yet to choose one. Check `Backend::has_model()` before submitting a prompt. It checks the selection and leaves authentication to the provider. If the selection is missing, `turn` returns an error before recording the turn. Keep any pending input while offering account login or manual setup. After signing in, reload the list and let the user choose. Call `Backend::logout(provider)` to update the active backend and clear a matching saved selection.

Call `Backend::select_model(name)` to persist a configured name or explicit `provider:model`. A clone executing a turn picks up the latest selection at the next main-agent request, even within a tool loop. Keep using `queue_followup`. The active turn emits `Event::ModelChanged(name)` when it adopts a new selection. Existing requests, retries, tools and running specialists finish on their original configuration. The next model receives the conversation and tool results with its own credentials, context budget, effort and pricing. Switching clears signed reasoning and the previous token reading. An explicit summary model stays selected independently.

To show update information, call `Store::latest_release(false)` from a background task. It returns a `Release` with the installed version, latest stable tag, release URL and availability flag. Pass `true` to bypass the five-minute cache on a manual check. Frontends decide when to run this optional request and should respect `Settings::check_updates` on startup. Opening a backend alone makes no release request.

Construct a `Store` for an explicit project and profile. Keep one `Backend` per active conversation and run one turn at a time on that conversation. Clones share job, subagent and read state. A new frontend can start with the following pattern.

```rust
use ultron_core::{Backend, Event, channel};

async fn submit(agent: Backend, prompt: String) -> anyhow::Result<String> {
    let (tx, mut events) = channel();
    let mut task = tokio::spawn(async move {
        agent.turn(prompt, None, tx).await
    });
    loop {
        tokio::select! {
            result = &mut task => return result?,
            Some(event) = events.recv() => match event {
                Event::Text(delta) => print!("{delta}"),
                Event::Notice(note) => eprintln!("{note}"),
                Event::Question { reply, .. } => {
                    // A headless consumer can decline by default.
                    let _ = reply.send(String::new());
                }
                _ => {}
            }
        }
    }
}
```

Use `Store::new(project, profile)` with absolute paths to avoid changing the process working directory. Use `Backend::open(store)` to start and `reset(Some(session_id))` to resume. Pass encoded PNG bytes as the optional second argument of `turn`. `Backend::login` uses the same channel for browser and device-code progress.

Handle `Event::Thinking(delta)` as ephemeral display text. Combine adjacent chunks and start a new block when switching to or from `Event::Text`. Never append it to the answer, saved transcript or prompt. Providers can omit these events entirely. Compaction requests and subagent previews do not send them to the main conversation.

Use `Event::Usage(input, output)` for the total tokens consumed on each provider call. `Event::CacheUsage { read, written }` gives the cache breakdown when available. Both values are already counted in input. Cache metadata belongs only in outgoing native Messages requests. Preserve tool order and the stable system prefix when adding context.

Render `Event::Result` for successful, empty and failed calls. Long results can use an inline preview and an activity view. Questions and notifications have dedicated events. Successful file operations emit `Event::FileChange` with counts, numbered lines and preview state. Use `Change::review()` to display a stored edit in full. The model receives the unified diff.

For successful `load_skill` and `load_agent` calls, the first two lines of `Event::Result` contain the source and path, then the description. A blank line separates them from the Markdown body. The model receives the extension metadata with its instructions.

For a successful text `read_file`, `Event::Result` starts with the number of numbered lines selected before truncating the preview. The model still receives the numbered source text. Image and PDF reads retain their attachment and page details.

For `execute_shell`, `Event::Tool` carries the complete command. `Event::Result` carries the exit status and captured tail (up to 64 KiB) or the failure message. The agent's context budget is independent of the activity view.

Use `Backend::shell_runs()` to list launched commands newest first, including background jobs and subagents. Keep the selected ID stable across refreshes. When a command crosses `Settings::foreground_promote_after_seconds` (default 30, zero disables), its existing `ShellRun` changes to background and the tool result gives its job ID. `shell_output(id, ShellPage::Tail)` returns the latest page of combined stdout and stderr. Page backward with `ShellPage::Before(page.start)` or forward with `ShellPage::From(page.next)`. These are byte offsets. Treat command output as untrusted terminal text.

After confirming the selected ID with the user, call `stop_shell(id)` to stop one process group. Foreground tools report the stop in their result. Background jobs expose it through their status and notify the owning agent on its next tool-enabled inference. Session snapshots retain captures without keeping processes alive. History ends when the backend releases the session.

Use `store.todos(&agent.session)` to restore the current workspace's session plan. Each `Todo` has `content`, `status` and an optional `active_form` for in-progress work. The TUI routes `todo_write`, `todo_update` and `todo_read` events to the plan above the composer. If the JSON result is truncated, read the plan from the store.

A live frontend should display tool summaries and results, route approval questions to a dedicated prompt, and forward answers using each question's one-shot sender. Offer the labels from `Question.choices` as supplied. For approvals, y or yes approves once. The explicit session approval label applies to shell commands until reset. Default to declining. External file tool requests use a one-shot approval question. A single approval covers one operation at the displayed path, including the descendants of a recursive search. `Backend::yolo` skips this prompt. Store paths in `Change` are workspace-relative for local files and absolute for external files. Frontends should confirm external paths before invoking the explicit `Store::undo` or `Store::undo_at` APIs. Keep user drafts separate from approval input. Text arrives incrementally. The turn returns its final answer directly. The CLI wraps that return value in `Event::Done` for its own event loop. Aborting a Tokio task drops the active turn.

For a session-wide interruption, call `Backend::interrupt()`. It cancels the current turn, clears queued follow-ups, and stops specialist and background shell jobs, including jobs from prior turns. It returns true if background work was active. Cancel frontend-owned tasks such as login and discard events queued by old senders. Await the interrupted task before starting a new turn on the same session so the previous turn can finish saving its recovery record. Local cancellation cannot retract completed changes or operations already accepted by remote services.

Use `store.sessions()` to list IDs and names. Pass either to `reset` and access the canonical ID via `agent.session`. `store.rename(&agent.session, name)` updates the public name under a profile lock. A separate lock serializes turns for each conversation. On cancellation or provider failure Ultron saves the latest compacted history, completed tool exchanges, delivered follow-ups and any partial visible response. An unfinished tool batch is omitted from the protocol history and can leave short recovery notes. A connected frontend receives an `Event::Notice` when progress was saved or recovery failed. A saved prompt alone does not trigger a success notice. The next request estimates context again. The next turn can use that context without replaying incomplete protocol messages. Render `Activity::Interrupted` as a short status. This entry also represents legacy recovery records that contained raw tool excerpts. Loading the conversation leaves the original file intact.

Use `session.into_activity()` to rebuild a conversation for display. The iterator merges `Session::transcript` with saved intermediate assistant text, bounded tool reports, file previews, notifications and automatic compaction markers at the original message positions. Older sessions fall back to their saved message pairs. These entries have no side effects and must never be resubmitted as agent input. Automatic login notices, interactive prompts and thinking are excluded. The session file can contain sensitive command and tool output even after context compaction.

Call `store.fork(&agent.session, optional_name)` between turns, then `agent.reset(Some(copy.id))` with the returned session. The store checks the source turn lock, allocates a unique name under the profile lock and copies the persisted transcript and model context. The copy has an independent ID and undo history.

For Clanker imports, `store.imports("clanker")` lists workspace snapshot IDs and titles, newest first. Pass the selected ID to `store.import("clanker", id)` to persist a new profile session and return its transcript. Call `agent.reset(Some(session.id))` to continue with the current Ultron model. Importing makes no provider requests.

Use `queue_followup` to send instructions while the model is busy. To edit the newest waiting message, call `pop_followup`. It atomically withdraws the message and returns its text. If it returns `None`, leave the draft and visible queue alone because the worker may already have claimed the batch. Withdraw any locally deferred messages first.

Each `Event::FollowUp` marks one message consumed from the queue. The backend preserves the batch across retries and inserts it into conversation history at that tool boundary. Record the event in the visible transcript once. Subagent steering uses the same ordering. On completion, use `take_pending` to check for late arrivals. `Backend::refresh_models` updates an account without signing in again.

Use `Backend::agent_runs()` for a snapshot of session runs in reverse submission order. Track the selected `AgentRun` by `id`. The snapshot includes status, task, model, elapsed seconds, token usage and limits, pending instructions, the current tool, chronological activity summaries and a bounded streaming preview. The final report, workspace and change paths are available when the worker returns. Poll while the monitor is open, including when a detached worker outlives the main turn. For active runs, call `steer(id, text)` to queue instructions or `stop_agent(id)` to cancel a single job. `Backend::agents()` still provides the text report for tools.

The provider adapter consumes SSE while fulfilling Rig's completion request. Rig handles tool selection and multi-turn history. Native tool calls, results and images are converted at the protocol boundary. Provider-specific replay data for the active round stays separate from user-visible text.

## Account limits

Call `store.account_quota(provider).await` for a connected `chatgpt`, `copilot` or `antigravity` login. The independent requests use existing account credentials and never invoke the selected model. Keep their lifetime separate from `Backend::turn` and drop them when the view closes. These experimental endpoints can return different fields for different plans.

`AccountQuota` contains the optional plan and a list of `QuotaLimit` readings. `remaining_percent` is on a 0–100 scale. The optional `remaining` and `total` fields are in the units named by the label. Missing readings and unlimited allowances are distinct from an exhausted allowance. `resets_at` is a UTC Unix timestamp in seconds. Refresh before assuming a reset has taken effect. Failed reads return a displayable error without provider payloads or credentials.

## Progress and guidance

Render `Event::Notification(level, markdown)` once. System notices remain separate. `Event::Compaction` carries segment and merge counts followed by the number of messages summarized and retained. Keep the progress display transient and reset it on cancellation or error.

Before the response stream begins, transient HTTP failures can repeat the current serialized completion request. The main turn emits `Event::Notice` with the reason and delay. Keep the same turn alive through the delay. Calling `Backend::interrupt()` cancels the wait. The backend handles context overflow separately and preserves the existing retry for unsupported thinking options.

For Claude 5, a changed conversation prefix invalidates the native Messages thinking blocks and Copilot's signed Chat fields (`reasoning_opaque`, `reasoning_text`, `reasoning_content`). This reset is performed by the chat model even when a separate provider produces the summary. A successful compact operation invalidates them only when it actually replaces a prefix. For an explicit binding or signature rejection, the adapter can retry once before streaming without those blocks, preserving the thinking option and the completed tool exchange. This recovery excludes manual extended thinking. Look for `replay.reset`, `reason=thinking_prefix` and `reason=thinking_signature` in diagnostics. No signature or block contents are logged.

The backend loads scoped AGENTS files at the start of each turn and on file-tool access. Their contents enter the system context separately from the persisted transcript. Frontends should handle approval requests for parent directories like other external file approvals.

`Backend::context_usage(&session)` returns the current context measurement. Use `Event::Context` to update a live gauge. If `history_bytes` is set, the capacity and usage refer to the fallback history byte budget. For known models the units are tokens. Show an estimate when `estimated` is true. Divide by the full `capacity` for the meter. `compact_percent` is the effective percentage used to trigger compaction before a request, including the history fallback and any lower prompt ceiling. Refresh on session and model changes. Preserve live measurements while a settings view is open.

## Diagnostics and compaction

`Backend::filtered_logs(query)` accepts space-separated terms including `session` and `errors`. Use the session and turn IDs to follow one request through child agents, provider attempts and context checks. Log categories and metadata only. Never pass raw provider errors or user content to the file logger.

`Settings::compaction_model` accepts a configured alias or provider-qualified ID. An empty string follows the current model. Validate choices with `Backend::valid_model_choice`. The calling model controls the trigger and retained tail. Each summary worker uses its own input budget and connection settings. Model usage includes summary calls, but those calls leave the main context gauge unchanged.

## Usage accounting

`Backend::usage()` returns a conversation's persisted `UsageReport`. Load it before the first turn and call `report.record(row)` on each `Event::ModelUsage(row)`. Each row attributes the same tokens as the existing `Usage` and `CacheUsage` events. Avoid counting both. Rows group requests by resolved model and `UsageKind`. Detached workers write to their parent conversation. History forks start with no charges.

Set `cost_input`, `cost_output`, `cost_cache_read` and `cost_cache_creation` on `ModelOptions` in USD per million tokens. Show `estimated_usd` only when `has_estimate()` is true, and label it as partial when `incomplete()` is true. This estimate covers reported usage on completed responses. It cannot determine prices for missing rates, aborted streams or provider-side charges.
