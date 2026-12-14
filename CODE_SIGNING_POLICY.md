# Code signing policy

> **Status:** Muxharbor releases are **not signed yet**. The project intends to
> apply for free code signing by the SignPath Foundation. This policy applies to
> all signed releases from the moment signing is available.

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

## What is signed

Only `muxharbor.exe`, the Windows program built from this repository. Signed files
show "SignPath Foundation" as the publisher. Third-party binaries are not signed
with this certificate.

## How releases are built

- Release builds run on GitHub-hosted runners, using the
  [release workflow](.github/workflows/release.yml) in this repository.
- A build starts when a maintainer pushes a version tag (`v*`). The tests must
  pass before the program is built and published.
- Binaries built on a developer's computer are never signed or published as releases.
- Every signing request is approved manually by an approver.

## Team roles

| Role | Members | Responsibility |
|---|---|---|
| Authors (committers) | [SteMaker](https://github.com/SteMaker) | may change the source code directly |
| Reviewers | [SteMaker](https://github.com/SteMaker) | review every change proposed by anyone else before it is merged |
| Approvers | [SteMaker](https://github.com/SteMaker) | decide whether a release may be signed |

All team members must use multi-factor authentication for GitHub and SignPath.

## Privacy policy

This program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it.

In detail:

- Muxharbor has no telemetry, no update check and no user accounts.
- It connects only to machines the user has added, through the system's own `ssh`
  program. Added machines are saved, and Muxharbor contacts them again at startup
  to list their tmux sessions, until the user removes them with "Forget".
- Names of added machines are stored only on the user's computer, in the
  [configuration file](README.md#configuration). Passwords and keys are not
  stored; authentication is left to `ssh`.

## Reporting a problem

Please report suspicious files or violations of this policy as a
[GitHub issue](https://github.com/SteMaker/muxharbor/issues). Misuse of a SignPath
Foundation certificate can also be reported to support@signpath.io.
