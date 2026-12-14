//! Process transport: runs `tmux -C` locally or through the system `ssh`
//! binary and exposes it as an iced subscription stream.
//!
//! Only pipes are used (no PTY), so this works the same on Linux and Windows
//! (Windows 10+ ships OpenSSH as `ssh.exe`).

use iced::futures::{SinkExt, Stream};
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

/// What to connect to. `host == "local"` runs tmux on this machine.
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Spec {
    pub id: u64,
    pub host: String,
    pub session: String,
}

impl Spec {
    pub fn is_local(&self) -> bool {
        is_local(&self.host)
    }

    pub fn label(&self) -> String {
        if self.is_local() {
            format!("local:{}", self.session)
        } else {
            format!("{}:{}", self.host, self.session)
        }
    }

    fn command(&self) -> tokio::process::Command {
        tmux_command(&self.host, &["-C", "new-session", "-A", "-s", &self.session], true)
    }
}

pub fn is_local(host: &str) -> bool {
    host.is_empty() || host == "local"
}

/// `tmux <args>` on `host`: run directly for "local", otherwise through the
/// system ssh (reusing ~/.ssh/config, keys and agent). `long_lived` adds keepalives.
pub fn tmux_command(host: &str, args: &[&str], long_lived: bool) -> tokio::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut c = tmux_command_inner(host, args, long_lived);
    // Don't flash a console window for every ssh/tmux process on Windows.
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

fn tmux_command_inner(host: &str, args: &[&str], long_lived: bool) -> tokio::process::Command {
    // Windows has no tmux: "local" means tmux inside WSL.
    #[cfg(windows)]
    if is_local(host) {
        let mut c = tokio::process::Command::new("wsl.exe");
        c.args(["-e", "tmux"]);
        if let Ok(sock) = std::env::var("MUXHARBOR_LOCAL_SOCKET") {
            c.args(["-L", &sock]);
        }
        c.args(args);
        return c;
    }
    if is_local(host) {
        let mut c = tokio::process::Command::new("tmux");
        // Optional separate server (tmux -L), e.g. for testing.
        if let Ok(sock) = std::env::var("MUXHARBOR_LOCAL_SOCKET") {
            c.args(["-L", &sock]);
        }
        c.args(args);
        c
    } else {
        let mut c = tokio::process::Command::new("ssh");
        // -T: no remote tty (control mode works over plain pipes).
        // BatchMode: no interactive prompts (we have no tty); use keys/agent.
        c.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
        // Ignore a RemoteCommand / RequestTTY from ~/.ssh/config (e.g. set up for
        // VS Code): ssh refuses a command line when RemoteCommand is configured,
        // and tmux control mode must run without a remote tty.
        c.args(["-o", "RemoteCommand=none", "-o", "RequestTTY=no"]);
        if long_lived {
            c.args(["-o", "ServerAliveInterval=15"]);
        }
        let line: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
        c.arg(host).arg("--").arg(format!("tmux {}", line.join(" ")));
        c
    }
}

/// POSIX shell single-quoting for the remote command line.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[derive(Debug, Clone)]
pub enum ConnEvent {
    /// Process started; write tmux command lines through this sender.
    Ready(mpsc::UnboundedSender<Vec<u8>>),
    Data(Vec<u8>),
    Closed(String),
}

pub fn connect(spec: &Spec) -> impl Stream<Item = (u64, ConnEvent)> + use<> {
    let spec = spec.clone();
    iced::stream::channel(256, async move |mut out| {
        let id = spec.id;
        let result = run(&spec, &mut out).await;
        let reason = match result {
            Ok(r) => r,
            Err(e) => format!("connection failed: {e}"),
        };
        let _ = out.send((id, ConnEvent::Closed(reason))).await;
        // Keep the stream alive (idle) so the subscription isn't restarted.
        std::future::pending::<()>().await;
    })
}

async fn run(
    spec: &Spec,
    out: &mut iced::futures::channel::mpsc::Sender<(u64, ConnEvent)>,
) -> std::io::Result<String> {
    let mut child = spec
        .command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");

    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let _ = out.send((spec.id, ConnEvent::Ready(tx))).await;

    let stderr_task = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });

    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            n = stdout.read(&mut buf) => {
                let n = n?;
                if n == 0 {
                    break;
                }
                if out.send((spec.id, ConnEvent::Data(buf[..n].to_vec()))).await.is_err() {
                    break;
                }
            }
            msg = rx.recv() => match msg {
                Some(bytes) => {
                    stdin.write_all(&bytes).await?;
                    stdin.flush().await?;
                }
                None => break,
            }
        }
    }
    let status = child.wait().await?;
    let err = stderr_task.await.unwrap_or_default();
    let err = err.trim();
    Ok(if err.is_empty() { format!("disconnected ({status})") } else { err.to_owned() })
}
