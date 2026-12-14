//! One-shot tmux commands on a host (local or via ssh): listing the running
//! sessions so they can be re-attached, and killing a session that isn't attached.

use crate::conn::tmux_command;
use std::process::Stdio;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);

/// A tmux session running on a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSession {
    pub name: String,
    pub windows: u32,
    /// Number of clients currently attached (anywhere, including this app).
    pub attached: u32,
}

/// Sessions on `host`; an empty list when no tmux server is running there.
pub async fn list_sessions(host: String) -> Result<Vec<RemoteSession>, String> {
    let out = run(&host, &["list-sessions", "-F", "#{session_windows} #{session_attached} #{session_name}"]).await?;
    Ok(parse_sessions(&out))
}

pub async fn kill_session(host: String, name: String) -> Result<(), String> {
    run(&host, &["kill-session", "-t", &format!("={name}")]).await.map(|_| ())
}

async fn run(host: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = tmux_command(host, args, false);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let out = tokio::time::timeout(TIMEOUT, cmd.output())
        .await
        .map_err(|_| format!("{host}: timed out"))?
        .map_err(|e| format!("{host}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    // tmux reports these when no server (hence no session) exists.
    if err.contains("no server running") || err.contains("error connecting to") {
        return Ok(String::new());
    }
    Err(if err.is_empty() { format!("{host}: failed ({})", out.status) } else { err })
}

fn parse_sessions(out: &str) -> Vec<RemoteSession> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, ' ');
            let windows = f.next()?.parse().ok()?;
            let attached = f.next()?.parse().ok()?;
            let name = f.next()?.to_owned();
            Some(RemoteSession { name, windows, attached })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let s = parse_sessions("3 1 work\n1 0 my build\ngarbage\n");
        assert_eq!(
            s,
            vec![
                RemoteSession { name: "work".into(), windows: 3, attached: 1 },
                RemoteSession { name: "my build".into(), windows: 1, attached: 0 },
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn list_and_kill_local() {
        // A private tmux server (MUXHARBOR_LOCAL_SOCKET → tmux -L) keeps the user's server untouched.
        if std::process::Command::new("tmux").arg("-V").output().is_err() {
            return;
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // A host with no reachable server must not be an error.
        let sock = format!("muxharbor-hosts-test-{}", std::process::id());
        std::env::set_var("MUXHARBOR_LOCAL_SOCKET", &sock);
        assert_eq!(rt.block_on(list_sessions("local".into())), Ok(vec![]));
        let tmux = |a: &[&str]| std::process::Command::new("tmux").args(["-L", &sock, "-f", "/dev/null"]).args(a).status().unwrap();
        tmux(&["new-session", "-d", "-s", "alpha"]);
        tmux(&["new-session", "-d", "-s", "beta two"]);
        let mut names: Vec<_> = rt.block_on(list_sessions("local".into())).unwrap().into_iter().map(|s| s.name).collect();
        names.sort();
        assert_eq!(names, vec!["alpha", "beta two"]);
        rt.block_on(kill_session("local".into(), "beta two".into())).unwrap();
        let names: Vec<_> = rt.block_on(list_sessions("local".into())).unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["alpha"]);
        tmux(&["kill-server"]);
    }
}
