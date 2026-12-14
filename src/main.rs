mod agents;
mod agy;
mod claude;
mod ipc;
mod legacy_cleanup;
mod location;
mod order;
mod protocol;
mod saved;
mod server;
mod session;
mod ui;

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::{Parser, Subcommand};
use protocol::{AgentState, Launch, Reply, Request, ServerId, SessionInfo, Size};
use std::{env, io::IsTerminal, path::PathBuf};

#[derive(Parser)]
#[command(name = "yd", version, about = "TTYard keeps shells and coding agents running in the background.")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the live session dashboard. This is also the default.
    Watch,
    /// Start a shell or program in a detached session.
    New {
        name: Option<String>,
        /// Start in this directory.
        #[arg(long, value_name = "DIRECTORY")]
        cwd: Option<PathBuf>,
        /// Label a session for an agent with a custom command.
        #[arg(long)]
        agent: Option<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Start Claude Code with live working, waiting, and done states.
    Claude {
        name: Option<String>,
        /// Start Claude in this directory.
        #[arg(long, value_name = "DIRECTORY")]
        cwd: Option<PathBuf>,
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Open a session in this terminal. Press Ctrl+G to detach.
    Attach { name: String },
    /// List shells and agents, including exited sessions.
    #[command(alias = "list")]
    Ls,
    /// Print the current screen of a session.
    Peek { name: String },
    /// End a session and remove it from the list.
    Close { name: String },
    /// Mark a session to come back to. Opening it clears the mark.
    Mark { name: String },
    /// Clear a session's mark.
    Unmark { name: String },
    /// Start the sessions that were running when the server last stopped unexpectedly.
    Restore {
        /// Forget those sessions instead.
        #[arg(long)]
        forget: bool,
    },
    /// Remove all exited sessions from the list.
    Clean,
    /// Stop the background server once all sessions have exited.
    Stop,
    /// Report an agent state from inside a session.
    Report {
        #[arg(value_enum)]
        state: AgentState,
    },
    #[command(name = "__serve", hide = true)]
    Serve,
    #[command(name = "__hook", hide = true)]
    Hook {
        #[arg(value_enum)]
        state: AgentState,
    },
}

fn main() -> std::process::ExitCode {
    match run(Cli::parse()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("yd: {err:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command.unwrap_or(Command::Watch) {
        Command::Watch => ui::dashboard()?,
        Command::New { name, cwd, agent, command } => println!("{}", launch(name, agent, command, false, cwd)?),
        Command::Claude { name, cwd, args } => println!("{}", launch(name, None, args, true, cwd)?),
        Command::Attach { name } => ui::attach(&name)?,
        Command::Ls => print_sessions(&sessions(None)?),
        Command::Peek { name } => match required_request(Request::Peek { name, formatted: false })? {
            Reply::Screen(screen) => println!("{screen}"),
            _ => bail!("unexpected response from the session server"),
        },
        Command::Close { name } => {
            required_request(Request::Close { name })?;
        }
        Command::Mark { name } => {
            required_request(Request::Mark { name, marked: true })?;
        }
        Command::Unmark { name } => {
            required_request(Request::Mark { name, marked: false })?;
        }
        Command::Restore { forget: true } => {
            saved::keep_restorable(&[], session_list()?.is_some())?;
        }
        Command::Restore { forget: false } => {
            let restored = restore()?;
            if restored.is_empty() {
                println!("No sessions to restore.");
            }
            for name in restored {
                println!("{name}");
            }
        }
        Command::Clean => {
            println!("{}", clean_exited()?);
        }
        Command::Stop => {
            protocol::stop_server()?;
        }
        Command::Report { state } => report(state)?,
        Command::Hook { state } => {
            // Reporting should never interrupt a Claude Code turn.
            let _ = report(state);
        }
        Command::Serve => server::run()?,
    }
    Ok(())
}

fn launch(
    name: Option<String>,
    agent: Option<String>,
    command: Vec<String>,
    claude: bool,
    cwd: Option<PathBuf>,
) -> Result<String> {
    let cwd = match cwd {
        Some(path) => std::path::absolute(&path)
            .with_context(|| format!("resolve working directory {}", path.display()))?,
        None => env::current_dir().context("get working directory")?,
    };
    ensure!(cwd.is_dir(), "working directory {} is unavailable", cwd.display());
    start(Launch { name, agent, command, claude, cwd, env: client_env(), size: terminal_size(), input: None })
}

fn client_env() -> Vec<(String, String)> {
    env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

fn terminal_size() -> Size {
    if std::io::stdout().is_terminal() { Size::current() } else { Size::default() }
}

/// Starts the sessions the last server left running. Sessions that cannot start stay saved.
fn restore() -> Result<Vec<String>> {
    let sessions = saved::restorable(session_list()?.is_some())?;
    let mut restored = Vec::new();
    let mut failed = Vec::new();
    let mut errors = Vec::new();
    for saved in sessions {
        let result = if saved.cwd.is_dir() {
            start(Launch {
                name: saved.name.clone(),
                agent: saved.agent.clone(),
                command: saved.command.clone(),
                claude: saved.claude,
                cwd: saved.cwd.clone(),
                env: client_env(),
                size: terminal_size(),
                input: saved.typed.clone(),
            })
        } else {
            Err(anyhow!("the folder is gone"))
        };
        match result {
            Ok(name) => restored.push(name),
            Err(err) => {
                errors.push(format!("{} in {}: {err:#}", saved.name.as_deref().unwrap_or("a session"), saved.cwd.display()));
                failed.push(saved);
            }
        }
    }
    saved::keep_restorable(&failed, true)?;
    ensure!(
        errors.is_empty(),
        "could not restore {} of the sessions. Run yd restore --forget to drop them.\n{}",
        errors.len(),
        errors.join("\n")
    );
    Ok(restored)
}

fn start(launch: Launch) -> Result<String> {
    let mut connection = protocol::open(Request::Create(launch), true)?
        .context("no session server is running")?;
    let Reply::Created(name) = connection.reply()? else {
        bail!("unexpected response from the session server");
    };
    let _ = legacy_cleanup::forget(connection.server_id()?, &name);
    let _ = list_last(&name);
    Ok(name)
}

/// Once the user has moved sessions, a new one goes last, even if a closed one had its name.
fn list_last(name: &str) -> Result<()> {
    if order::is_custom()?
        && let Some((_, mut sessions)) = session_list()?
    {
        sessions.sort_by_key(|session| session.name == name);
        order::save(&sessions)?;
    }
    Ok(())
}

fn sessions(attached: Option<&str>) -> Result<Vec<SessionInfo>> {
    let Some((server, mut sessions)) = session_list()? else {
        return Ok(Vec::new());
    };
    legacy_cleanup::filter(server, attached, &mut sessions)?;
    Ok(sessions)
}

fn session_list() -> Result<Option<(ServerId, Vec<SessionInfo>)>> {
    let Some(mut connection) = protocol::open(Request::List, false)? else {
        return Ok(None);
    };
    let Reply::Sessions(mut sessions) = connection.reply()? else {
        bail!("unexpected response from the session server");
    };
    order::sort(&mut sessions, |session| &session.name);
    Ok(Some((connection.server_id()?, sessions)))
}

fn required_request(request: Request) -> Result<Reply> {
    protocol::request(request, false)?.context("no session server is running")
}

fn clean_exited() -> Result<&'static str> {
    const CLEARED: &str = "Cleared exited sessions.";
    let Some(mut connection) = protocol::open(Request::Clean, false)? else {
        return Ok(CLEARED);
    };
    match connection.receive()? {
        Some(Reply::Ok) => return Ok(CLEARED),
        Some(Reply::Error(message)) => bail!("{message}"),
        Some(_) => bail!("unexpected response from the session server"),
        None => {}
    }

    // Earlier servers disconnect on Clean. Dismiss exited rows locally while
    // that server still owns running shells.
    let Some((server, sessions)) = session_list()? else {
        return Ok(CLEARED);
    };
    ensure!(server == connection.server_id()?, "the session server restarted during cleanup. Try again");
    if sessions.iter().any(|session| session.exited) {
        if sessions.iter().all(|session| session.exited) {
            protocol::stop_server()?;
        } else {
            legacy_cleanup::dismiss(server, &sessions)?;
            return Ok("Cleared exited sessions from the list.");
        }
    }
    Ok(CLEARED)
}

fn report(state: AgentState) -> Result<()> {
    let id = env::var("SHELLKEEP_SESSION_ID").context("run report inside a TTYard session")?;
    required_request(Request::Report { id, state })?;
    Ok(())
}

fn print_sessions(sessions: &[SessionInfo]) {
    if sessions.is_empty() {
        println!("No sessions. Run `yd new` to start a shell.");
        return;
    }
    println!("{:<32}  {:<24}  {:<16}  VIEW", "SESSION", "AGENT", "STATUS");
    for session in sessions {
        println!(
            "{:<32}  {:<24}  {:<16}  {}",
            session.name,
            session.agent.as_deref().unwrap_or("Shell"),
            session.status,
            if session.marked { format!("{}  MARKED", session.view()) } else { session.view().into() },
        );
    }
}
