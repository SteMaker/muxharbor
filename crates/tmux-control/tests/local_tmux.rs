//! Integration test against a real local tmux server (skipped if tmux is missing).
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command as Proc, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tmux_control::{Command, Connection, Event, Message};

#[test]
fn split_and_output_roundtrip() {
    if Proc::new("tmux").arg("-V").output().is_err() {
        eprintln!("tmux not installed; skipping");
        return;
    }
    let socket = format!("tmux-control-test-{}", std::process::id());
    let mut child = Proc::new("tmux")
        .args(["-L", &socket, "-f", "/dev/null", "-C", "new-session", "-s", "t", "-x", "80", "-y", "24"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn tmux");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // Reader thread → channel of raw chunks.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match stdout.get_mut().read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = stdout.fill_buf();
    });

    let mut conn = Connection::new();
    let mut send = |conn: &mut Connection, cmd: Command| {
        let (tag, bytes) = conn.send(&cmd);
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
        tag
    };

    let split = send(&mut conn, Command::raw("split-window -h"));
    let echo = send(&mut conn, Command::raw("send-keys -t %0 'echo MARK-$((40+2))' Enter"));
    let mut got_split = false;
    let mut got_layout = false;
    let mut output = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !(got_split && got_layout && contains(&output, b"MARK-42")) {
        let Ok(chunk) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
        for m in conn.feed(&chunk) {
            match m {
                Message::Reply(r) if r.tag == Some(split) => got_split = r.ok,
                Message::Reply(r) if r.tag == Some(echo) => assert!(r.ok, "{r:?}"),
                Message::Event(Event::LayoutChange { layout, .. }) => {
                    got_layout = layout.panes().len() == 2;
                }
                Message::Event(Event::Output { data, .. }) => output.extend(data),
                _ => {}
            }
        }
    }
    let _ = send(&mut conn, Command::kill_session());
    let _ = Proc::new("tmux").args(["-L", &socket, "kill-server"]).status();
    let _ = child.wait();

    assert!(got_split, "split-window reply missing");
    assert!(got_layout, "layout-change with 2 panes missing");
    assert!(contains(&output, b"MARK-42"), "pane output missing: {}", String::from_utf8_lossy(&output));
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}
