# Local shell commands

Open **Studio → AI Shell Agent** under **Extend**, install the agent's
companion (see [Companions](#companions)), enable natural language shell
control and choose a compiler. Download the required models from that
page. Downloads show their actual byte counts in the card background, verify
SHA-256 before installation and build a command index. Pause keeps partial
files for resume; Cancel removes partial files. Models have their own licenses,
shown on their cards, and are never bundled or downloaded by the installer.

Type `!dark mode` or `! set volume to 40` in the launcher. A bare `!` shows
examples. While the agent is on, the launcher's empty search field lists
`!` beside its other prefixes in every look. Ordinary launcher searches do not start inference. The same rows
show retrieval candidates and the final action preview in Classic, Grid and
Beacon. Enter runs the previewed actions through Mandara's command dispatcher;
Esc cancels. The preview is a proposal, so check its command and target values.

| Component | Download including tokenizer | License |
|---|---:|---|
| Arctic Embed XS, int8 ONNX | about 24 MB | Apache-2.0 |
| FunctionGemma 270M, Q4_K_M, default compiler | about 287 MB | Gemma |
| Qwen3 0.6B, Q4_K_M, optional compiler | about 409 MB | Apache-2.0 |

The default setup downloads about 311 MB. These are verified artifact sizes,
not RAM requirements. Inference needs additional working memory. The models
are stored in `$XDG_DATA_HOME/mandara/models/agent-*`, normally
`~/.local/share/mandara/models/`. Delete them from their cards to reclaim disk
space. `mandara msg models list`, `models download <id>` and
`models remove <id>` expose the same model inventory.

FunctionGemma compiles one action. Qwen permits up to four actions and supports
multilingual requests. It translates non-English requests, then splits them
into concise English search clauses for Arctic retrieval. Their candidate
lists share the same ten-tool budget, so one action cannot crowd out the
others. The compiler chooses among the compatible candidates for each clause; a
numeric setting cannot become a related toggle or lose its explicit value.
Single English requests stay single actions. FunctionGemma uses its native
function declarations and call delimiters, preserving typed values and string
arguments. Compiler weights are reused with KV state cleared between calls. The combined preview is validated before execution.
Compiler weights are read in place from the memory-mapped model file instead
of being copied into the worker's private memory, and token embeddings stay
quantized, so the operating system can share and reclaim those pages. A single
English Qwen request is ranked before Qwen loads, as with FunctionGemma; Qwen
loads first only to translate or split a request.

The test bench shows the candidates, generated JSON and measured retrieval
and compilation time without executing anything. It also has a purge button.

Each request runs in a short-lived `mandara-agent worker` process, the
[companion](#companions) beside `mandara`.
Loading, tokenization, retrieval and sampling stay off the UI thread. Only retrieved tools enter
the compiler context, with the compatible alternatives for each intent. A grammar masks invalid tokens;
the output is checked again against those schemas and the live dispatcher.
Closing the launcher, removing `!`, changing the query or disabling the agent
cancels its worker. A request also ends after 15 seconds without a new query.
Downloads and explicit verification check SHA-256; interactive requests check
installed file sizes to keep disk work out of the query path.
After successful compilation the worker exits before execution, releasing all
model state and dependency thread pools. Cold loading and inference speed
depend on the CPU and storage; no fixed sub-millisecond latency is promised.

The index is cached at
`$XDG_CACHE_HOME/mandara/agent/mandara-commands-embeddings.bin` and rebuilt when
command descriptions, arguments, examples or the router model change. Typed
Studio settings are indexed as `config set` actions, including their real
paths, choices and numeric bounds. A short-lived `mandara agent-catalog`
process prints this catalog for each request, so the shell itself never keeps
it. A stale
or corrupt cache is rejected. Setup can spend longer building this cache;
interactive inference keeps the 15-second limit.

Settings live under `[launcher.agent]`: `enabled` defaults to `false`,
`engine` is `function-gemma` or `qwen`, and `debounce_ms` defaults to `180`
within `100..=1000`. Existing configurations stay disabled until you opt in.

The same non-executing paths are available over IPC:

```sh
mandara msg agent status
mandara msg agent prepare
mandara msg agent preview 'set volume to 40'
mandara msg agent purge
```

`agent prepare` rebuilds the current command index after models are installed.
After an update or plugin change, refresh it in **Studio → AI Shell Agent →
Download all required models**. Installed model files are verified and reused;
this setup step has more time to build the index than an ordinary query.
`agent preview` never executes its output. `agent purge` cancels the shell's
active inference requests; Studio's purge button cancels both processes.
`agent status` includes the companion's state (`missing`, `ready`,
`incompatible` or `broken`), version, path and size.

Candidates remain visible beneath a compiled launcher preview. Choose an
alternative to compile it with your original request, then review the new
arguments before running it. The first row runs the whole preview; clicking
a compiled action runs just that step. For example, `!open quran`,
`!open jannah` and `!open calendar` open shell panels without inventing a
verse, hadith or calendar source. `!enable light mode` changes appearance;
`!read quran 2:255` opens a specific ayah and keeps the reference you supplied.
`!disable on-screen displays` turns that feature off. Include values directly,
such as `!set volume to 47`.

## Companions

The inference runtime (Candle, llguidance and the tokenizers) is not part of
the `mandara` binary. It ships as a **companion**: a separate executable,
`mandara-agent`, that lives in the same folder as `mandara` and always has
the same version. Two more work the same way: `mandara-wallgen`, the
[wallpaper generator](wallpapers.md#wallpaper-generator) (`wallgen`), and
`mandara-boot-look`, [Boot look](boot-look.md) (`boot-look`). Each is
installed, updated and removed by its id, below; each plugin's Studio page
has the same card. Mandara looks for them only beside its own executable,
never in a folder named by the environment: that folder belongs to one
Mandara installation, the shell, Studio and the terminal all find the same
companions there, and nobody who can't already replace `mandara` can
replace them. A companion whose protocol doesn't match the shell is refused
with a message saying to update it. Every request to the agent also carries
the running Mandara's version, and an agent of another version refuses it
with a message saying what to do: after an update or rollback without a
restart, the running Mandara and the agent on disk differ until you restart
Mandara.

- **Install it** in **Studio → AI Shell Agent → AI agent companion →
  Install**, or with `mandara companion install agent`. Mandara downloads it
  from its own version's release, checks it against the signed
  `SHA256SUMS` and `update.json`, and writes it next to `mandara`
  atomically.
- **Updates:** Studio → About → Update now updates every installed
  companion together with Mandara, and rolling back puts both back. It
  also adds a missing companion that a feature you use needs: the agent
  when it is on or set up, the wallpaper generator when its plugin is on,
  Boot look when its plugin is on; it never downloads one
  for a feature you don't use. A companion that didn't change isn't
  downloaded, and one that did arrives as a small patch (about 1.5 MB for
  the agent instead of 12 MB), or whole when no patch fits. Companions are
  downloaded and checked before
  Mandara itself is replaced, then put in place together with it. A
  companion that can't be updated (its download failed, say) keeps its old
  copy beside the new Mandara, is reported (on the update card and by
  `mandara update apply`, naming the Studio page it is installed from), and
  is never left half-written. An agent left on its old version refuses the
  new Mandara's requests until it is updated, and Studio says it must be
  updated before use (the wallpaper generator and Boot look keep working
  and offer the update). To repair it, **reopen Studio first** (the Studio still open is the previous
  release, and its install is refused once a newer Mandara is on disk),
  then press **Update** on its Studio page. Or run
  `mandara companion install <id>`; a Mandara still running the previous
  version (one that didn't restart after the update) needs a restart
  before it uses the new companion. An update offer shown before another
  update or install finished is refused once that newer Mandara says its
  version. The version being replaced becomes `mandara.old` before the new
  one is switched in. An update stopped after that switch (killed, or the
  machine went down) rolls back to exactly the version it replaced; one
  stopped before it changed nothing, so a rollback restores the earlier
  `mandara.old`, or says there is none. The next update, rollback or
  companion install tidies up what a stopped update left, first (an
  update does so before it puts any companion in place). Which
  `mandara.old` belongs to the stopped update is told by name, never by
  what it holds, so an earlier copy of the same version (left by a
  reinstall) stays the very file it was. When the folder can't be saved
  to disk for certain after the switch, the update says it isn't complete
  and keeps what the next update or rollback needs to settle it; its
  companions still follow it to the new version. Reinstalling a companion you
  can't run gives it back its permission when the file is yours, and
  replaces it with a copy of your own when it isn't (as long as you can
  write its folder).
- **Rollback:** a companion's previous copy (`mandara-agent.old`) is only
  restored together with the `mandara.old` it was kept with. A hidden
  `.mandara-agent.old.pair` beside it records which shell copy that is, so a
  copy left by an interrupted update is never put back beside the wrong
  shell; `mandara update rollback` says so and suggests
  `mandara companion install agent`. An agent is only kept as that copy
  when it is the same version as `mandara.old` (both are asked): one that
  didn't follow an earlier update is never kept for a later Mandara, and
  the rollback says no matching copy was kept. Companions are restored before the
  shell, so a rollback that stops halfway completes when you run it again.
- **One writer at a time:** updates, installs, removals, rollbacks, the
  installer and `mandara uninstall` lock the shell's folder while they
  write. A
  companion is only written beside the Mandara version it was downloaded
  for: an install started in an older Studio that finishes after an update
  is refused instead of putting the older agent back, a removal started in
  an older Studio removes nothing once an update replaced Mandara, and an
  agent removed while an update downloads it stays removed. A removal
  drops the agent's rollback copy before the agent itself, so one stopped
  halfway never leaves an agent that a rollback would bring back. Each of them decides what to
  write only once it holds the lock: an update overtaken by a rollback or
  another update reports an error instead of success, an agent something
  else replaced meanwhile is reported as a conflict and left alone, and the installer stops without changing anything when the shell
  or its companions changed since it started. When putting a file back
  fails, the error names every file concerned and where the replaced one
  is kept.
- **Updating from 0.55 or earlier:** those versions had the agent, the
  wallpaper generator and Boot look built in, so their updater installs the
  new Mandara without companions. The first time each new version starts,
  Mandara looks for the companions the features you use need (the same
  rule as above) and, when it installed itself, installs the missing ones
  quietly, from the same signed release, in the background; it does the
  same for one left on another version by a failed download. If that
  fails, one notification says why and offers **Install**. A package
  install instead gets a notification to install or update the Mandara
  package. This happens once per version.
- **Packages:** the Arch packages, `.deb`, `.rpm` and the Nix package ship
  every companion next to `mandara`. Studio then shows "Installed by your
  package manager" instead of the buttons.
- **The installer:** `mandara install --companion agent` installs it with the
  shell (`--dry-run` lists it). They are copied into place first and then
  switched together with the shell: if a companion can't be written, the
  shell it would have replaced is put back. If the install itself is stopped
  between the two (killed, or the machine goes down), a small journal beside
  `mandara` lets the next `mandara install` or `mandara uninstall` undo it
  first, under the same lock it writes with, as long as nothing replaced any
  of those files since, and say so (it finds the journal through any path to
  that folder, judges a link by the link itself, and an install never writes
  over a journal still to be undone). The undo can't always put things
  back: if a saved copy it needs is gone, or something else is in its
  place, the files stay as the stopped install left them, and the install
  or uninstall names the copy and goes on; something else in the place of
  any saved copy is always left alone. When another install or update
  changed one of those files since, its newer files stand. A companion the
  undo removes (a first install that brought it) is installed again with
  the shell; one you removed yourself stays removed (when the undo happens
  just before this install writes, it asks you to run it again with
  `--companion <id>` for each). Saved copies reach the disk before the
  journal does, and the journal before anything is switched; when the
  switch can't be saved to disk for certain, the install fails and keeps
  the journal and the saved copies, so the next install puts the previous
  files back first (when only the journal's removal can't be saved, the
  next install just removes the saved copies). If the journal can't be
  removed once all are switched, the install fails and keeps the replaced
  files, so the next install can still undo it. When the binary you run to
  install is the one a stopped install left in place, it is copied aside
  before that undo (decided under the same lock), with a local build's
  companions beside it (only regular files: anything else there, such as
  a pipe, is skipped, never waited on), and those copies are what get
  checked and installed. Where hard links aren't possible, a replaced link
  is saved as a link. The shell
  copied into another prefix is the very file that was checked. A
  `mandara` in the prefix that is a link into another folder gets no
  companions when the install keeps that link (the installed shell
  installing its own companions): install with that folder's prefix, or
  replace the link. An install that puts a new shell there replaces the
  link too, and the companions go beside it. A companion built beside a
  local build (or by `--from-source`) is asked first, before anything is
  replaced: one that doesn't answer as that companion for that version (an
  older `mandara-agent` left by `cargo build -p mandara` alone, say) stops
  the install with the installed files untouched. Once in place, each one
  is asked again that it answers as that companion for that version
  within five seconds (an answer longer than 4 KB is refused), warning
  with the repair command if not; companions already installed are always
  kept at the shell's version, and `mandara uninstall` removes them with
  their rollback copies.
- **From source:** `cargo xtask build` builds `mandara` and every companion
  together (`--no-companions` skips them); a plain
  `cargo build --release -p mandara-agent` (or `-p mandara-wallgen`,
  `-p mandara-boot-look`) works too.

When the companion is missing, the launcher's `!` row and the test bench say
so and point to Studio. Mandara checks a companion with
`mandara-agent --companion-info`, which prints its id, version and protocol;
one that speaks another protocol is refused until it is updated.

```sh
mandara companion list            # every companion and its state
mandara companion status agent    # version, path, who manages it
mandara companion install agent   # for exactly this Mandara version
mandara companion remove agent
mandara companion install wallgen # the wallpaper generator
mandara companion install boot-look
```
