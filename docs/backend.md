# Embedding Ultron

The `ultron-core` crate owns model selection, account access, tool execution and storage. It depends on Tokio and Rig. Ratatui, terminal input, the clipboard and the settings page live in the `ultron` binary crate.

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

A live frontend should display tool summaries and results, route approval questions to a dedicated prompt, and forward answers using each question's one-shot sender. The only affirmative shell responses are y and yes. Keep user drafts separate from approval input. Text arrives incrementally. The turn returns its final answer directly. The CLI wraps that return value in `Event::Done` for its own event loop. Aborting a Tokio task drops the active turn. Call `stop_agents` separately to terminate parallel specialist runs.

The provider adapter consumes SSE while fulfilling Rig's completion request. Rig handles tool selection and multi-turn history. Native tool calls, results and images are converted at the protocol boundary. Provider-specific replay data for the active round stays separate from user-visible text.
