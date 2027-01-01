# Contributing to Mandara

Thank you for wanting to help. Mandara is a Wayland desktop shell written in
100% Rust; every change — people and AI coding agents alike — follows the same
guide.

## Start here

| What you want to do | Where to go |
|---|---|
| Change the shell, Studio, greeter, or docs | **[AGENTS.md](AGENTS.md)** — repository map, build/check commands, hard rules, design principles, and how to add plugins, settings, commands and translations |
| Write a third-party WebAssembly plugin (new plugins are not taken as requests: build your own) | **[PLUGINS.md](PLUGINS.md)** |
| Report a security issue | **[SECURITY.md](SECURITY.md)** |
| Community standards | **[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)** |

Please read [AGENTS.md](AGENTS.md) before opening a pull request. In short:

1. Prefer one topic per pull request.
2. Use [Conventional Commits](https://www.conventionalcommits.org) (`fix:`,
   `feat:`, `docs:`, …).
3. Keep every user-visible string translated, avoid magic numbers, and never
   rewrite a user's compositor config.
4. Before you open the PR, run:

   ```bash
   cargo check --workspace --all-targets
   cargo test --workspace
   cargo clippy --workspace --all-targets
   ```

5. Update [CHANGELOG.md](CHANGELOG.md) under `## Unreleased` when people will
   notice the change, and keep the related docs in sync.

## After you open a pull request

A pull request belongs to the person who opened it until it is merged:

- **Resolve every CodeRabbit comment.** [CodeRabbit](https://coderabbit.ai)
  reviews each pull request. Fix what it finds, or reply with the reason it
  doesn't apply, then mark the thread as resolved. If its hourly limit was
  reached, comment `@coderabbitai review` later.
- **Keep every check green**, and update the branch when it conflicts with
  `main`. They start by themselves; [what each one checks](docs/development.md#checks-on-every-pull-request).
- **Answer questions** from the review.

A pull request with unresolved CodeRabbit comments or failing checks may get a
notice, and is closed if nothing has changed 48 hours later. Ask in a comment if
you need more time. A closed pull request can be reopened once it is ready.

Questions and ideas belong in
[GitHub Issues](https://github.com/theHamdiz/mandara/issues/new/choose) —
pick the matching form (bug, feature, improvement, collaboration, docs,
performance, compositor, translation or plugin) — or open a draft pull
request. Day-to-day help is on [Discord](https://discord.gg/kPBaS2reQ3);
security reports go through [SECURITY.md](SECURITY.md) only.

Thanks for helping Mandara stay design-first and agent-ready.
