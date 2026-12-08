use crate::{
    agents::{AgentProcesses, CLAUDE_CODE, DetectedAgent},
    claude::StatusMonitor,
    ipc::{self, Listener, Stream},
    order,
    protocol::{self, Connection, Endpoint, Input, Launch, Reply, Request},
    saved::{self, SavedSession},
    session::{Session, View},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, TryLockError},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

struct Server {
    sessions: Mutex<BTreeMap<String, Arc<Session>>>,
    stopping: AtomicBool,
    address: PathBuf,
}

pub fn run() -> Result<()> {
    let dir = protocol::state_dir()?;
    protocol::create_state_dir(&dir)?;
    let lock = protocol::private_file()
        .read(true)
        .write(true)
        .open(dir.join("server.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(err)) => return Err(err).context("lock the session server"),
    }

    // Sessions of a server that stopped without closing them can be restored.
    if let Err(err) = saved::rotate() {
        eprintln!("keep the sessions of the last server: {err:#}");
    }
    let (mut listener, address) = Listener::bind(&dir).context("open local session socket")?;
    let endpoint = Endpoint {
        address,
        token: protocol::random_token()?,
    };
    let path = dir.join("endpoint.json");
    let mut file = protocol::private_file().write(true).truncate(true).open(&path)?;
    file.write_all(&serde_json::to_vec(&endpoint)?)?;
    drop(file);

    let server = Arc::new(Server {
        sessions: Mutex::default(),
        stopping: AtomicBool::new(false),
        address: endpoint.address.clone(),
    });
    let monitor = Arc::clone(&server);
    let watcher = thread::spawn(move || monitor.watch_processes(&dir));
    let result = loop {
        if server.stopping.load(Ordering::Acquire) {
            break Ok(());
        }
        match listener.accept() {
            Ok(Some(_)) if server.stopping.load(Ordering::Acquire) => break Ok(()),
            Ok(Some(stream)) => {
                let server = Arc::clone(&server);
                let token = endpoint.token;
                thread::spawn(move || {
                    let _ = server.handle(stream, &token);
                });
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => break Err(err).context("accept client"),
        }
    };
    server.stopping.store(true, Ordering::Release);
    watcher.thread().unpark();
    let _ = watcher.join();
    result?;
    // A clean stop leaves no running sessions to restore.
    let _ = saved::write_live(&[]);
    fs::remove_file(path)?;
    Ok(())
}

impl Server {
    fn handle(&self, stream: Stream, token: &[u8; 32]) -> Result<()> {
        let mut conn = Connection::new(stream)?;
        conn.authenticate_as_server(token)?;
        let Some(request) = conn.receive::<Request>()? else {
            return Ok(());
        };

        match self.dispatch(request, &mut conn) {
            Ok(()) => Ok(()),
            Err(err) => conn.send(&Reply::Error(format!("{err:#}"))),
        }
    }

    fn dispatch(&self, request: Request, conn: &mut Connection) -> Result<()> {
        match request {
            Request::Create(launch) => conn.send(&Reply::Created(self.create(launch)?)),
            Request::List => {
                let sessions = self.sessions.lock().unwrap().values().map(|session| session.info()).collect();
                conn.send(&Reply::Sessions(sessions))
            }
            Request::Peek { name, formatted } => {
                let session = self.find(&name)?;
                let reply = if formatted {
                    Reply::Snapshot(session.snapshot())
                } else {
                    Reply::Screen(session.peek())
                };
                conn.send(&reply)
            }
            Request::Attach { name } => {
                let session = self.find(&name)?;
                let attachment = session.attach();
                conn.allow_idle()?;
                conn.send(&Reply::Ok)?;
                let mut view = View::default();
                while let Some(input) = conn.receive::<Input>()? {
                    if input.detach {
                        drop(attachment);
                        return conn.send(&Reply::Ok);
                    }
                    ensure!(attachment.is_current(), "{name} was opened in another window");
                    conn.send(&Reply::Frame(session.apply(&mut view, input)?))?;
                }
                Ok(())
            }
            Request::Close { name } => {
                let mut sessions = self.sessions.lock().unwrap();
                let session = sessions.get(&name).with_context(|| format!("no session named {name}"))?;
                session.close()?;
                sessions.remove(&name);
                conn.send(&Reply::Ok)
            }
            Request::Clean => {
                self.sessions.lock().unwrap().retain(|_, session| !session.mark_closed_if_exited());
                conn.send(&Reply::Ok)
            }
            Request::Report { id, state } => {
                let sessions = self.sessions.lock().unwrap();
                let session = sessions.values().find(|session| session.id == id).context("session has ended")?;
                session.report(state);
                conn.send(&Reply::Ok)
            }
            Request::Mark { name, marked } => {
                self.find(&name)?.set_marked(marked);
                conn.send(&Reply::Ok)
            }
            Request::Stop => {
                let sessions = self.sessions.lock().unwrap();
                ensure!(
                    sessions.values().all(|session| session.info().exited),
                    "close or exit your running sessions before stopping the server"
                );
                conn.send(&Reply::Ok)?;
                self.stopping.store(true, Ordering::Release);
                // The listener waits for the next client, so connect once to let it see the flag.
                let _ = ipc::connect(&self.address);
                Ok(())
            }
        }
    }

    fn create(&self, launch: Launch) -> Result<String> {
        let mut sessions = self.sessions.lock().unwrap();
        ensure!(!self.stopping.load(Ordering::Acquire), "the session server is stopping");
        let name = match &launch.name {
            Some(name) => name.clone(),
            None => {
                let prefix = if launch.claude { "claude" } else { "shell" };
                (1..).map(|number| format!("{prefix}-{number}"))
                    .find(|name| !sessions.contains_key(name)).unwrap()
            }
        };
        ensure!(
            !name.is_empty() && name.len() <= 32
                && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)),
            "session names can have up to 32 letters, numbers, hyphens, or underscores"
        );
        ensure!(!sessions.contains_key(&name), "a session named {name} already exists");
        let session = Session::start(name.clone(), launch)?;
        sessions.insert(name.clone(), Arc::new(session));
        Ok(name)
    }

    fn find(&self, name: &str) -> Result<Arc<Session>> {
        match self.sessions.lock().unwrap().get(name) {
            Some(session) => Ok(Arc::clone(session)),
            None => bail!("no session named {name}"),
        }
    }

    fn watch_processes(&self, state_dir: &Path) {
        let mut processes = AgentProcesses::default();
        let mut claude = StatusMonitor::default();
        let mut saved_sessions = Vec::new();
        while !self.stopping.load(Ordering::Acquire) {
            let mut sessions: Vec<_> = self.sessions.lock().unwrap().values().cloned().collect();
            // Saved in the user's order, the sessions also come back in it.
            order::sort(&mut sessions, |session| &session.name);
            let running: Vec<_> = sessions
                .iter()
                .filter_map(|session| {
                    let _ = session.reap();
                    Some((session, session.pid()?))
                })
                .collect();
            let roots: Vec<_> = running.iter().map(|(_, pid)| *pid).collect();
            let agents = processes.detect(&roots);
            processes.keep_commands(&agents.values().copied().collect::<Vec<_>>());
            // Sessions started with `yd claude` report their state through hooks, so skip them.
            let unhooked: Vec<_> = running
                .iter()
                .filter_map(|(session, pid)| Some((*session, *agents.get(pid)?)))
                .filter(|(session, agent)| agent.name == CLAUDE_CODE && !session.reports_status())
                .collect();
            let queried: Vec<(DetectedAgent, Option<String>)> = unhooked
                .iter()
                .map(|(_, agent)| (*agent, claude_config_dir(&mut processes, *agent)))
                .collect();
            let last_output = unhooked.iter().filter_map(|(session, _)| session.last_output()).max();
            claude.update(&queried, last_output, state_dir);
            let mut snapshot = Vec::new();
            for (session, pid) in running {
                let agent = agents.get(&pid).copied();
                session.detect(
                    agent,
                    agent.and_then(|agent| claude.state(agent)),
                );
                session.refresh_location(processes.cwd(pid));
                snapshot.extend(saved_session(session, pid, agent, &mut processes, &claude));
            }
            if snapshot != saved_sessions {
                match saved::write_live(&snapshot) {
                    Ok(()) => saved_sessions = snapshot,
                    Err(err) => eprintln!("remember sessions: {err:#}"),
                }
            }
            thread::park_timeout(Duration::from_millis(650));
        }
    }
}

/// Without its own `CLAUDE_CONFIG_DIR`, a Claude process uses the one the server would pass on.
fn claude_config_dir(processes: &mut AgentProcesses, agent: DetectedAgent) -> Option<String> {
    match processes.command(agent) {
        Some(command) => command.claude_config_dir.clone(),
        None => std::env::var("CLAUDE_CONFIG_DIR").ok(),
    }
}

/// How to start a session again: its own program, and the agent the user started inside it.
fn saved_session(
    session: &Session,
    root: u32,
    agent: Option<DetectedAgent>,
    processes: &mut AgentProcesses,
    claude: &StatusMonitor,
) -> Option<SavedSession> {
    let conversation = agent.and_then(|agent| claude.conversation(agent));
    let Some(agent) = agent.filter(|agent| agent.pid != root) else {
        return session.saved(None, conversation);
    };
    let is_claude = agent.name == CLAUDE_CODE;
    let typed = processes.command(agent).and_then(|command| {
        saved::typed_command(&command.argv, is_claude, command.claude_config_dir.as_deref(), conversation)
    });
    session.saved(typed, None)
}
