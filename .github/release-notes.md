Native GUI for tmux sessions on local and remote machines (tmux control mode over SSH).

### Windows

1. Download `muxharbor-…-windows-x64.zip`, unzip, run `muxharbor.exe`.
   The program is not code-signed yet: Windows SmartScreen may warn — choose *More info → Run anyway*.
2. Muxharbor uses the **OpenSSH client built into Windows 10/11** (`ssh.exe`).
   Hosts, users and keys come from `%USERPROFILE%\.ssh\config` and `%USERPROFILE%\.ssh\` —
   note this is separate from the configuration inside WSL.
3. Login must work without a password prompt (SSH key / ssh-agent). Test with `ssh myserver` in a terminal first.
4. "local" runs tmux inside **WSL** (`wsl.exe -e tmux`), if WSL with tmux is installed.

Requires tmux 3.2 or newer on the machine you connect to.

### Code signing policy

See the [code signing policy](https://github.com/SteMaker/muxharbor/blob/main/CODE_SIGNING_POLICY.md), which includes the privacy policy.
