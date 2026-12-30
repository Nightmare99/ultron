use anyhow::{Context, Result, bail};
use clap::Parser;
use std::io::{self, Write};
use ultron_core::{Backend, Compaction, Event, Sender, Store, channel};
mod app;
mod config;
mod cost;
mod library;
mod settings;
mod view;

#[derive(Parser)]
#[command(
    version,
    about = "Ultron · a terminal coding agent",
    after_help = "Commands: logs [filter], usage, config, copilot-login, openai-login, antigravity-login, logout <provider>, models, refresh [provider], skills, agents, skill <name> <task>, agent <name> <task>\nStart without a prompt for the terminal interface."
)]
struct Args {
    #[arg(short, long)]
    model: Option<String>,
    #[arg(short, long)]
    provider: Option<String>,
    #[arg(short, long)]
    resume: Option<String>,
    /// Give a new or resumed conversation a unique name
    #[arg(long, conflicts_with = "rename")]
    name: Option<String>,
    /// Rename the saved conversation selected with --resume and exit
    #[arg(long, requires = "resume")]
    rename: Option<String>,
    #[arg(long)]
    history: bool,
    #[arg(long)]
    memories: bool,
    /// Skip confirmation for shell commands and file tools outside the workspace
    #[arg(long)]
    yolo: bool,
    /// Check the latest stable release and print JSON without installing it
    #[arg(long)]
    check_update: bool,
    #[arg(long)]
    no_motion: bool,
    /// Suppress browser launch for login
    #[arg(long)]
    no_browser: bool,
    /// Paste a hidden loopback URL for remote login
    #[arg(long)]
    manual: bool,
    #[arg(trailing_var_arg = true)]
    prompt: Vec<String>,
}
// Single-prompt mode keeps stderr bounded even for long activity reports.
fn preview(s: &str, limit: usize) -> String {
    if s.len() > limit {
        format!("{}…", &s[..s.floor_char_boundary(limit)])
    } else {
        s.to_owned()
    }
}
fn login(cmd: &str) -> Option<&'static str> {
    match cmd.trim_start_matches('/') {
        "openai-login" => Some("chatgpt"),
        "copilot-login" => Some("copilot"),
        "antigravity-login" => Some("antigravity"),
        _ => None,
    }
}
async fn run(b: Backend, cmd: String, png: Option<Vec<u8>>, tx: Sender) {
    let result = if let Some(provider) = cmd.strip_prefix("/refresh ") {
        b.refresh_models(provider.trim())
            .await
            .map(|names| format!("Refreshed {provider} · {} models", names.len()))
    } else if let Some(p) = login(&cmd) {
        b.login(p, tx.clone()).await
    } else {
        b.turn(cmd, png, tx.clone()).await
    };
    let _ = tx.send(Event::Done(result));
}
#[tokio::main]
async fn main() -> Result<()> {
    let mut args = Args::parse();
    // trailing_var_arg retains flags after the command verb.
    if let Some(verb) = args.prompt.first().cloned()
        && login(&verb).is_some()
    {
        for flag in args.prompt.drain(1..) {
            match flag.as_str() {
                "--manual" => args.manual = true,
                "--no-browser" => args.no_browser = true,
                _ => bail!("Unknown option {flag}"),
            }
        }
    }
    let store = Store::current()?;
    if args.check_update {
        println!(
            "{}",
            serde_json::to_string(&store.latest_release(true).await?)?
        );
        return Ok(());
    }
    let mut b = Backend::open(store)?;
    if args.history {
        for (id, title) in b.store.sessions()? {
            println!("{title}  ·  {id}")
        }
        return Ok(());
    }
    if args.memories {
        println!("{}", b.store.memories("")?);
        return Ok(());
    }
    if let Some(key) = args.resume {
        b.reset(Some(key))?;
    }
    let rename = args.rename.is_some();
    if let Some(name) = args.name.or(args.rename) {
        let name = b.store.rename(&b.session, &name)?;
        if rename {
            println!("Renamed to {name}");
            return Ok(());
        }
    }
    if let Some(model) = args.model {
        b.model = model
    }
    if let Some(p) = args.provider {
        anyhow::ensure!(
            b.has_model(),
            "Specify a model with -m when using --provider without a default."
        );
        let target = b.target();
        b.model = format!("{p}:{}", target.split_once(':').map_or(target, |(_, m)| m));
    }
    b.yolo = args.yolo;
    let cmd = args.prompt.join(" ");
    match cmd.as_str() {
        "" | "config" | "settings" => return app::start(b, args.no_motion, !cmd.is_empty()).await,
        _ if cmd.starts_with("config ") => bail!("Use ultron config to open terminal settings"),
        _ if cmd == "logs" || cmd.starts_with("logs ") => {
            println!("{}", b.filtered_logs(cmd[4..].trim())?);
            return Ok(());
        }
        "usage" | "cost" => {
            println!("{}", cost::report(&b.usage()?, 80));
            return Ok(());
        }
        "refresh" => {
            println!("{}", b.refresh_models("chatgpt").await?.join("\n"));
            return Ok(());
        }
        _ if cmd.starts_with("refresh ") => {
            println!("{}", b.refresh_models(cmd[8..].trim()).await?.join("\n"));
            return Ok(());
        }
        "skills" | "agents" => {
            for (name, entry) in b.store.catalog(&cmd) {
                println!(
                    "{name}  ·  {}\n  {}\n  {}",
                    entry.source,
                    entry.description(),
                    entry.path.display()
                );
            }
            return Ok(());
        }
        "models" => {
            let models = b.models();
            if models.is_empty() {
                eprintln!(
                    "No models configured. Open ultron and press F7 to sign in or add a model."
                );
            } else {
                println!("{}", models.join("\n"));
            }
            return Ok(());
        }
        _ if cmd.starts_with("logout ") => return b.logout(cmd[7..].trim()),
        _ => {}
    }
    let cmd = if cmd.starts_with("agent ") || cmd.starts_with("skill ") {
        format!("/{cmd}")
    } else {
        cmd
    };
    let (tx, mut rx) = channel();
    let connecting = login(&cmd).is_some();
    if !connecting {
        anyhow::ensure!(
            b.has_model(),
            "No model selected. Open ultron and press F7 to sign in or add a model, or pass -m provider:model."
        );
        b.store.remember_command(&cmd)?;
    }
    let mut manual = None;
    let task = if let Some(provider) = login(&cmd) {
        let b = b.clone();
        let mut options = ultron_core::LoginOptions {
            no_browser: args.no_browser,
            manual: None,
        };
        if args.manual && provider != "copilot" {
            let (send, recv) = tokio::sync::oneshot::channel();
            manual = Some(send);
            options.manual = Some(recv);
        }
        tokio::spawn(async move {
            let result = b.login_with(provider, tx.clone(), options).await;
            let _ = tx.send(Event::Done(result));
        })
    } else {
        tokio::spawn(run(b.clone(), cmd, None, tx))
    };
    let mut usage = ultron_core::UsageReport::default();
    let mut showing_thinking = false;
    loop {
        let event = tokio::select! {
            e = rx.recv() => e.context("Agent closed")?,
            _ = tokio::signal::ctrl_c() => {
                task.abort();
                b.interrupt();
                let _ = task.await;
                bail!("Interrupted")
            }
        };
        if showing_thinking && !matches!(event, Event::Thinking(_)) {
            eprintln!();
            showing_thinking = false;
        }
        match event {
            Event::Thinking(text) => {
                use std::io::IsTerminal;
                if io::stderr().is_terminal() {
                    if !showing_thinking {
                        eprint!("  Thinking  ");
                        showing_thinking = true;
                    }
                    eprint!(
                        "{}",
                        text.replace(|c: char| c.is_control() && c != '\n' && c != '\t', "")
                    );
                }
            }
            Event::Text(text) => {
                print!("{text}");
                io::stdout().flush()?
            }
            Event::Compaction(Compaction::Summarizing { current, total }) => {
                eprintln!("Compacting context · segment {current}/{total}")
            }
            Event::Compaction(Compaction::Merging { current, total }) => {
                eprintln!("Merging notes · {current}/{total}")
            }
            Event::Notification(level, text) => eprintln!("{level:?}  {text}"),
            Event::Notice(text) => {
                eprintln!("{text}");
                if let Some(send) = manual.take() {
                    let answer =
                        rpassword::prompt_password("Paste the full callback URL (hidden) > ")?;
                    let _ = send.send(answer);
                }
            }
            Event::ModelUsage(row) => usage.record(row),
            Event::ModelChanged(name) => eprintln!("Using {name}"),
            Event::CacheUsage { read, written } => {
                eprintln!("    Cache · {read} read · {written} written")
            }
            Event::FileChange(change) => eprintln!("    {}", change.summary()),
            Event::Tool(name, args) => eprintln!("  › {name} {}", preview(&args, 160)),
            Event::Result(name, out) => {
                let text = view::result_text(&name, &preview(&out, 4000));
                for line in text.lines() {
                    eprintln!("    {line}");
                }
            }
            Event::Question {
                prompt,
                approval,
                choices,
                reply,
            } => {
                use std::io::IsTerminal;
                eprintln!("{prompt}");
                if let Some(c) = &choices {
                    for (i, opt) in c.options.iter().enumerate() {
                        eprintln!("  {}. {opt}", i + 1)
                    }
                    if c.multi_select {
                        eprintln!("Select numbers separated by commas.")
                    }
                    if c.allow_other {
                        eprintln!("Type your own answer or o for Other.")
                    }
                    if c.allow_cancel {
                        eprintln!("Enter 0 to cancel.")
                    }
                }
                eprint!("{} ", if approval { "[y/N]" } else { ">" });
                let mut answer = String::new();
                if !approval || io::stdin().is_terminal() {
                    io::stdin().read_line(&mut answer)?;
                }
                let mut answer = answer.trim().to_owned();
                if let Some(c) = choices
                    && !(approval
                        && matches!(answer.to_lowercase().as_str(), "y" | "n" | "yes" | "no"))
                {
                    if answer == "0" || answer.is_empty() {
                        answer.clear()
                    } else if answer == "o" && c.allow_other {
                        answer.clear();
                        eprint!("Other > ");
                        io::stdin().read_line(&mut answer)?;
                    } else if let Some(values) = answer
                        .split([',', ' '])
                        .filter(|x| !x.is_empty())
                        .map(|x| {
                            c.options
                                .get(x.parse::<usize>().ok()?.checked_sub(1)?)
                                .cloned()
                        })
                        .collect::<Option<Vec<_>>>()
                    {
                        if values.len() > 1 && !c.multi_select {
                            bail!("Choose one answer")
                        }
                        answer = values.join(", ")
                    } else if !c.allow_other {
                        bail!("Choose a listed answer")
                    }
                    if answer.trim().is_empty() && !c.allow_cancel {
                        bail!("Answer required")
                    }
                }
                let _ = reply.send(answer.trim().into());
            }
            Event::Done(r) => {
                let total = usage.total();
                if total.has_estimate() {
                    eprintln!(
                        "Estimated cost   {}   ·   {} tokens",
                        cost::price(&total),
                        total.tokens()
                    );
                }
                let text = r?;
                if connecting {
                    println!("{text}")
                } else {
                    println!()
                }
                return Ok(());
            }
            _ => {}
        }
    }
}
