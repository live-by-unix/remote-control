# Security Policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| 1.0.x   | Yes       |
| < 1.0   | No        |

## Reporting a vulnerability

Please do **not** open a public issue for security vulnerabilities.

Report privately via GitHub:
[Report a vulnerability](https://github.com/live-by-unix/remote-control/security/advisories/new)

Include:

- A description of the issue and its impact
- Steps to reproduce or a proof of concept
- Affected version/commit
- Any suggested mitigation

You can expect an acknowledgement within a few days. If the issue is
confirmed we will coordinate a fix and disclosure timeline with you.

## Scope notes

Remote-Control is self-hosted software. Issues that require an attacker to
already control the host machine, read the local database file, or modify
Devin CLI config files directly are generally out of scope — the threat
model assumes the host is trusted and the network/browser is not.

Things that **are** in scope: authentication bypass, session/CSRF
weaknesses, secret leakage through the API/UI/logs, remote code execution
via the dashboard, and supply-chain issues in shipped artifacts.
