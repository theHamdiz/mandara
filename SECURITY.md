# Security Policy

## Supported versions

Security fixes land on `main` and ship in the next Mandara release. Use the
latest release from
[GitHub Releases](https://github.com/theHamdiz/mandara/releases) when you can.
Older tagged releases are not backported unless a fix is already trivial to
cherry-pick.

## Reporting a vulnerability

**Please do not open a public issue for security vulnerabilities.**

Report them privately through GitHub's vulnerability reporting:

[Report a vulnerability](https://github.com/theHamdiz/mandara/security/advisories/new)

That form reaches the maintainers without publishing details. Include:

* the affected Mandara version (`mandara --version`) and distribution;
* which compositor and session setup you use when it matters;
* steps to reproduce, or a minimal proof of concept;
* the impact (for example session takeover, credential theft, or sandbox
  escape from a plugin).

You should hear back within a few days. We will confirm the issue, agree a
fix path, and credit you in the advisory and release notes unless you ask
otherwise.

## Scope

In scope:

* the Mandara binary, Mandara Studio, Mandara Login (greeter), and first-party
  plugins shipped in this repository;
* the WebAssembly plugin host sandbox and the installer / updater paths that
  touch user or system configuration;
* authentication agents Mandara runs (for example polkit) and the greeter's
  password handling.

Out of scope (report upstream or as a normal bug when unsure):

* third-party WebAssembly plugins and their own code;
* compositor, PipeWire, NetworkManager, or other desktop components Mandara
  talks to;
* issues that only appear after a user has already granted root or equivalent
  access outside Mandara's installer.

## Safe harbour

Good-faith research that follows this policy and avoids privacy harm, data
destruction, or service disruption is welcome. Do not access other people's
accounts or data, and do not run destructive tests against production systems
you do not own.
