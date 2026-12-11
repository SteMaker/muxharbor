# Muxdeck

A native desktop GUI for tmux sessions on local and remote machines.

Muxdeck connects to tmux over SSH using tmux's **control mode** (`tmux -C`) and
draws everything natively: tmux windows become tabs, panes become real split
views with draggable dividers, and all sessions on all your machines are listed
in one sidebar. Your tmux shortcuts (including your own `.tmux.conf` bindings)
keep working, but you don't need to know them — the common actions are buttons.

Sessions live on the server: close Muxdeck and they keep running; start it
again and it lists them so you can re-attach.

## Features

- Multiple sessions on multiple machines in one window
- Sidebar per host listing running tmux sessions (attach / detach / kill)
- Windows as tabs, panes as native splits; drag dividers to resize
- Toolbar for split, zoom, close, layouts, synchronized input, new window
- Your tmux prefix key and key bindings work as usual (read from the server)
- Command bar for any tmux command
- Mouse: select & copy, word/line selection, mouse reporting for apps (htop, vim), scrollback
- Uses the system `ssh` — your `~/.ssh/config`, keys and agent just work
- Written in Rust with [iced](https://iced.rs) and `alacritty_terminal`; no PTY needed locally,
  designed to also run on Windows

## Requirements

- **tmux 3.2 or newer** on the remote machine
- SSH login **without password prompt** (SSH key or ssh-agent); password/2FA prompts are not supported yet
- Linux (X11 or Wayland). Windows support is planned.

## Build & run

```sh
cargo build --release
./target/release/muxdeck                  # open the app, connect from the sidebar
./target/release/muxdeck myserver work    # connect to session "work" on host "myserver"
./target/release/muxdeck local main       # tmux session on this machine
```

Install into `~/.cargo/bin`: `cargo install --path crates/muxdeck`

## Shortcuts

| Keys | Action |
|---|---|
| your tmux prefix (e.g. `Ctrl+b`) + key | your tmux bindings |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` | split right / split down |
| `Ctrl+Shift+T` | new window |
| `Ctrl+Shift+W` | close pane |
| `Ctrl+Shift+Z` | zoom pane |
| `Ctrl+Shift+PageUp/PageDown` | previous / next window |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | copy / paste |
| `Ctrl+Shift+P` | command bar |
| `Shift+PageUp/PageDown`, mouse wheel | scrollback |
| `Shift` + mouse | select text in apps that use the mouse |

## Configuration

Known hosts are stored in `~/.config/muxdeck/config.toml`.

Environment variables:

| Variable | Purpose |
|---|---|
| `MUXDECK_BACKEND=x11\|wayland` | force the display backend (default: X11 under WSL, otherwise automatic) |
| `ICED_BACKEND=tiny-skia` | software rendering (lower memory use on machines without GPU) |
| `MUXDECK_PROFILE=1` | print rendering timings |
| `MUXDECK_CONFIG_DIR` | alternative config directory |
| `MUXDECK_LOCAL_SOCKET` | use a separate local tmux server (`tmux -L`) |

## Project layout

| Crate | Purpose |
|---|---|
| `crates/tmux-control` | tmux control-mode protocol: parser, commands, layouts (no GUI dependencies) |
| `crates/term-core` | per-pane terminal emulation, key and mouse encoding |
| `crates/muxdeck` | the application |

## Tests

```sh
cargo test --workspace
MUXDECK_TEST_HOST=myserver cargo test -p muxdeck live_session   # end-to-end over SSH
```

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
