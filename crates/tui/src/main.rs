use anyhow::{Context, Result, bail};
use clap::Parser;
use std::{
    io::{self, Write},
    process::Command,
};
use ultron_core::{Backend, Event, Sender, Store, channel};
mod app;
mod config;
mod settings;
mod view;

#[derive(Parser)]
#[command(
    version,
    about = "Ultron · a terminal coding agent",
    after_help = "Commands: config, copilot-login, openai-login, antigravity-login, logout <provider>, models, refresh [provider]\nStart without a prompt for the terminal interface."
)]
struct Args {
    #[arg(short, long)]
    model: Option<String>,
    #[arg(short, long)]
    provider: Option<String>,
    #[arg(short, long)]
    resume: Option<String>,
    #[arg(long)]
    history: bool,
    #[arg(long)]
    memories: bool,
    /// Run shell commands without confirmation
    #[arg(long)]
    yolo: bool,
    #[arg(long)]
    check_update: bool,
    #[arg(long)]
    no_motion: bool,
    #[arg(trailing_var_arg = true)]
    prompt: Vec<String>,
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
    let args = Args::parse();
    let mut b = Backend::open(Store::current()?)?;
    if args.check_update {
        let status = Command::new("gh")
            .args([
                "release",
                "view",
                "-R",
                "Nightmare99/ultron",
                "--json",
                "tagName,url",
            ])
            .status()?;
        if !status.success() {
            bail!(
                "No accessible release. Installed {}",
                env!("CARGO_PKG_VERSION")
            )
        }
        return Ok(());
    }
    if args.history {
        for (id, title) in b.store.sessions()? {
            println!("{id}  {title}")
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
    if let Some(model) = args.model {
        b.model = model
    }
    if let Some(p) = args.provider {
        b.model = format!(
            "{p}:{}",
            b.model.split_once(':').map_or(b.model.as_str(), |(_, m)| m)
        )
    }
    b.yolo = args.yolo;
    let cmd = args.prompt.join(" ");
    match cmd.as_str() {
        "" => return app::start(b, args.no_motion).await,
        "config" => return config::serve(b.store).await,
        "refresh" => {
            println!("{}", b.refresh_models("chatgpt").await?.join("\n"));
            return Ok(());
        }
        _ if cmd.starts_with("refresh ") => {
            println!("{}", b.refresh_models(cmd[8..].trim()).await?.join("\n"));
            return Ok(());
        }
        "models" => {
            println!("{}", b.models().join("\n"));
            return Ok(());
        }
        _ if cmd.starts_with("logout ") => return b.store.logout(cmd[7..].trim()),
        _ => {}
    }
    let (tx, mut rx) = channel();
    let connecting = login(&cmd).is_some();
    let task = tokio::spawn(run(b, cmd, None, tx));
    loop {
        let event = tokio::select! {
        e=rx.recv()=>e.context("Agent closed")?,
        _=tokio::signal::ctrl_c()=>{task.abort();bail!("Interrupted")}
        };
        match event {
            Event::Text(text) => {
                print!("{text}");
                io::stdout().flush()?
            }
            Event::Notice(text) => eprintln!("{text}"),
            Event::Tool(name, args) => eprintln!("  › {name} {args}"),
            Event::Question {
                prompt,
                approval,
                reply,
            } => {
                use std::io::IsTerminal;
                eprint!("{prompt} {} ", if approval { "[y/N]" } else { ">" });
                let mut answer = String::new();
                if io::stdin().is_terminal() {
                    io::stdin().read_line(&mut answer)?;
                }
                let _ = reply.send(answer.trim().into());
            }
            Event::Done(r) => {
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
