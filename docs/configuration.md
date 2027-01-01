# Configuration

Everything you can see or feel in Mandara is a setting: sizes, spacing,
corner radii, opacity, colours, fonts, animation springs, delays and
timeouts, refresh intervals, positions, alert thresholds, list lengths and
behaviour switches. Each one has a Studio control (with a sensible default,
a bounded range and a reset), takes effect live, and is stored in
`~/.config/mandara/config.toml`. Studio's search finds every setting by its
label or help text.

What stays fixed is what isn't a matter of taste: protocol and file-format
values (Wayland, D-Bus, IPC, greetd, PAM, API paths), maths and physics
constants, safety bounds (a slider's own min / max, memory caps, input
validation, network timeouts) and demo timings. Those are named constants
with a comment saying why they are fixed — never bare numbers. A test keeps
it that way (see [Guard](#guard)).

## How a setting is stored

| Kind | Where | Read by |
|---|---|---|
| Shell settings | a table per area: `[bar]`, `[panels]`, `[lock]`, `[notifications]` … | the shell, from the current config snapshot |
| Plugin settings | `[plugins.settings.<plugin-id>]` | that plugin; shown in its settings modal (Studio → Plugins → the plugin → Settings) |

Numbers outside a setting's range are clamped to it, so a hand-edited value
never breaks the layout.

### Defaults and upgrades

A changed default only affects new installs. Two tables record which
defaults they were written for, and an older config is brought forward on
load (in memory; the next write saves it), never losing what it had on:

| Key | Since | What an older config gets |
|---|---|---|
| `[plugins] defaults_version = 1` | 0.2 | Fifteen built-ins became opt-in (containers, services, drives, updates, process hunter, authenticator, soundscapes, world clock, network speed, color picker, Pomodoro, notes, to-do, privacy, app installer) and Wallhaven and cursor themes became the opt-in `wallhaven` and `cursors` plugins. A config without the key keeps each of these on (written into `enabled`) unless it had switched it off or removed it; `wallhaven` is on when the old `wallpaper.wallhaven` was, `cursors` when any `compositor.input.cursor.*` was set. |
| `[integrations] version = 1` | 0.2 | Every app theme (and compositor borders) is off by default. A table still exactly at the 0.1 defaults is recorded as off and the files 0.1 wrote stay as they were; a table you had changed keeps every value. Compositor borders keep their value (they live in Mandara's own drop-in). |
| `[integrations.app_themes] sources` | 0.54 | The community and official template catalogs ship inside Mandara. A source exactly as older versions saved the default reads the built-in catalog with the same id and name, so enabled templates stay enabled and keep working as installed; the first update of one from the built-in catalog needs a fresh review. The file keeps that form, so an older version still reads it. A source pinned to another commit or with any address of its own, and sources you added elsewhere, are unchanged. |

`[plugins] enabled` lists opt-in plugins you switched on, `disabled` the
ones you switched off; a plugin in neither follows its default. Exports
(`config export --changes-only`) keep these version keys, and imports of
older exports are upgraded the same way. An import (and applying a profile)
never changes `[plugins]` `grants`, `enabled`, `disabled`, `switch_offs`,
`removed` or `removed_places`: those stay as they are on this machine, and
permissions are given in Studio → Plugins. Nor does it change
`[font_library]`: whether fonts may be fetched from the internet, and from
which added sources, is only yours to say. `switch_offs` marks each
plugin's latest switch-off or removal with its time (Mandara keeps it, so
Studio notices a switch-off it never saw, such as `plugins disable` and
`enable` from the terminal in quick succession, even while it switches the
same plugin itself); it only grows, and a config without it starts at zero. A plugin you removed stays removed and out of
the bar and sidebar even when the imported layout shows it; Restore puts it
back where you had it, or else where that layout had it.

**A file Mandara can only partly read.** When `config.toml` has a value this
version can't read (a typo, or a setting from a newer version after a
rollback), only that setting is affected, however deep it sits (a bar's
layout, one desktop widget's style). Every other value still loads. At
start the setting takes its default; when the file changes while Mandara
runs, it keeps the value already in use. A list entry this version can't
read at all (a desktop widget of a newer kind) is left out of the running
shell. So is an idle behaviour (`[[idle.behaviors]]`) or event hook
(`[[hooks.rules]]`) with a value Mandara can't read and has no value in use
to keep for, at start too: a default in its place (any power source,
switched on, another event) could run its command where it never ran
before. For the same reason, a `[hooks]` `enabled` it can't read is off at
start (no hook runs until it reads) and keeps the value in use after the
file changed. Mandara names each such setting once in its log, with the
kind of value but never the value itself.

Mandara keeps the file as it was beside it as `config.toml.invalid-<hash>`,
once for each set of such values: the first time it meets that set, at
start or after the file changed, and before it saves anything over the
file. A file you edit later that still has the same values isn't copied
again, so that copy doesn't have your newest comments or layout. The first
such copy and the two newest are kept; one an earlier version left only
part of is made again. The shell tells you about each set of such values
once, in a notification naming them, when it starts with them in the file,
also when Studio or `mandara setup` met them first. A set it first meets
while running (the file changed) only goes in its log: the notification
comes at the next start, if the values are still there. Later starts with
the same values stay quiet, once the notification was posted.

The value itself stays in the file as written: saving carries its text
over for as long as you leave that setting alone, so upgrading again finds
it there. Pick a different value for that setting yourself and your choice
replaces it; picking the value Mandara already shows for it leaves the file
as it is. One exception: the single `[bar]` table older versions wrote
moves into `[bars]` when it is read, so a value under `[bar]` this version
can't read is not written back, and only the `config.toml.invalid-<hash>`
copy keeps it. Copy it from there before newer copies replace that one.
Inside a list, the value is found again by its entry's `id` (or `name`)
when that entry has its own: set, used by no other entry, and without
spaces around it. For an entry without one (two with the same id, or none
at all), the value is kept only while you leave the whole list alone: the
first change anywhere in that list saves that entry with the values
Mandara shows, and the copy beside the config still has the old one.
Values in the list's entries that have their own id still go back. Studio → Maintenance
→ Config names these values too, and its Repair rewrites the file without
them.

A file that isn't TOML at all is not loaded: defaults run in memory and
nothing is saved over the file until it is fixed (Studio → Maintenance →
Config can rewrite it). Keys a newer version added that this one doesn't
know are carried along when it saves, also after a value was repaired, and
also inside a list entry that has its own `id` or `name` (and inside lists
in such an entry), for as long as that entry is there. Comments in the file
are not kept: Mandara rewrites it on every save.

**A newer Studio and an older shell.** After an update, Studio may already
be the new version while the shell still runs the old one until it
restarts. Studio sends each change to the shell, which applies everything
it can read and names the rest; those settings keep their current value in
the running shell. An idle behaviour or event hook is taken whole or not at
all: a new command never runs under conditions it doesn't replace. Studio
then saves the change to the file itself and,
once it is saved, shows which settings wait for the shell, with a **Restart
shell** button. That button saves Studio's changes first, including any the
shell declines meanwhile; the notice goes once the restarted shell answers (`mandara msg info` gives each shell
process its own `instance`, also when it restarts in place). This needs a
running shell that already does this: a shell from before it turns down the
whole change and names nothing, so after updating from such a version,
restart the shell before you change settings.

### App theming (`[integrations]`)

`ghostty`, `gtk4` (GTK 3 / 4 and libadwaita), `qt6` (qt5ct / qt6ct),
`kvantum`, `kvantum_apply`, `zed`, `fuzzel`, `btop`, `kitty`, `foot`,
`alacritty`, `wezterm`, `con`, `helix`, `neovim`, `firefox`, `vesktop`, `kde` and
`compositor_borders`, all `false` by default. While an app is off Mandara
writes nothing for it outside `~/.config/mandara` and `~/.cache/mandara`.
Switched on, Mandara writes its own theme file (backing up to
`<file>.mandara-backup` anything already at that path that isn't Mandara's)
or adds one include line to the app's config (backing the file up once
first; for btop, Qt and KDE it sets the keys that select its theme), and records what it did in
`~/.config/mandara/generated/app-themes.toml`. Switched off, it takes back
exactly that: the line or block goes, files it created go if you didn't edit
them, replaced files come back from their backup, and Kvantum's link and
selection are undone. Writing and taking back belong to the **App
templates** plugin: switched off while that plugin is off, an app keeps its
files until App templates is back on, and its first update then takes them
back (and updates the apps still on). `mandara msg config get <pointer>` and
`mandara msg config set <pointer> <value>` reach the same keys as JSON
pointers (for example `/plugins/settings/resources/refresh_ms`).

### Desktop colors (`[theme] desktop_colors`)

`desktop_colors = true` (the default) has the shell write its palette to
`$XDG_RUNTIME_DIR/desktop-colors.toml` for apps that draw their own controls,
in the [desktop-colors format](https://github.com/skwir-org/skwir/blob/main/docs/desktop-colors.md),
version 1: `version = 1`, `name = "Mandara"` and one `[dark]` or `[light]`
table for the look in use. The keys map onto the palette as follows:

| Key | Palette color |
|---|---|
| `background` | `surface_base` |
| `chrome` | `surface_container` |
| `sidebar` | `surface_container_low` |
| `text` | `on_surface` |
| `text_muted` | `on_surface_variant` |
| `border` | `outline` |
| `accent` | `primary` |
| `accent_text` | `on_primary` |
| `selection` | `primary_container` |
| `selection_text` | `on_surface` |
| `error` | `urgent_coral` |
| `warning` | `warning_amber` |
| `success` | `success_emerald` |
| `terminal` | the 16 ANSI colors of Mandara's terminal themes |

Colors are opaque `#rrggbb`. `text`, `accent_text` and `selection_text`
reach 4.5:1 on their ground: when a palette falls short, only their
lightness moves, and only in this file. The file is written whole
(a temporary file in the same folder, synced, then renamed), mode `0600`,
afresh when the shell starts (once its theme is ready: a wallpaper's colors
are read first), then whenever its settled palette changes, and only when the
bytes differ; while Mandara runs, a write or removal that fails is tried again for about a
minute, then with the next change (on quit, one more try). `false` removes it, as does stopping Mandara (`mandara msg quit`, logout,
`systemctl --user stop mandara.service`: `mandara` removes it once the shell it runs has
stopped); a `mandara run` started by hand and killed by a signal leaves it
until the runtime folder is cleared at logout. Only a file that still starts
with Mandara's `version` and `name` lines is removed. Nothing is written when
`XDG_RUNTIME_DIR` is unset or not a directory, and a symbolic link or anything
but a plain file at that path is left alone. Studio and
the other Mandara programs never write it. See also
[App themes](app-themes.md#desktop-colors-for-every-app).

### Custom keyboard shortcuts

Open **Studio → Keyboard shortcuts → Mandara**, add a starting action under **Add a
shortcut**, capture the keys, and switch the row to **Program** for a custom
command. Chords already owned by your compositor are shown as taken and
are left alone.

The **Compositor** tab edits existing native bindings from the compositor
running this session, including supported included files. Select a row and
edit its individual values; changes wait for **Save**. Mandara preserves the
rest of the file, comments and symlinks, takes a timestamped backup, checks
the edit and offers **Undo** (an edit that applied but whose transaction
record couldn't be removed reports that error instead, with no **Undo**).
Files changed since the scan must be refreshed
before saving. Bindings built by executable code stay read-only; scanning
never runs your configuration scripts. Switching the Keyboard shortcuts
plugin off (or off and back on) stops a **Save** or **Undo** that is still
waiting to write, and nothing of it is written; one already writing is
published completely or rolled back, and its **Undo** still works once the
plugin is back on. If a file can't be put back, the transaction record is
kept and the next save or undo puts it back first (even one the switch-off
stops); its error, with the backup, reaches you even after the plugin went
off. On River, a save patches the mapping's line in `init` the same way and
then applies it live. See [Studio's shortcut editor](studio.md#system).

Discovery follows the compositor's launch arguments and environment, including
Niri's `NIRI_CONFIG`, Sway's reported active file and labwc's merged config
directories. Read-only sources remain visible with an explanation. KWin
conflicts include alternative shortcuts, punctuation and the first key of a
multi-key sequence. Sway includes share their variables and binding modes.
Environment variables containing several include paths follow Sway's native
word splitting and quoting, without executing command substitutions.
Escaped dollar references remain available to environment expansion, and nested
quotes preserve filenames containing spaces.
Sway commands stored in variables can include other files too; their bindings
take part in the same conflict checks. Numeric filename escapes preserve Sway's
native handling of the remaining path.
Labwc lists direct keyboard bindings; unsupported nested key chains stay
untouched and do not become editable shortcuts.
Niri's `Mod` follows the merged input settings and its native nested-session
behaviour; boolean options retain Niri's KDL v1 syntax. Missing Niri includes
marked `optional=true` are skipped; other read errors still stop a save.
Inline and multiline bindings use the same native KDL reader.
MangoWM conflict checks follow both legacy and TOML sources, keeping bindings
in their native modes rather than treating every mode as active together.
Repeated MangoWM includes are read in their current mode; recursive includes
stop the save with an explanation.
When several modes load Mandara's managed file, conflicts in each mode are kept.
For River, this editor patches the selected mapping's line in `init` (with a
backup and Undo) and applies it live through `riverctl map` and
`riverctl unmap`. Scanning and validation never execute the program.
If a River mapping's mode, modifiers or key cannot be resolved, other edits
are locked too: the editor cannot safely displace an unknown live mapping.
Shell control flow, sourced scripts and startup programs can hide further
mappings, so their River configurations stay read-only.
Repeated literal mappings on the same chord are also locked so moving an
earlier entry cannot remove the later active mapping.
Native scans bound bindings, stored variables and expanded values; an
over-budget source reports an error instead of silently omitting shortcuts.
Managed companion files use the same bounded, regular-file reads. Legacy
Hyprland validation preserves variable assignments and includes in their
native order, including repeated includes and inherited submaps, without
running startup commands. A submap named `default` remains separate from the
default binding scope. Linked Lua companion files keep their Lua syntax even
when their destination has no extension. Sway limits the total retained expansion data as
well as each individual value. Continued includes are resolved; continued
bindings remain visible and read-only so their formatting stays intact.
If Linux restricts the compositor's environment, discovery falls back to the
current user's configuration environment. Absolute launch overrides and
Sway's reported config retain precedence; a relative override is refused
when the compositor's working directory cannot be read safely.
Window controls also follow the compositor's advertised capabilities; an
unavailable action stays dimmed with a reason.

In TOML, a program action uses `kind = "spawn"` (`"exec"` is also accepted
when reading an existing config). For Hyprland 0.57 or newer, custom
`hyprctl` commands must use its Lua dispatchers. For example:

```toml
[[compositor.keybinds]]
mods = ["super"]
key = "h"
[compositor.keybinds.action]
kind = "spawn"
value = "hyprctl dispatch 'hl.dsp.focus({ direction = \"l\" })'"
```

For moving a window, use `hl.dsp.window.move({ direction = "l" })`; for a
workspace, use `hl.dsp.focus({ workspace = 2 })`. Split direction uses
`hl.dsp.layout("togglesplit")`. Mandara preserves a program command exactly
as entered, so update old `hyprctl dispatch
movefocus l` commands to Hyprland's current syntax. See the official
[Hyprland dispatcher reference](https://wiki.hypr.land/configuring/core/dispatchers/).

### Window rules

A rule picks windows by app id, title or both (regular expressions) and says
how they open and look. Studio → Compositor → Window rules writes them; in
`config.toml` each rule is one `[[compositor.window_rules]]`:

```toml
[[compositor.window_rules]]
app_id = "^mpv$"
fullscreen = true
no_focus = true
```

Every option may be left out: Mandara then writes nothing for it, and the
compositor decides. The options that say how a window opens:

| Key | `true` | `false` |
|---|---|---|
| `floating` | opens floating | opens tiled, where the compositor can be told so |
| `fullscreen` | opens in fullscreen | keeps the app from opening in fullscreen (Niri, MangoWM; nothing on Hyprland) |
| `maximized` | opens maximized, on Niri in a maximized column | keeps it from opening maximized (Niri, MangoWM; nothing on Hyprland) |
| `no_focus` | opens without taking the focus | always takes the focus (Niri, MangoWM; nothing on Hyprland) |

`fullscreen`, `maximized` and `no_focus` work on Niri, MangoWM and Hyprland. The
other options are `global`, `overlay`, `focused_opacity` and
`unfocused_opacity` (`0.3` to `1.0`), `no_blur`, `no_shadow`, `confine_pointer`
and `force_tiled_state`. An option your compositor can't do is left out of what
Mandara writes; Studio greys it out there and shows which compositors can.

### Studio appearance

**Themes → Studio** stores its own appearance in `[studio]`: the selected
`look`, palette (`theme`), component designs (`style`), `typography`,
`motion` and window geometry (`frame`). Desktop Looks and wallpaper changes
leave this snapshot intact. Existing configurations without `[studio]`
keep following the shell; **Follow the shell** returns to that behaviour.
Choose a preset first, then open **Studio design** in **Themes → Components**
to refine its controls, fonts, colours and frame. See [Studio Looks](studio.md#studios-own-look).

An independent snapshot starts with the Mandara preset. `look` accepts
`mandara`, `cupertino-glass`, `yaru`, `gtk`, `arcade`, `comic`, `paper`,
`telemetry` or `terminal`; changing this label alone does not apply a preset.
Use the Studio picker or `studio look apply` to save its complete recipe.
`theme` starts dark, with a coastal seed, `tonal-spot`, neutral adjustments
and a 450 ms transition. `style` starts with Classic components;
`typography` uses Inter, Alexandria (including Arabic) and CaskaydiaCove Nerd
Font Mono at weight 400; `typography.sync` (system font sync) is off by default;
`motion` starts at stiffness 280, damping 24 and mass 1, played at speed 1.2,
with reduced motion off. These tables reuse the shell's named choices and control ranges.

Frame measurements are logical pixels. Studio clamps hand-edited values to
these ranges:

| `studio.frame` key | Mandara preset | Range / choices |
|---|---|---|
| `design` | `classic` | `classic`, `glass`, `header`, `chassis`, `console`, `comic`, `editorial`, `terminal` |
| `header_accent`, `controls_at_start` | `false` | Boolean |
| `opacity`, `sidebar_opacity` | 1 | 0.5–1, the pages' and the sidebar's own |
| `blur`, `sidebar_blur` | `false` | Boolean, blur behind each (see [Blur](#blur)) |
| `inset`, `sidebar_inset` | 0 | 0–28 |
| `radius` | 18 | 0–48 |
| `border` | 1 | 0–6 |
| `title_height` | 44 | 32–80 |
| `sidebar_width` | 232 | 180–340 |
| `nav_height` | 38 | 28–56 |
| `nav_radius` | 9 | 0–48 |
| `card_radius` | 18 | 0–32 |
| `card_padding` | 18 | 4–28 |

Other presets save their own values. A manually supplied partial
`[studio.frame]` table defaults its missing title height and sidebar width
to 46 and 252; the remaining defaults match the table above.
`inset` pads the contents inside the painted window frame, rather than adding
transparent space outside it. Dialog overlays are clipped to that frame too.

### Blur

`bar.blur` blurs what shows through the bar and everything that opens from
it: its panels, the sidebar, the regular sidebars and popped-out panels. Extra bars
have their own switch. `studio.frame.blur` and `studio.frame.sidebar_blur` do
the same behind Studio's pages and behind its sidebar, each on its own. All
are off by default, and a surface shows its blur only while its opacity is
below 1.

The compositor draws the blur, so its strength is the compositor's setting,
and it needs one that offers blur to apps through `ext-background-effect-v1`
(such as niri 26.04 or KDE Plasma 6.7) or KDE's older blur protocol. On other
compositors Studio locks these switches and says why.

Text follows the opacity by itself, in light and dark: the more shows through
a bar, a panel or either part of Studio, the stronger its text and icons get,
so they stay readable over any wallpaper or window. There is nothing to set.

## What's configurable

Grouped by Studio page. Keys are config paths (`table.key`).

### Look & feel

| Page | Settings |
|---|---|
| Themes | **looks** — 20 one-click looks and *Restore my look* (`looks.*`, see [Looks](#looks)); light / dark / automatic and its schedule (`theme.*`), **Match the desktop** (`theme.sync_system`, on by default: the shell's light / dark becomes the desktop's color-scheme preference, the light or dark variant of your GTK 3 theme when installed, and `gtk-application-prefer-dark-theme` where your GTK settings files already set it; a change of that preference made elsewhere switches the shell), **Desktop colors** (`theme.desktop_colors`, on by default, under Templates → Mandara apps: the palette written to `$XDG_RUNTIME_DIR/desktop-colors.toml` for apps that draw their own controls, see [Desktop colors](#desktop-colors-theme-desktop_colors)), palette tuning (`theme.adjustments`; its `flat_colors`, off by default, is *Flat colors (no gradients)* under Components: widgets, cards and accents in one solid color, soft fades at the end of lists and over pictures stay; its `liquid_glass`, off by default, is *Liquid glass*: off, surfaces are flat and opaque with no specular rims, gradients or wallpaper frost, the dock and taskbar tray are solid, and the glass-only settings show as locked; on, those apply again; the login screen keeps its own glass and rim settings), theme crossfade (`theme.transition_ms`), icons (`appearance.*`), corner roundness, shadows, borders, backdrop dim; under **Components**, the **slider design** of the thick volume, brightness and mixer sliders (`style.slider_design` = `classic`, the default: the fill, a small gap, an upright handle, another gap and the rest of the track ending in a stop dot; `continuous`: one track with a short grip inside the fill's end; `pill`: a round knob on the fill's end that stretches into a pill while held; `wavy`: the classic layout with a gentle wave along the fill that flows only while you drag; `segmented`: ten rounded steps that fill in turn; thin sliders always keep the classic look); the other **component designs**, each `classic` by default: `style.button_design` (`classic`, `square`, `expressive`, `cut`, `elevated`, `glass`, `leaf`), `style.toggle_design` (`classic`, `material`, `expressive`, `round`, `slim`, `tile` — *Squared* in Studio), `style.input_design` (`classic`, `filled`, `outlined`, `pill`, `underline`, `inset`), `style.chip_design` (`classic`, `material`, `connected`, `tabs`), `style.progress_design` (`classic`, `material`, `wavy`, `segmented`, `dots`, `rail` — *Thin rail* in Studio; bars, meters and progress rings, always at their classic size), `style.surface_corners` (`rounded`, `asymmetric`, `square`, `squircle`, `cut`; `style.radius_scale` still sets the size; squircle and cut cards clip their contents to the rounded rectangle inside their shape) and `style.card_style` (`tonal`, `raised` — no shadow while `style.shadows` is off —, `outlined`, `inset`); the ten Components **presets** (Classic, Material You, Expressive, Minimal, Brutalist soft, Glass, Hairline, Soft touch, Playful, Blocks) write these and `style.slider_design` together (`looks.keep_components`: picking a look keeps your designs instead of applying the look's); and the **slider handle** (`style.slider_handle` = `line`: the upright handle between a slider's fill and its track, with a small gap on each side and a stop dot at the track's end, or the grip of the continuous design; `none`: the fill's rounded end alone; the pill and segmented designs ignore it); and **sliders as visualizers** (`style.slider_visualizer` = `off`, the default; `progress`: the media player's track slider; `volume`: the output's volume in the sound panel, its sidebar card and the Mandara menu, and the radio's own volume; `both`): the slider's track itself moves with the music, the part up to the value in the fill's colours, and a panel or card showing such a slider draws no other visualizer (microphone, brightness and per-app sliders stay plain); `style.slider_visualizer_style` = `bars` or `wave`; `style.slider_visualizer_rate` = `60fps`, the default, `30fps` or `display` (every refresh of the screen), how often they are drawn: on every refresh of the screen, every second and so on, whichever comes closest, so the motion stays even; `style.slider_visualizer_sensitivity` = 0.5–2 (default 1; higher lets quiet music move them more); `style.slider_visualizer_smoothing` = 0–0.9 (default 0; higher falls back more gently). Presets, looks and restoring your setup never change these five (`style.*`); the theme; **other apps** — the app theming switches, all off by default (`integrations.*`, see [App theming](#app-theming-integrations)); **cursor** (the opt-in `cursors` plugin) — theme, size, hide while typing / when idle, Hyprland's software cursor and hide on touch (`compositor.input.cursor.theme`, `.size`, `.hide_when_typing`, `.hide_after_secs`, `.no_hardware_cursors`, `.hide_on_touch`; themes Mandara downloaded are listed in `~/.local/share/mandara/cursor-themes.json`) |
| Wallpaper | folder, picker style / size / focus / names, fill and colour, transitions, random transition each change (`wallpaper.random_transition`), crossfade (`wallpaper.crossfade_ms`), light / dark and per-display variants, depth effect (`wallpaper.depth_effect`) and how its subject is found: `wallpaper.depth.mode` (`hand-tuned` or `model`), `auto_split`, `split` (0.05–0.95, model mode) (`wallpaper.*`); video wallpapers: pause behind windows / on battery, frame-rate limit, first frame only (`wallpaper.video.*`, see [Video wallpapers](#video-wallpapers)); the slideshow (`wallpaper.slideshow.*`, see [Wallpaper slideshow](#wallpaper-slideshow)) |
| Desktop | clocks (24 faces, including depth, analog, word, split-flap, glass-tube and binary), system monitor, gauges, meters and thermals, weather, world clock, countdown, progress, to-do, sticky note, focus timer, quote, notebook tabs, calendars, sun / moon / globe, profile, shortcuts, toggles, sliders, palette, desk cat, bubbles, photo frame, sticker, six media layouts, machine card, screen time, prayer times, search, at a glance, GitHub, exchange rates, AI usage, games, decorations, plane visualizer, per-widget plate shape, outline, shadow, header, frame, rotation and mirror, alignment, font, numerals, calendar and language, show / hide them all (`desktop.widgets.*`, see [Desktop widgets](#desktop-widgets)); desktop cards and visualizers (`cards.*`, `visualizers.*`); the right-click menu: ring or list, items and their order, custom programs, size, labels, gesture, glass and animation (`desktop.menu.*`, see [Desktop menu](#desktop-menu)) |
| Typography | interface / display / Arabic / monospace fonts, text scale, weight (`typography.*`); opt-in **system font sync** (`typography.sync.enabled` plus `fontconfig` / `gtk` / `qt` / `kde` / `browsers`) pushes those families to the desktop and restores Mandara's writes when turned off; the [font library](#font-library) (`font_library.*`) |

| Themes | **looks** — 20 one-click looks, new ones made for you, and *Restore my look* (`looks.*`, see [Looks](#looks)); light / dark / automatic and its schedule (`theme.*`), **Match the desktop** (`theme.sync_system`, on by default: the shell's light / dark becomes the desktop's color-scheme preference, the light or dark variant of your GTK 3 theme when installed, and `gtk-application-prefer-dark-theme` where your GTK settings files already set it; a change of that preference made elsewhere switches the shell), **Desktop colors** (`theme.desktop_colors`, on by default, under Templates → Mandara apps: the palette written to `$XDG_RUNTIME_DIR/desktop-colors.toml` for apps that draw their own controls, see [Desktop colors](#desktop-colors-theme-desktop_colors)), palette tuning (`theme.adjustments`; its `flat_colors`, off by default, is *Flat colors (no gradients)* under Components: widgets, cards and accents in one solid color, soft fades at the end of lists and over pictures stay), theme crossfade (`theme.transition_ms`), icons (`appearance.*`), corner roundness, shadows, borders, backdrop dim; under **Components**, the **slider design** of the thick volume, brightness and mixer sliders (`style.slider_design` = `classic`, the default: the fill, a small gap, an upright handle, another gap and the rest of the track ending in a stop dot; `continuous`: one track with a short grip inside the fill's end; `pill`: a round knob on the fill's end that stretches into a pill while held; `wavy`: the classic layout with a gentle wave along the fill that flows only while you drag; `segmented`: ten rounded steps that fill in turn; thin sliders always keep the classic look); the other **component designs**, each `classic` by default: `style.button_design` (`classic`, `square`, `expressive`, `cut`, `elevated`, `glass`, `leaf`), `style.toggle_design` (`classic`, `material`, `expressive`, `round`, `slim`, `tile` — *Squared* in Studio), `style.input_design` (`classic`, `filled`, `outlined`, `pill`, `underline`, `inset`), `style.chip_design` (`classic`, `material`, `connected`, `tabs`), `style.progress_design` (`classic`, `material`, `wavy`, `segmented`, `dots`, `rail` — *Thin rail* in Studio; bars, meters and progress rings, always at their classic size), `style.surface_corners` (`rounded`, `asymmetric`, `square`, `squircle`, `cut`; `style.radius_scale` still sets the size; squircle and cut cards clip their contents to the rounded rectangle inside their shape) and `style.card_style` (`tonal`, `raised` — no shadow while `style.shadows` is off —, `outlined`, `inset`); the ten Components **presets** (Classic, Material You, Expressive, Minimal, Brutalist soft, Glass, Hairline, Soft touch, Playful, Blocks) write these and `style.slider_design` together (`looks.keep_components`: picking a look keeps your designs instead of applying the look's); and the **slider handle** (`style.slider_handle` = `line`: the upright handle between a slider's fill and its track, with a small gap on each side and a stop dot at the track's end, or the grip of the continuous design; `none`: the fill's rounded end alone; the pill and segmented designs ignore it); and **sliders as visualizers** (`style.slider_visualizer` = `off`, the default; `progress`: the media player's track slider; `volume`: the output's volume in the sound panel, its sidebar card and the Mandara menu, and the radio's own volume; `both`): the slider's track itself moves with the music, the part up to the value in the fill's colours, and a panel or card showing such a slider draws no other visualizer (microphone, brightness and per-app sliders stay plain); `style.slider_visualizer_style` = `bars` or `wave`; `style.slider_visualizer_rate` = `60fps`, the default, `30fps` or `display` (every refresh of the screen), how often they are drawn: on every refresh of the screen, every second and so on, whichever comes closest, so the motion stays even; `style.slider_visualizer_sensitivity` = 0.5–2 (default 1; higher lets quiet music move them more); `style.slider_visualizer_smoothing` = 0–0.9 (default 0; higher falls back more gently). Presets, looks and restoring your setup never change these five (`style.*`); the theme; **other apps** — the app theming switches, all off by default (`integrations.*`, see [App theming](#app-theming-integrations)); **cursor** (the opt-in `cursors` plugin) — theme, size, hide while typing / when idle, Hyprland's software cursor and hide on touch (`compositor.input.cursor.theme`, `.size`, `.hide_when_typing`, `.hide_after_secs`, `.no_hardware_cursors`, `.hide_on_touch`; themes Mandara downloaded are listed in `~/.local/share/mandara/cursor-themes.json`) |
| Wallpaper | folder, picker style / size / focus / names, fill and colour, transitions, random transition each change (`wallpaper.random_transition`), crossfade (`wallpaper.crossfade_ms`), **Keep the wallpaper still** (`wallpaper.still_on_niri`, off by default, Niri only: one wallpaper stays in place behind see-through workspaces, in the Overview and while switching, while windows and widgets move with their workspace; the depth effect rests meanwhile; needs Mandara's Niri drop-in and the default wallpaper renderer, not the older GPU one), light / dark and per-display variants, depth effect (`wallpaper.depth_effect`) and how its subject is found: `wallpaper.depth.mode` (`hand-tuned` or `model`), `auto_split`, `split` (0.05–0.95, model mode) (`wallpaper.*`); video wallpapers: pause behind windows / on battery, frame-rate limit, first frame only (`wallpaper.video.*`, see [Video wallpapers](#video-wallpapers)); the slideshow (`wallpaper.slideshow.*`, see [Wallpaper slideshow](#wallpaper-slideshow)) |
| Desktop | clocks (24 faces, including depth, analog, word, split-flap, glass-tube and binary), system monitor, gauges, meters and thermals, weather, world clock, countdown, progress, to-do, sticky note, focus timer, quote, notebook tabs, calendars, sun / moon / globe, profile, shortcuts, toggles, sliders, palette, desk pets (cat, dog, rabbit, fox), bubbles, photo frame, sticker, six media layouts, machine card, screen time, prayer times, search, at a glance, GitHub, exchange rates, AI usage, games, decorations, plane visualizer, per-widget plate shape, outline, shadow, header, frame, rotation and mirror, alignment, font, numerals, calendar and language, show / hide them all (`desktop.widgets.*`, see [Desktop widgets](#desktop-widgets)); desktop cards and visualizers (`cards.*`, `visualizers.*`); the right-click menu: ring or list, items and their order, custom programs, size, labels, gesture, glass and animation (`desktop.menu.*`, see [Desktop menu](#desktop-menu)) |
| Typography | interface / display / Arabic / monospace fonts, ordered fallback fonts (`typography.fallback_fonts`, tried after `arabic_font` and before automatic per-language fallbacks), text scale, weight (`typography.*`); opt-in **system font sync** (`typography.sync.enabled` plus `fontconfig` / `gtk` / `qt` / `kde` / `browsers`) pushes those families to the desktop and restores Mandara's writes when turned off; the [font library](#font-library) (`font_library.*`) |
| Motion | stiffness, damping, mass, animation speed, reduce motion (`motion.*`) |

### Desktop

| Page | Settings |
|---|---|
| Bars | **Bar**: layout and appearance (`bar.*`); **Sidebars**: what each side edge holds, then the left/right plugin bars (`side_bars.*`) and the sidebar panel's widget tabs, cards and appearance (`sidebar.*`, `sidebar.look.*`); **Drop-down panels**: geometry, material, main menu and animation (`panels.*`, `bar.panel_radius`); **Edges & corners**: hover triggers (`edges.*`, `sidebar.hover_reveal`), hot corners (`hot_corners.*`) and rounded screen corners (`screen_corners.*`) |
| Dock | layout (position, size — default 56 px, magnification, `dock.share_bar_edge` = `true` to sit between the glass pills of a bottom bar: with the dock at the bottom, the bar's layout *Floating pills*, its middle empty, always shown, not joined to regular sidebars, and no other bar at the bottom, `dock.spring_feel` = `crisp` / `fluid` / `taut` / `off`), behaviour (auto-hide, delays, slide speed, bounces, `dock.click_behavior` = `focus-cycle` / `minimize-restore`, `dock.middle_click` = `new-window` / `close-window`, minimize into icon; window geometry is checked periodically only for Smart hiding), apps (`pinned` order — `"@launcher"` is the launcher button, at any position; it replaces 0.22's `launcher_button` / `launcher_at_end`, which are moved into `pinned` once — running, recent apps, indicators, badges), stacks (`[[dock.stacks]]` path / view / sort / display, `stack_items`, `fan_items`, `stack_names`), the Applications folder (`[dock.applications]` enabled / view / order / icon_size; replaces 0.1's `applications_slot`), Trash, the now-playing chip (`dock.media_chip`), appearance (freestanding icons, `dock.auto_squircle`, opacity, tint, radius, padding, spacing, shadow, rim; a border: `dock.border_width`, 0–6 px and 0 by default, `dock.border_color` = `accent`, `neutral` or `custom` with `dock.border_custom` = `"#rrggbb"`, and `dock.border_opacity`; `dock.material` = `classic`, the default, or `liquid`, with `dock.gloss` and `dock.refraction`, 0–1; grain under `[dock.grain]`, see [Surface grain](#surface-grain); `dock.separator_style` = `line` or `space`), indicators (`dock.indicator` = `dots`, `dot`, `bar`, `glow` or `none`), name labels (`dock.tooltip_style` = `pill` or `material`, `dock.tooltip_delay_ms`, 0–1000, 0 by default), hover window previews (`dock.window_previews`, off by default; `dock.preview_width`, 160–320 px, default 216 px; `dock.preview_count`, 1–8 cards side by side, default 4 — both bounded by `mandara_config::taskbar::ranges`), the hover lift (`dock.hover_lift`, 0–16 px, with `[dock.motion] hover`) — every other number clamped to `mandara_config::dock::ranges` (`dock.*`) |
| Launcher | ready-made looks ([Launcher looks](#launcher-looks)), style (classic / beacon), placement (`launcher.look.position`, see [Launcher placement](#launcher-placement)), align to the launcher button, width / height when attached and in the center, layout, grid columns and icon size, category chips, grouped results, keyboard hints, Beacon bar width and height, dim, results (`launcher.max_results`), providers and prefixes, ranking half-life and recent count, launching (`launcher.launch.*`, including `running_apps = "focus"` or `"launch"`) |
| Window switcher | style, previews, scope, grouping by workspace (`switcher.group_by_workspace`, off by default), thumbnail width, columns (`switcher.*`); screen time retention, idle and limits (`screen_time.*`) |
| Notifications | position, width, scale, opacity, joined to the bar (`notifications.joined`, off by default), timeouts per urgency, maximum visible, history size and age, do not disturb, quiet hours, rules (`notifications.*`) |
| On-screen displays | kinds, hold time, scale, opacity, offsets (`osd.*`) |

### System

| Page | Settings |
|---|---|
| Displays | per-display shell surfaces (`displays.surfaces.*`; `sidebar_hover` picks the displays whose edge opens the sidebar, custom edges included), external-monitor and software brightness (`displays.brightness.*`, `displays.soft_brightness.enabled` — overlay dimming below the hardware floor, off by default; the quick-settings slider marks that range), night light (`displays.*`, `night_light.*`) |
| Audio & media | volume step, over-amplification, devices, routes (`audio.*`), players (`media.*`), sounds (`sounds.*`); visualizer and lyrics (Media plugin). Sound and sidebar device pickers share the labels and hidden-device choices configured here: click the current output or microphone name to choose a device |
| Network & Bluetooth | `network.*` (`network.secret_agent`, on by default: Mandara asks for the Wi-Fi, 802.1X, VPN and mobile passwords NetworkManager needs; restart the shell to apply), `bluetooth.*` |
| Power & idle | idle stages per power source, lock grace, battery alert levels (`power.low_percent`, `power.critical_percent`, `power.peripheral_low_percent` — also the coral mark of the battery OSD and the Bluetooth device rings), power profiles, session menu (its entries, the edge dock, grid or cards style — `session_menu.style` = `dock`, `grid` or `cards`, the cards lined up by `session_menu.cards_layout` = `row`, the default, or `column`, both centred and wrapping when they don't fit —, and where the dock opens: `session_menu.position` = `side`, the default, opposite the sidebar; `left`; `right`; `top`; `bottom`. At the bar, the menu joins an edge-frame bar or opens as a card beside a floating bar; away from the bar, it opens from the screen edge. Around the Notch bar, the background dim follows its rounded ends and shoulders, keeping the bar bright without leaving bright wallpaper at the screen corners. A bottom dock keeps it in a card above the dock), hooks (`idle.*`, `power.*`, `session_menu.*`, `hooks.*`) |
| Date, time & location | formats, the clock panel's calendar (week numbers, `weekend` days, `hijri_dates`, `eastern_numerals`), the digits and calendar of the desktop clocks and widgets (`desktop_numerals`, `desktop_calendar`), calendars (refresh, reminders, agenda days, and `calendar.my_events_color`, `"#e0a458"` by default and empty for the theme's accent, for your own events), location, weather refresh (`datetime.*`, `calendar.*`, `location.*`, `weather.*`) |
| Applications | default and preferred apps, autostart (`apps.*`); `apps.skwir` (on by default; shown in About → Updates) installs and updates skwir, Mandara's Files app, on a home-folder install ([details](install.md#files-app-skwir)), and `apps.playhead` does the same for Playhead, its Music app ([details](install.md#music-app-playhead)). `apps.con` (on by default) keeps con up to date once you added it ([details](install.md#terminal-app-con)). Switching one on later doesn't install it by itself: use **Install** in Studio → About, or `mandara update playhead apply` (`skwir apply`); con is added from Studio → Applications → Mandara apps, or with `mandara update con apply` |
| Compositor | the generated drop-in (`compositor.manage`), window look, effects, rules, tags and layouts (`compositor.*`), border colours (`integrations.compositor_borders`); on MangoWM, which overview the shell opens (`compositor.mango_overview.style` = `classic`, the default packed-card overview, or a MangoWM 0.19+ workspace overview: `workspace-all`, `workspace-occupied`, `workspace-scroll-all`, `workspace-scroll-occupied`) and optional overview visuals, written only when set: the classic overview's `gap_inner` and `gap_outer` (MangoWM's `overview_gap_inner` / `overview_gap_outer`, also used by its hot area and overcircle) and the workspace overview's `gap`, `scroll_direction`, `focused_dim_opacity` and `unfocused_dim_opacity`; the Config doctor's start-up notification about new problems in your compositor config (`compositor.doctor_notify`, on by default) |

### Security & accounts

| Page | Settings |
|---|---|
| Login & Lock Screens → Login | the greeter's own designer (look, timings, backgrounds) |
| Login & Lock Screens → Lock | **design** (`lock.design`: `mandara`, `midnight-card`, `material-you`, `ghostline`, `chrome-halo` or `meridian`), clock (`lock.clock_style`, `lock.clock_scale`, `lock.clock_color`), background (`lock.background`, `lock.blur`, `lock.dim`, `lock.vignette`), password input (`lock.field_style`, `lock.field_width`, `lock.prompt_text`), **password symbols** (`lock.password_symbols`: `shapes-to-dots`, `shapes`, or `dots`; `lock.password_shape_ms` hold time), avatar & greeting (`lock.show_avatar`, `lock.avatar_shape`, `lock.greeting`), what it shows, OLED care, **low-battery mark** (`lock.low_battery_percent`), **biometric & passwordless unlock** (`lock.biometric_trigger`: `off`, `on-enter` or `on-wake`) and a read-only **Lock PAM stack** status card |
| Privacy | indicators, ignored apps, camera poll (`privacy.*`) |
| General → Security | polkit agent, keyring prompter, **password dialog width** (`general.auth_dialog_width`, 360–640 px, both the polkit and keyring-unlock dialogs) |

### Extend — plugin settings

Each plugin's modal also lists the shell settings it drives. New in this
pass are the refresh intervals, list lengths and thresholds that used to be
fixed:

| Plugin | Keys (`plugins.settings.<id>.…`) | Default |
|---|---|---|
| Resources (`resources`) | `refresh_ms` (also the bar rings), `disks_every_s`, `top_apps`, `temps_shown`, `disk_warn_percent`, `disk_full_percent`, `bar_style` (`rings`, `icon`, `numbers`, `sparkline`, `chart`), `bar_metrics` (`both`, `cpu`, `memory`), `bar_refresh_ms` (the Numbers, Sparkline and Chart chips while the bar shows them, 500–10000 ms) | 1500 ms, 15 s, 5, 8, 80 %, 90 %, rings, both, 1000 ms |
| Process hunter (`processes`) | `refresh_ms`, `hot_cpu_percent` | 1500 ms, 50 % |
| Containers (`containers`) | `hot_cpu_percent`, `refresh_s` (list refresh while the panel is closed, 5–600 s) (plus engine, stopped containers, log lines) | 80 %, 30 s |
| Updates (`updates`) | `first_check_delay_s` (0–600 s after login), `news_count` (Arch news headlines, 1–5), `run_in` (`mandara`: in the panel with progress, or `terminal`), `nixos_keep` (generations a NixOS clean-up keeps, 1–30) | 20 s, 1, `mandara`, 5 |
| Media (`media`) | `lyrics_rows` (odd, 3–9), `bar_title` (the track beside the icon in the bar), `hide_when_paused` (the bar item only while something plays) | 5, on, off |
| Workspaces (`workspaces`) | `labels` (`auto`: the number or a name of up to two characters, `number`, `dots`), `app_icons` (the apps' icons on each pill), `hide_empty` (only tags / workspaces with windows, plus the active and urgent ones) | auto, on, off |
| Active window (`active-window`) | `show` (`app-and-title`, `app`, `title`), `max_width` (120–720 px) | app and title, 420 px |
| Audio (`audio`) | `bar_level` (the volume beside the speaker icon) | on |
| Equalizer (`equalizer`, opt-in) | `on`, `preset` (a built-in id such as `bass-boost`, `custom` or one of your names), `auto_preamp`, `custom` (`gains`: ten dB values, `preamp`), `presets` (`[[…presets]]` with `name`, `gains`, `preamp`; up to 64), `devices` (output node name → preset; up to 64); see [Equalizer](plugins.md#equalizer) | off, `flat`, on, flat, none, none |
| Power (`power`) | `bar_percent` (the charge beside the battery icon) | on |
| Screenshot (`screenshot`) | `cursor` (the pointer in pictures; the toolbar's pointer button or P flips it live), `toolbar_position` (`top`, `bottom`; the toolbar's arrow button or M flips it live), `toolbar_scale` (0.75–1.5 ×, also its hint strip), `escape` (`close`: Esc closes snipping, or `toolbar`: keep the idle toolbar), `countdown` ("Capture in N s" and `--delay` without a number, 1–10 s) | off, top, 1 ×, close, 3 s |
| Screen recorder (`screenshot`, `record_*`) | `record_backend` (`auto`, `gpu-screen-recorder`, `wf-recorder`, `builtin`), `record_source` (`screen`, `region`, `window`: what `record start` and shortcuts take), `record_monitor` (an output name; empty = the focused display), `record_resolution` (`native`, `1080p`, `1440p`, `4k`: a limit, never upscaled), `record_fps` (24, 30, 60, 90, 120), `record_codec` (`h264`, `hevc`, `av1`), `record_quality` (`low`, `medium`, `high`, `custom`), `record_bitrate` (custom quality, 1000–150000 kbit/s), `record_container` (`mp4`, `mkv`, `webm`), `record_width` (the built-in encoder's width limit, 640–3840 px), `record_audio` (`none`, `system`, `mic`, `both`), `record_audio_output` / `record_audio_input` (device names; empty = the default), `record_countdown` (0, 3, 5, 10 s), `record_directory`, `record_filename` (strftime), `record_open_folder` | auto, screen, focused, native, 30, H.264, high, 12000, MP4, 1600 px, none, default, 0 s, Videos/Recordings, `Recording_%Y-%m-%d_%H-%M-%S`, off |
| Clipboard (`[clipboard]`) | `pinned_shown` (pinned rows above the history, 0–12), `preview_lines` (lines of code, CSS and Markdown per row, 0–8), `kind_chips` (filter chips by kind), `max_collected` (entries kept in collections) | 4, 3, on, 500 |
| Services (`services`) | `list_refresh_s`, `failed_check_s` (plus default view, alert, journal lines) | 4 s, 60 s |
| Drives (`drives`) | `usage_every_s`, `full_warn_percent` | 10 s, 90 % |
| Network speed (`net-speed`) | `interval_s` | 1 s |
| Network (`network`) | `networks_shown`, `vpns_shown`, `bar_style` (`icon`, `name`, `signal`, `both`), `bar_width` (room for the name, 60–240 px) | 7, 4, icon, 120 px |
| Clock (`clock`) | `agenda_rows` | 5 |
| To-do (`todo`) | `panel_rows`, `card_rows`, `default_list` (list name; empty: Inbox), `show_completed`, `sort` (`newest`, `oldest`, `alphabetical`), `bar_count` (empty: all lists, or a list name) | 14, 8, Inbox, on, newest, all |
| Notes (`notes`) | `default_topic` (empty: Notes), `storage_folder` (empty: `~/.local/share/mandara/notes`), `preview_by_default`, `editor_font` (`sans`, `mono`), `editor_size` | Notes, data folder, on, sans, 13 px |
| Bluetooth (`bluetooth`) | `battery_warn_percent` (coral follows Power → peripheral alerts), `bar_style` (`icon`, `name`, `battery`), `bar_width` (room for the device's name, 60–240 px) | 30 %, icon, 120 px |
| Notifications (`notifications`) | `bar_style` (`icon`: the bell and badge, `latest`: the latest notification and the count), `bar_width` (room for its text, 80–360 px) | icon, 180 px |
| Authenticator (`authenticator`) | `visible_rows` | 6 |
| Wallpaper generator (`wallpaper-generator`) | recipe, size, format, folder, schedule and video loops: see [Wallpaper generator](#wallpaper-generator) | |
| Wallhaven (`wallhaven`, opt-in) | `wallpaper.wallhaven_query` (default search; empty: the toplist), `wallpaper.wallhaven_sorting` (`toplist`, `date_added`, `views`, `favorites`, `random`) — shown on Studio → Wallpaper while the plugin is on; off, no Wallhaven request is made | empty, toplist |
| Cursor themes (`cursors`, opt-in) | `compositor.input.cursor.*` — written to the compositor drop-in, `~/.icons/default` and applied live only while the plugin is on | unset |
| Sound themes (`sound-themes`, opt-in) | `sounds.theme` (the theme Mandara's own sounds play from, set by Apply; used whether or not the plugin is on), `sounds.desktop_sync` (Apply to apps: GTK's `org.gnome.desktop.sound`, existing `settings.ini` files and `kdeglobals`, only while the plugin is on); the event switches `sounds.lock`, `devices`, `trash`, `brightness_change`, `complete` and `sounds.quiet_in_dnd` | your desktop's, on; on, on, on, off, on; on |
| Task progress (`progress`, opt-in) | `notify` (a notification when a task is done or fails), `show_when_idle` (a quiet ring in the bar when nothing is running) | on, off |
| Eye breaks (`breaks`, opt-in) | `every_min` (active minutes between short breaks), `short_s`, `long_every_min` (0: no long breaks), `long_min`, `style` (`notification`, `overlay`), `skip_fullscreen` | 20 min, 20 s, 60 min, 5 min, notification, on |
| Presentation mode (`presentation`, opt-in) | `auto_screen_share` (on while an app shares the screen) | off |
| Share to phone (`share`, opt-in) | `minutes` (the link stops after this long, 1–120), `once` (stop after the first download) | 10 min, on |
| Uptime monitor (`uptime`, opt-in) | `checks` (`https://…`, `http://…` or `host:port`, optionally `Name=target`, comma-separated), `interval_s` (10–3600), `notify` | empty, 60 s, on |
| Local AI (`local-ai`, opt-in) | `provider`, `server`, `model`, `use_api_key`, `reply_tokens`, `context_bytes` | Ollama, provider's local address, no model selected, no optional key, 1024 tokens, 16384 bytes; an existing Ollama `url` is preserved ([guide](local-ai.md)) |
| Git repositories (`git-repos`, opt-in) | `roots` (folders to look in, comma-separated), `depth` (1–6) | `~/projects, ~/Projects, ~/code, ~/src, ~/dev, ~/git`, 3 |
| CI status (`ci`, opt-in) | `repos` (`owner/name`, comma-separated), `use_gh_token` (the `gh` CLI's login for private repos and higher limits; else `GITHUB_TOKEN`), `notify` | empty, on, on |
| Crash reports (`crashes`, opt-in) | `notify` (a notification for a new crash) | on |
| Sudoku (`sudoku`, opt-in) | `difficulty` (`easy`, `medium`, `hard`, `expert`), `highlight_peers`, `highlight_same`, `conflicts`, `mistakes`, `timer`, `hints`, `clear_notes`, `accent` (`primary`, `secondary`, `tertiary`), `bar_time`, `sidebar_style` (the sidebar card: `solid`, `glass`, `minimal`), `sidebar_buttons` (Enlarge and Settings under it) | medium, all on but `bar_time`, primary, solid, on |
| 2048 (`2048`, opt-in) | `size` (3–6), `animations`, `undo`, `accent`, `bar_score`, `sidebar_style`, `sidebar_buttons` | 4, on, on, primary, off, solid, on |
| Picture puzzle (`picture-puzzle`, opt-in) | `picture` (`online`: a photo from Wikimedia Commons; `built-in`; `wallpaper`; `own`: one you choose), `subject` (`surprise`, `animals`, `birds`, `flowers`, `food`, `buildings`, `landscapes`, `vehicles`, `space`), `pieces` (`12`, `24`, `48`, `96`, `150`, `300`), `turned` (deal pieces turned), `ghost` (the faint finished picture), `animations`, `undo`, `timer`, `accent`, `bar_progress`, `sidebar_style`, `sidebar_buttons` | online, surprise, 24, off, on, on, on, on, primary, off, solid, on |
| Number slide (`number-slide`, opt-in) | `size` (3–8), `mark_placed`, `animations`, `undo`, `timer`, `accent`, `bar_time`, `sidebar_style`, `sidebar_buttons` | 4, on, on, on, on, primary, off, solid, on |
| Minesweeper (`minesweeper`, opt-in) | `level` (`beginner`, `intermediate`, `expert`, `custom`), `width` (6–30), `height` (6–24), `mines` (1 to 711; at most nine fewer than the field has cells), `no_guess`, `questions`, `chords`, `undo`, `timer`, `accent`, `bar_time`, `sidebar_style`, `sidebar_buttons` | beginner, 20 × 14 with 45, off, on, on, on, on, primary, off, solid, on |
| Jannah (`jannah`, opt-in) | `rotate` (`daily`, `hourly`: how often the desktop widgets change their reminder; the panel and sidebar pick a fresh one each time they open), `sources` (`both`, `quran`, `hadith`), `show_translation`, `arabic_size` (`small`, `medium`, `large`), `bar_label` (`glyph`, `step`), `reminders` (`off`, `morning`: one from 07:00 to noon, `spread`: `reminder_count` a day, 1–1440, evenly from `reminder_start` to `reminder_end`, but never more than one a minute, `times`: at every `HH:MM` in the list `reminder_times`; other digits, `：`, and commas, semicolons or spaces between several in one entry are read too, and one that can't be read is skipped and named in Studio), `language`. The older `morning_reminder = true` still means `morning` while `reminders` is not set; where it is still written, it follows what you choose in Studio or by command, so an older version keeps to it | daily, both, on, medium, glyph, off (5 a day, 08:00 to 22:00, no times), follow |
| Qur'an (`quran`, opt-in) | `reciter` (`ar.yasseraldossari`, `mp3quran.258`, `ar.abdulsamad`, `ar.husary`, …), `translation` (an edition id; empty: the plugin language's default), `arabic_size`, `language` | Yasser Al-Dossary, default, medium, follow |
| Hadith (`hadith`, opt-in) | `collections` (downloaded ones), `show_translation`, `arabic_size`, `hide_chain` (set the chain of narrators aside in al-Bukhari and Muslim; the hadith itself is always whole and opens with the one who tells it from the Prophet ﷺ), `rotate` (`daily`, `hourly`), `daily_collections`, `bar_label` (`glyph`, `reference`), `language` | bukhari, muslim; on; medium; on; daily; bukhari, muslim; glyph; follow |
| Prayer times (`prayer-times`, opt-in) | `language`, `adhan` (the call to prayer at each prayer; the recording downloads once when you turn it on) | follow, off |

`language` (Jannah, Qur'an, Hadith, Prayer times) is `follow` (Mandara's
language) or a language code (`en`, `ar`, `fa`, `ur`, `es`, `pt`, `fr`,
`it`, `de`, `tr`, `ru`, `hi`, `mr`, `bn`, `te`, `id`, `sw`, `vi`, `zh`, `ja`,
`ko`): that plugin's surfaces switch to it, and so do the meanings when an
edition exists for that language (Qur'an has Italian via Piccardo; Hadith
has no Italian edition, so it keeps English meanings and labels them as
English). The rest of the shell keeps its own language.

Older plugin settings (weather, prayer times, pomodoro, screenshot and
recording, updates, world clock, power history, media lyrics, visualizer,
tray, drives, containers, services) are unchanged.

### Covered by a global setting

Some values deliberately have no knob of their own because a global one
already scales them:

| Values | Covered by |
|---|---|
| per-element corner radii | Themes → Corner roundness (`style.radius_scale`), bar / panel / card radii |
| panel and card spacing, padding, widths | `panels.width_scale`, `panels.padding`, `sidebar.look.*` |
| text and icon sizes | `typography.scale`, `bar.text_scale`, `bar.icon_scale` |
| animation durations and springs | `motion.*` (speed, reduce motion), panel / sidebar spring overrides |
| colours, glows and alphas | the theme's tokens, `*.opacity`, `bar.tint`, `style.backdrop_dim` |
| the plugins' quick toasts | `panels.toast_ms` (they stay 65 % as long) |

## Guard

`crates/mandara-ui/tests/no_hardcoded.rs` scans the shell, Studio, greeter
and service sources (tests, comments, strings and `const` items stripped)
for bare `px(<number>)`, `Duration::from_millis(<number>)` and
`Duration::from_secs(<number>)`. The few files that still have such
literals (fixed dialog and Studio geometry) are listed with a reason and an
exact count in `crates/mandara-ui/tests/literal_allowlist.tsv`; a new literal
fails the test — make it a setting, or a named constant whose comment says
why it is fixed. Studio's settings audit (`settings_audit.rs`) separately
checks that every Studio control has code that reads it and every plugin
setting the shell reads has a control.

### Adding a setting

1. A config field (or a plugin key) with its default = today's value, and a
   named range (`mandara_config::surfaces::ranges`, or a `*_RANGE` constant
   next to the plugin's default).
2. Read it from the config snapshot where it's used, clamped to the range —
   no restart, no per-frame allocation.
3. A registry entry (`crates/mandara-studio/src/registry*.rs`) on the right
   page; plugin keys go in the plugin's group so they appear in its modal.
4. Translate the label and help (`MANDARA_I18N_DUMP=1 cargo test -p
   mandara-i18n`, then the twenty catalogs in `crates/mandara-i18n/locales`).

Built-in code can borrow text with `PluginsConfig::setting_str`, or use
`setting_or_else` when constructing a typed fallback is expensive. The latter
only runs its closure for a missing or invalid value; `setting` keeps its
existing eager-default behavior. Resolve a view's settings once per immutable
`ConfigStore::snapshot()` where possible, and refresh them when that snapshot
changes rather than cloning TOML values during every frame.

## KWin integration

On Plasma Wayland, Mandara’s native KWin driver reads workspaces, windows
and outputs through Plasma protocols. KWin settings stay in Plasma System
Settings: Studio locks the compositor settings it cannot apply and explains
why. Autostart uses Mandara’s own XDG desktop entry. See
[Plasma / KWin](install.md#plasma--kwin) for setup and supported controls.

## Aqueous integration

In an Aqueous session, Mandara's native driver follows workspaces, windows
and outputs over the IPC socket Aqueous exports as `AQUEOUS_SOCKET`.
Aqueous's settings stay in its own files in `~/.config/aqueous`: Mandara
writes no drop-in or include line there, and Studio locks the compositor
settings it cannot apply and explains why. See [Aqueous](install.md#aqueous)
for setup and what the bar can control.

## labwc and COSMIC integration

labwc and COSMIC have no IPC socket: Mandara follows their workspaces with
the standard `ext-workspace-v1` Wayland protocol, and their windows with
the wlr foreign-toplevel protocol (labwc) or `ext-foreign-toplevel-list-v1`
plus COSMIC's toplevel protocols (COSMIC). labwc keeps its settings in
`~/.config/labwc` (`rc.xml`, `autostart`) and COSMIC in COSMIC Settings:
Mandara writes no drop-in or include line for either, and Studio locks the
compositor settings it cannot apply and explains why. See
[labwc](install.md#labwc) and [COSMIC](install.md#cosmic) for setup and what
the bar can control.

## Jay and Pinnacle integration

Jay is followed with the same standard Wayland protocols as labwc, once its
own config lets Mandara use them. Pinnacle is followed over its gRPC socket
(`$PINNACLE_GRPC_SOCKET`). Jay keeps its settings in
`~/.config/jay/config.toml` and Pinnacle in your own Rust or Lua program in
`~/.config/pinnacle`: Mandara writes neither, except Jay's colours when you
turn on the Jay template in [App themes](app-themes.md), with a backup and
undo. Studio locks the compositor settings it cannot apply and explains why.
See
[Jay](install.md#jay) and [Pinnacle](install.md#pinnacle) for setup and what
the bar can control.

## scroll and dwl integration

scroll is followed over the same kind of socket as Sway (`$SCROLLSOCK`).
Mandara writes its settings to `~/.config/mandara/generated/scroll.conf` and
adds one include line to your scroll config, each change checked with scroll's
own validator. dwl has no config file at all: its settings are in the
`config.h` it is built from, so Mandara writes nothing and Studio explains why
those settings are locked. Mandara reads dwl's tags from what dwl tells the
program it starts, or controls them when your dwl has the `ipc` patch. See
[scroll](install.md#scroll) and [dwl](install.md#dwl) for setup and what the
bar can control.

## Zoolander integration

Zoolander is followed over its control socket
(`$XDG_RUNTIME_DIR/zoolander-<display>.sock`). Its settings are a Lua program of
your own in `~/.config/zoolander`, so Mandara writes nothing there and Studio
explains why the settings it can't apply are locked. See
[Zoolander](install.md#zoolander) for setup and what the bar can control.

## Desktop widgets

`[desktop.widgets]` lists everything painted on the wallpaper layer
besides the image (model: `crates/mandara-config/src/desktop_widgets.rs`).
The list is empty by default and an empty list costs nothing — no plane,
no timer, no sampler. Each `[[desktop.widgets.items]]` is one widget; its
`kind` picks the variant and the variant's keys sit beside the common ones.
`desktop.widgets.hidden = true` hides every widget at once — the depth
clock and the cards too — without switching any off (the desktop menu's
*Hide desktop widgets*, `mandara msg desktop widgets hide|show|toggle`);
desktop edit mode shows them anyway. `desktop.widgets.animate_while_covered
= true` keeps the widgets sampling and drawing while tiled or fullscreen
windows cover the desktop (the audio visualizer and the depth clock's
audio ring included), though never while the session is locked or the
screens are off. Many compositors stop sending frame callbacks to a
covered desktop; there the widgets keep moving at a reduced rate, at
most about 10 frames a second, except on the GPU wallpaper
(`MANDARA_WALLPAPER_RENDERER=gpui`), which can't wake itself without a
callback yet and holds their last frame on those compositors. Off, the
default, they hold their last frame and the spectrum tap stops, which is
what saves the GPU while they can't be seen.
The setting doesn't change a live wallpaper's own pause rule
([Video wallpapers](#video-wallpapers)): `wallpaper.video.pause_when =
"covered"`, the default, pauses it under windows, `"fullscreen"` only
under a fullscreen one, and `"never"` keeps it playing behind them. The
online feeds (`GitHub`, exchange rates, AI usage, games) pause under
windows either way.

The clock `face` values also include `word`, `split-flap`, `nixie` and
`binary`. Date widgets accept `layout = "ticket"`, `"perpetual"` or
`"moon-calendar"`; weather accepts `"ribbon"`, `"thermometer"` or
`"humidity-rose"`. They use the existing appearance and placement fields.

Authentication screens have separate, empty collections: `[lock.widgets]`
in the shell config, and `[widgets]` in `greeter.toml`. Their `items` use
this same schema, with a maximum of 24 eligible passive widgets. `units`
is `metric` or `imperial`; optional `weather` contains public `latitude`,
`longitude` and `place`. Invalid coordinates are discarded. Account feeds,
calendar events, private countdown details, interactive cards and actions
are excluded. Text decorations keep their custom text when copied: that
text remains public on the login or lock screen. See the
[login/lock editor](lock-and-login.md#widgets-on-login-and-lock-screens).

| Key | Meaning |
|---|---|
| `id`, `enabled` | stable id (`clock-2`), on / off |
| `place.displays` | connector names it shows on; empty = every display |
| `place.anchor` | `top-left` … `bottom-right`, `center`: the display point and the widget point pinned together |
| `place.x`, `place.y` | offset from the anchor, fractions of the display (−1 … 1) |
| `place.scale` | 1 = designed size on a 1080 px tall display (0.25 … 4) |
| `place.opacity` | 0 … 1 |
| `place.depth` | `behind` (between the wallpaper and its subject; needs a depth mask and Fill = Cover) or `front` |
| `place.rotation`, `place.flip_x`, `place.flip_y` | turn the painted widget (−180 … 180 degrees) and mirror it; interactive cards stay upright |
| `look.tone`, `look.accent` | `auto` (light or dark against the wallpaper under it), `on-surface`, `accent`, `custom` with `look.custom_color` / `custom_accent` (`#rrggbb` or `oklch(L C H)`) |
| `look.font` | `widgets` (Typography → Desktop widgets, `typography.widgets_font`; the display face when that is empty), `display`, `ui`, `arabic`, `mono`, or `custom` with `look.font_family` |
| `look.effect`, `look.effect_strength` | `none`, `shadow`, `glow`; strength 0.1 … 2 (1 = as designed) |
| `look.align` | `auto` (with the anchor; decorations centre), `start`, `center`, `end` |
| `look.plate` | `none`, `glass` (theme surface at `look.plate_opacity`, 0.05 … 1, with a specular rim) or `solid`; `look.plate_radius` (0 … 64) and `look.plate_padding` (0 … 96), reference px. On a plate, `auto` colours read against the plate. |
| `look.plate_shape` | `rect` (corners from `plate_radius`), `circle`, `squircle`, `cookie` and `flower` (`plate_lobes` 3 … 24, `plate_depth` 0.02 … 0.3), `pentagon`, `chamfer` (`plate_chamfer` 0 … 64), `skew` (`plate_skew` −30 … 30 degrees), `deckle` (torn paper). The same shapes serve check boxes, cells, covers and markers where a kind has a shape option. |
| `look.outline_width`, `outline_tone`, `outline_color` | an outline round the plate (0 … 12 reference px), `auto` / `on-surface` / `accent` / `custom` |
| `look.shadow` | `none`, `soft` or `hard` (a solid offset copy, the sticker look); `shadow_x`, `shadow_y` (−40 … 40), `shadow_blur` (0 … 60), `shadow_opacity` (0 … 1), `shadow_tone` / `shadow_color` |
| `look.header`, `header_size`, `header_rule` | a title line over the widget, its size and a rule under it |
| `look.chrome` | `none`, `window` (a classic title bar with the header in it), `tape` (washi tape across the top, `tape_angle` 0 … 60) or `polaroid` (a white border with a deeper bottom); `chrome_tone` / `chrome_color` |
| `locale.numerals` | `auto` (as `datetime.desktop_numerals`, and with that on `auto` too Eastern Arabic in Arabic, else Western; the Hadith, Quran and Jannah widgets always go by the language here), `western`, `eastern-arabic` |
| `locale.calendar` | `auto` (as `datetime.desktop_calendar`, and with that on `auto` too the Gregorian date, which the depth faces pair with the Hijri one in Arabic, Persian and Urdu; the prayer widget keeps its Hijri date), `gregorian`, `hijri`, `both` or `none` (clocks and the countdown; the Hijri day begins at Maghrib and follows Prayer times' correction) |
| `locale.language` | a language code for names and words (`ar`, `de`, …; empty = the interface's); it also sets the reading direction |
| `locale.hijri_in_arabic` | write the Hijri date in Arabic (left out: only in Arabic, Persian and Urdu); in those languages it has the digits of `locale.numerals`, in others Eastern Arabic ones |

On split-flap, Nixie and binary clocks, **No date** removes the whole date
caption. The word clock shows only time, so Studio locks its calendar control
with an explanation.
Notes keep their paper's automatic ink until you choose a text colour. Monitor
gauges combine dotted and wavy rings; continuous audio waves lock the gap
control because they have no separate bars.

`[desktop.widgets] version` records the defaults a list was written for:
a list from before version 1 (no numerals, calendar or widgets font yet)
is upgraded once to show exactly what it showed (Western digits unless
`eastern_numerals` was set, the depth pill's two calendars, the display
face through `widgets`). A list from before version 2 leaves what only the
old defaults had set to the language: the depth pill's two calendars, the
Arabic face's Eastern digits and Hijri dates in Arabic. With an Arabic,
Persian or Urdu interface nothing changes on the screen: a value that would
look different by itself stays written out. What you had chosen differently
stays. `calendar = "auto"` is left out of a saved widget, which an older
version can then still read. Every kind comes
from a first-party plugin
(`desktop-clocks`, `desktop-monitor`, `desktop-decorations`,
`desktop-visualizers`, `desktop-now-playing`, `desktop-calendar`,
`desktop-weather`, `desktop-world-clock`, `desktop-countdown`,
`desktop-productivity`, `desktop-sky`, `desktop-identity`, `desktop-fun`,
`desktop-info`); a widget whose plugin is off isn't drawn.

Kinds:

- **`clock`** — `face`: `superscript`, `headline`, `day-block`, `ring`,
  `greeting`, `day-numeral`, `minimal`, `analog`, or the depth clock's own
  `stacked` / `classic` / `arabic` (with its glow, date pill and audio
  ring; the first enabled one is drawn). `seconds` (superscript and
  analog: only that small plane redraws each second, and only while the
  desktop is visible), `date`, `weather` (needs the weather plugin and a
  location), `audio_ring` (depth faces), `ring_progress` = `hour` / `day`,
  `dial_numbers` (analog). Other clocks redraw once a minute.
  More faces: `stack` (a stacked card), `shape` (the time in
  `face_options.shape`, which can `spin` a little each minute),
  `dot-matrix` and `pixel` (`square_dots`, `unlit` dots), `boxes` (a digit
  in each `box_shape`, `week_strip`), `hud` (`slant`, `moon`, the part of
  the day), `numerals` (hands over giant numerals), `orbit`, and
  `template`: `lines` you write, each `{ text, size, weight, opacity,
  accent, caps }`, with `{HH}`, `{H}`, `{hh}`, `{h}`, `{mm}`, `{ss}`,
  `{ampm}`, `{time}`, `{weekday}`, `{wd}`, `{day}`, `{dd}`, `{month}`,
  `{mon}`, `{MM}`, `{year}`, `{greeting}`, `{daypart}` and `{hijri}`. The
  analog dial takes `analog = { dial, dial_fill, marks (none / dots /
  ticks / numbers), hour_hand (classic / fill / hollow), hand_width,
  seconds_style (hand / dot), date_style (under / bubble / box),
  dial_turn }`; the greeting clock takes your own `phrases` and a
  `subtitle`.
- **`progress`** — `period` (`hour`, `day`, `week`, `month`, `year`),
  `style` (`ring`, `wavy-ring`, `bar`, `dots`), `label` (what's left),
  `thickness`.
- **`todo`**, **`note`**, **`pomodoro`**, **`quote`**, **`notebook`**
  (`desktop-productivity`; read from the To-do, Notes and Pomodoro
  plugins) — to-do: `list` (a list's name, empty = all), `rows`,
  `show_done`, `checkbox` (a shape), `ruled`, `title`, `add_row`, `width`,
  `text_size`; a click on a task ticks it. Note: `note` (a title, empty =
  the latest), `sheet` (`theme`, `pastel`, `paper`, `custom` with
  `sheet_color`), `ruling` (`plain`, `ruled`, `grid`, `dots`), `lines`,
  `word_count`. Pomodoro: `style` (`ring`, `dots`), `controls`, `size`;
  a click starts or pauses it. Quote: `quotes` (`text — author`; empty =
  152 built-in sayings, each checked against its source and shown with its
  work when it fits), `every` (`day`, `hour`, `click`), `mark`. Notebook:
  `tabs`, `tab_shape`.
- **`date`** — `layout` (`month`, `week`, `agenda`, `tile`), `marker`
  (today's shape), `week_numbers`, `event_dots`, `rows` (agenda). Events
  come from `[calendar]`.
- **`sky`** (`desktop-sky`) — `layout` (`sun-arc`, `moon`, `globe`),
  `size`, `dashed`, `ticks`, `arc_height`, `labels`, `shaded`, `moon`.
  Computed from the weather location and the clock; the globe shows the
  real day / night line (no map).
- **`weather`** also takes `layout` = `sentence` (`sentences`: your own
  lines per condition), `disc` (`disc` size, `dotted_ring`) and `hourly`
  (`hours`, `fill`).
- **`profile`**, **`shortcuts`**, **`toggles`**, **`sliders`**,
  **`palette`** (`desktop-identity`) — profile: `avatar` (a shape),
  `login`, `uptime`, `show_status`. Shortcuts: `items` (app ids, folders
  or links), `folders`, `layout` (`grid`, `list`), `columns`, `tile`,
  `colorful`, `labels`. Toggles: `toggles` (`wifi`, `bluetooth`, `dnd`,
  `night-light`, …), `shape_off`, `shape_on` (the tile morphs), `columns`,
  `labels`. Sliders: `levels` (`volume`, `brightness`), `vertical`,
  `length`, `thickness`; click or scroll to set. Palette: `swatch`,
  `labels`, `columns`; a click copies the colour.
- **`pet`**, **`bubbles`**, **`photo`**, **`sticker`** (`desktop-fun`) —
  a desk pet (`animal`: `cat`, `dog`, `rabbit`, `fox`; `coat`, counted from
  1: four coats, three for the fox; `size`, 40 to 400, 84 to start with;
  `name`; 12 fps while seen, 4 fps
  asleep between midnight and six, a click pats it), bubbles (`count`, `min_size`, `max_size`, `speed`,
  `width`, `height`; 24 fps while seen), a photo frame (`folder`,
  `minutes`, `crop`, `width`, `height`; a click shows the next) and a
  sticker (`image`, `size`, `border`: a die-cut outline).
- **`media`** — `layout` (`vinyl`, `device`, `shaped`, `side-pill`,
  `halftone`, `lyrics`), `size`, `spin` and `grooves` (vinyl), `shapes`
  (the shaped cover's shapes), `dot_pitch` and `dither` (halftone),
  `lines` (lyrics), `controls`. Only while a player is loaded; the record
  turns only while music plays and the desktop shows.
- **`fetch`**, **`screen-time`**, **`prayer`**, **`search`**, **`glance`**,
  **`github`**, **`currency`**, **`ai-usage`**, **`games`**
  (`desktop-info`) — the machine card (`layout` = `terminal`, `rows`,
  `grid`; `rows`, the lines shown: `os`, `kernel`, `compositor`, `cpu`,
  `gpu`, `memory`, `uptime`, `shell`, `screen`; `logo`, `colors`), screen time (`days`, `apps`; needs the Screen
  time plugin), prayer times (`layout` = `ring`, `list`; `arabic_names`;
  needs the Prayer times plugin), a search field (`width`, `shape`,
  `placeholder`; opens the launcher), at a glance (`weather`). GitHub:
  `user`, `online` (default `false`: nothing is fetched until it's on),
  `weeks`, `cell` (a shape), `summary`. Exchange rates: `base`, `pairs`,
  `decimals`, `online` (default `false`; from open.er-api.com). AI usage:
  `read_logs` (default `false`; Claude Code's logs in `~/.claude/projects`,
  never sent anywhere), `days`, `budget_millions` (a weekly meter, 0 =
  none). Games: `count`, `cover` (a shape), `names`; installed Steam
  games, a click starts one. Network answers are cached in
  `~/.cache/mandara/desktop-feeds/` (GitHub for six hours, rates for
  twelve) and nothing is fetched while the desktop is covered or locked.
- **`monitor`** also takes `style` = `meters`, `bars` or `thermals`, with
  `ring_width`, `wavy`, `dotted`, `start_angle` and `segments`; the
  **`visualizer`** takes `shape` = `led` (segmented LED meter) and the
  **`decoration`** `shape` = `tape`.
- **`monitor`** — `style` = `column` or `gauges` (ring gauges for the
  readings that are a share, the rest listed under them); `rows` in order
  (`cpu`, `cpu-graph`, `gpu`, `vram`, `memory`, `swap`, `gpu-power`,
  `cpu-temp`, `gpu-temp`, `fan`, `battery`, `disk`, `download`, `upload`,
  `net-graph`; every one but `vram` and `swap` by default; rows the machine
  can't read are hidden, and the GPU rows show one line per GPU when there
  are several), `interval_s` (1 … 60, default
  2), `width` (reference px), `title`. Sampling runs only while a monitor
  shows on a visible display (not covered by a fullscreen / tiled window,
  not locked, screens on — `desktop.widgets.animate_while_covered` lets a
  covered desktop keep sampling) and only reads the shown rows; only the values
  plane redraws. The GPU readings (AMD and Intel from sysfs, NVIDIA from
  `nvidia-smi`) come from the same sampler as the resources panel, so a
  card is read once however many of them show.
- **`weather`** — `layout` = `hero` or `compact`, `location`, `details`
  (feels like, humidity, wind), `days` (0 … 7 days ahead). From the
  Weather plugin's forecast; redrawn when it changes.
- **`world-clock`** — `cities` (names or IANA zones; empty = the World
  clock plugin's), `offsets` (hours ahead or behind, tomorrow / yesterday),
  `horizontal`. Redrawn once a minute.
- **`countdown`** — `title`, `date` (`YYYY-MM-DD`; empty = the next New
  Year's Day), `show_date`, `count_up` (days since, after the date).
- **`decoration`** — `shape`: `text` (`text`, `vertical` top-to-bottom
  columns right to left, `size`, `weight`, `tracking`), `disc`, `circle`,
  `stripes`, `waves`, `rule`, `frame` (`width`, `height`, `stroke`,
  `count`), and the ornaments, drawn from numbers with `count` parts each:
  `rays` (a sunburst), `rings`, `orbits`, `star` (woven, as on a
  mashrabiya), `rosette`, `arches`, `brush` (one stroke round), `seeds` (a
  sunflower's spiral), `dots` (a dot screen), `grid` (drafting paper),
  `tiles`, `hills`, `skyline`, `sprig`, `constellation` and `confetti` (cut
  paper). `seed` picks another drawing of those that vary, `across = true`
  makes one as wide as the display; `rotation` in degrees. Drawn once.
- **`visualizer`** — `shape`: `bars`, `mirrored`, `wave`, `radial`;
  `bars`, `length` (radial: diameter), `height`, `angle`, `gap`, `fps`
  (15 … 60, default 30), `silence_s` (freeze and stop listening after this
  much silence; music starting again resumes it). Listens to the spectrum
  only while a player is playing and the desktop is visible; its plane is
  sized to the shape.
- **`card`** — an interactive card or GPU visualizer on its own small
  surface (`card`, `options`), drawn by the shell's card host — see
  [Desktop cards and visualizers](#desktop-cards-and-visualizers).

The depth clock that predates widgets (`[wallpaper] desktop_clock`,
`clock_style`, `clock_x` / `clock_y` / `clock_scale`, `show_date`,
`show_weather`, `audio_ring`) is moved in once as the widget
`depth-clock` (`desktop.widgets.migrated = true`); from then on the widget
is the source and those `[wallpaper]` keys are rewritten from it on load.

```toml
[[desktop.widgets.items]]
id = "clock-1"
kind = "clock"
face = "day-block"
[desktop.widgets.items.place]
anchor = "top-right"
x = -0.06
y = 0.1
```

## Wallpaper slideshow

`[wallpaper.slideshow]`, edited in *Studio → Wallpaper → Slideshow* or with
`mandara msg wallpaper slideshow …`. Keys added after 0.4.0 default to the
behaviour before them, so an older table keeps its folder, order, interval
and pause.

```toml
[wallpaper.slideshow]
enabled = true
interval_minutes = 30          # 1 to 10080 (a week)
order = "shuffle"              # shuffle (each once per round) | random | alphabetical | newest
source = "folder"              # folder | playlist
directory = ""                 # empty: the wallpaper folder
subfolders = false             # every sub-folder (else one level, like the picker)
playlist = []                  # wallpapers picked for source = "playlist"
light_directory = ""           # used instead while the theme is light (empty: the folder above)
dark_directory = ""            # …and while it is dark
on_start = false               # a new wallpaper each time the shell starts
pause_on_fullscreen = true
pause_on_battery = false
pause_when_locked = true       # also while the screens are off
hours = false                  # only change between `from` and `until` (may cross midnight)
from = "08:00"
until = "22:00"
transition = "desktop"         # desktop (wallpaper.transition and crossfade_ms) | fade | wipe | grow | none
transition_ms = 1200           # 100 to 5000, when transition isn't "desktop"
per_display = false            # each display its own wallpaper (written to wallpaper.variants.monitors)
```

No timer runs while the slideshow is off. While it is on, one timer sleeps
until the next change; a change that is due but paused is looked at again a
minute later (or when the `from` time comes). Turning `per_display` off
hands the displays showing slideshow wallpapers back to the main one; your
own per-display choices stay.

## Video wallpapers

Video frames and their surrounding fill color cover the entire display at
fractional scales, including the last row and column of pixels.

A video clip can be the wallpaper: pick it in the picker (video items
carry a badge), set it with `mandara msg wallpaper set clip.webm`, or let
`wallpaper random` and the slideshow choose it. It loops seamlessly behind
the clock and the desktop widgets. AV1 in WebM / MKV or IVF (`.webm`,
`.mkv`, `.ivf`, 8- or 10-bit 4:2:0, audio ignored) plays in pure Rust;
H.264 and VP9 play through `ffmpeg`, with VA-API when the GPU can.

**Clips play as they are when they can.** Auto (`wallpaper.video.codec`)
asks the GPU which codecs VA-API can decode. A clip whose codec the GPU
already handles is not converted. When the GPU cannot decode AV1 (most
cards older than about 2021, including Polaris), Auto converts to H.264 or
VP9 so playback can stay on the GPU. A clip that can still play from its
source stays in the slideshow and in Surprise me; showing it starts that
copy. `decode` is `auto`, `hardware` (VA-API) or `software`. Studio →
Wallpaper → Video has both choices.

**Other videos are converted once** when they cannot play as they are.
Choose an MP4, MOV or M4V, or a WebM / MKV in another codec, and the shell
converts it in the background with your system's `ffmpeg`:

- Your current wallpaper stays until the copy is ready. A notification says
  the conversion started and when it's done; the picker shows its progress,
  and `mandara msg wallpaper current` reports it under `converting`.
- The copy keeps the picture only (no sound), at most 2560 × 1440 and
  60 fps, and goes to `~/.cache/mandara/videos/`. It is named after the
  source's path, size and modification time, so an edited clip is converted
  again. The folder keeps at most 2 GiB: the copies played longest ago go
  first, never one a display, a variant or the slideshow playlist uses. A
  copy left damaged (a crash or a full disk) is removed and made again.
- One conversion runs at a time, at low priority. Choosing another
  wallpaper cancels it and removes the partial file.
- `ffmpeg` needs the encoder for the codec Auto or Studio chose: SVT-AV1
  (`libsvtav1`, preferred), libaom (`libaom-av1`) or rav1e (`librav1e`)
  for AV1, `libx264` for H.264, and `libvpx-vp9` for VP9. Most
  distributions' `ffmpeg` packages include them. `mandara install` offers
  `ffmpeg` as an optional package.
- Without `ffmpeg`, or without that encoder, the clip is refused and the
  notification (or `wallpaper set`'s error) says what to install. You can
  also convert a clip yourself to the codec you want to play:

  ```sh
  ffmpeg -i clip.mp4 -vf "scale=-2:'min(1440,ih)'" -c:v libx264 -crf 23 -an clip-h264.mp4
  ```

Until it is converted, a clip is listed in the picker (its thumbnail comes
from `ffmpeg`), but `wallpaper random` and the slideshow skip it. A
wallpaper the desktop can't show at all (a missing or damaged file) is no
longer a silent grey desktop: a notification says why, once per session.

- **One decoder per clip.** Every display showing the same clip shares one
  decode thread (VA-API through ffmpeg when the GPU can, otherwise
  the built-in rav1d for AV1); each display converts the decoded
  picture straight into its own wallpaper buffer at the clip's resolution,
  and the compositor scales it with the fill mode (Tile shows a clip once,
  centred).
- **Stills where a picture is needed.** The first frame is cached as a
  poster (`~/.cache/mandara/posters/`): crossfades from and to images,
  thumbnails, the lock screen and `wallpaper render-preview` use it. Match
  colors takes the theme from a keyframe in the middle of the clip.
- **No depth subject.** The subject moves, so videos skip the depth effect's
  cut-out; the clock and widgets sit on top of the clip.
- **Paused, it costs nothing.** No decoding and no timers while the session
  is locked, the screens are off, windows cover the desktop
  (`pause_when`), on battery (`pause_on_battery`) or when the compositor
  stops drawing the desktop. The frame on screen stays. A covered desktop
  lets the decoder go at once, so a paused clip costs a still's CPU and
  memory. If the compositor stops sending frame callbacks, the decoder
  stays until that wait has lasted a minute, then it is let go. A still
  wallpaper never starts any of this.

| Key (`[wallpaper.video]`) | Default | |
|---|---|---|
| `pause_when` | `covered` | `covered` (a tiled or fullscreen window on the visible workspace), `fullscreen`, `never` |
| `pause_on_battery` | `true` | Keep the current frame while unplugged |
| `max_fps` | `30` | Highest frame rate drawn (1–60); frames above it are skipped, but every frame is still decoded |
| `still_frame` | `false` | Show the first frame only: the cost of a still image |
| `codec` | `auto` | `auto` (follow the GPU), `av1`, `vp9`, `h264` |
| `decode` | `auto` | `auto`, `hardware` (VA-API), `software` |

Decoding is the cost of a playing video wallpaper, and it depends mostly on
the clip's detail and bitrate. Measured with a release build in the demo
sandbox (2560 × 1440 output, 16-core Ryzen 9 9950X with other builds
running, synthetic 30 fps clips from `mandara-media`'s `make_test_clip`),
in CPU of one core for the whole shell process:

| clip | smooth gradients (≈ 0.3–0.5 Mbit/s) | dense texture and grain (≈ 5–9 Mbit/s) |
|---|---|---|
| 1080p30 | about 55 % | about 130–175 % |
| 1440p30 | about 95 % | about 200 % |

Paused, the shell is back at its idle cost (0.2 % in the same sandbox). A
playing clip also holds the decoder's pictures: plan for about 60–140 MiB
more resident memory at 1080p–1440p. A covered or locked desktop
releases that memory at once. If the compositor stops sending frame
callbacks, the decoder stays for up to a minute, then it is let go.
Smooth, slow loops at 1080p (what Mandara's wallpaper generator
makes) are the efficient choice; check a clip with
`cargo run --release -p mandara-media --example decode_bench -- clip.webm`.

## Wallpaper generator

The `wallpaper-generator` plugin (opt-in) keeps its settings in
`[plugins.settings.wallpaper-generator]`, edited in *Studio → Wallpaper →
Generator*. Only values that differ from the defaults are written; a
missing or invalid key falls back to its default on its own, and numbers
are clamped to their ranges.

| Key | Default | |
|---|---|---|
| `recipe` | *(empty)* | The current recipe as the engine's TOML table (`style`, hex `seed`, `palette = { named = "…" }` / `{ custom = [hex…] }` / `{ theme = […] }`, `[params]`); empty: a mesh gradient in Mandara Corniche |
| `tone` | `theme` | `theme` (follow light / dark mode), `dark`, `light` |
| `size` | `display` | `display` (the 4K class fitted to the primary display's shape), `1080p`, `1440p`, `4k`, `5k`, `8k`, `uw1440`, `portrait4k`, `custom` |
| `custom_width`, `custom_height` | `3840`, `2160` | For `custom` (640–16384 px per side, at most 7680 × 4320 = 33 177 600 px in total; a larger area is shortened) |
| `format` | `webp` | `webp` (lossless), `png` (lossless), `jpeg` |
| `jpeg_quality` | `92` | 60–100 |
| `directory` | *(empty)* | Output folder (`~` allowed); empty: `Generated` inside the wallpaper folder, which the picker lists |
| `apply` | `true` | Set a wallpaper you generate as the desktop background |
| `seed_locked` | `false` | Shuffles and variations keep the layout seed |
| `variation` | `0.6` | How far variations stray (0.05–1) |
| `schedule.enabled` | `false` | Opt-in: no timer and no thread exist while it is off |
| `schedule.every_minutes` | `360` | 15 minutes to a week |
| `schedule.mode` | `random` | `random` (any style), `variation` (of the current recipe), `reseed` (the recipe, new layout) |
| `schedule.kind` | `still` | `still` or `video` |
| `schedule.apply` | `true` | Each result becomes the wallpaper |
| `schedule.keep` | `30` | Newest generated files kept in the folder (0–1000; 0 keeps all); only files with a recipe sidecar are ever removed |
| `video.seconds`, `video.fps` | `10`, `24` | Loop length (2–60 s) and frame rate (12–60) |
| `video.size` | `1080p` | Size class of loops (`custom` isn't offered: AV1 in pure Rust takes about 30 s for a 10 s 1080p loop) |
| `video.quality` | `70` | 0 (smallest) – 100 (best picture) |

Every generated file has a hidden recipe sidecar next to it
(`.<file>.recipe.toml`): `wallgen remix`, the picker's Remix and Studio's
Recent read it. The schedule remembers its last run in
`~/.local/state/mandara/wallgen.toml`, so a restart keeps the rhythm, and a
schedule that missed runs while the machine was off runs once, shortly
after the shell starts, never in a burst. Turning it on starts the clock:
the first wallpaper comes one interval later.

## Desktop cards and visualizers

Items of kind `card` (model: `crates/mandara-config/src/desktop_cards.rs`)
are interactive, so each one is its **own small layer surface** on the
Bottom layer (`mandara-desktop`) — never a full-screen one — sized to the
card, with the pointer passing through everywhere outside the card
(visualizers take no input at all). A surface exists only while its card
shows and is destroyed when it hides. `place.*` works as for every widget
(anchor, offset, displays, scale, opacity); cards keep clear of the bar's
reserved edge, and right-to-left languages mirror the anchor.

| `card` | Shows | `options` |
|---|---|---|
| `now-playing` | album art (decoded at its display size), title, artist, a wavy progress line, previous / play / next, synced lyric lines with the current one glowing. Only while a player is loaded; fades out `grace_s` after it stops. Redraws once a second while playing. | `width` (280–520), `lyric_lines` (0–4), `squiggle`, `grace_s` (0–60, default 8) |
| `calendar` | this month, today highlighted, previous / next / Today, the next `[calendar]` event. Redraws at midnight and when calendars reload. | `width` (240–420), `agenda` |
| `wave` | a smoothed, mirrored spectrum filling a strip along the anchor's top or bottom edge, accent gradient with a soft glow | `height` (40–320), `glow`, `opacity` |
| `framed-bars` | a bordered glass box of segmented bars with falling peak caps | `width`, `height`, `bars` (8–96), `opacity` |
| `mirrored-bars` | a full-width strip of bars mirrored round its middle | `height` (24–200), `bars`, `opacity` |
| `plugin:<id>/<widget>` | a third-party plugin's desktop widget, drawn by its `desktop-widget` export on a glass card ([PLUGINS.md](../PLUGINS.md#desktop-widgets)) | `width` (120–720), `height` (60–640), `numerals`, `calendar`, `language` (told to the plugin) |

`[visualizers]` paces the three visualizers: `fps` (15–60, default 30 — a
timer asks for the next frame, the display's refresh never drives them)
and `silence_s` (1–60, default 5). They subscribe to the spectrum while a
player is *playing* or while any unmuted app or game sends audio to a live
output sink; after `silence_s` of silence they drop the subscription and
stop drawing (zero CPU); while playback remains active a new sound or track
wakes them, and they listen again for 1 s every 30 s (a quiet intro or
game menu); a quiet subscription is only checked four times a second, never
drawn at the frame rate, and once playback stops their surface is destroyed
after the same window.

```toml
[[desktop.widgets.items]]
id = "card-1"
kind = "card"
card = "wave"
[desktop.widgets.items.options]
height = 160
glow = true
[desktop.widgets.items.place]
anchor = "bottom"
```

## Desktop menu

`[desktop.menu]` shapes the desktop's right-click menu (model:
`crates/mandara-config/src/desktop_menu.rs`; Studio → Desktop → Context
menu). A file without it gets the ring with every item. The menu's
surface exists only while it shows; it has no timers and keeps no state
once closed.

Labels in the middle wrap to two lines, then shorten with an ellipsis.
Text and shortcuts stay inside the circle with padding; smaller circles
prioritize the label when a shortcut would crowd it.

| Key | Values | Default |
|---|---|---|
| `style` | `ring` (icon buttons round the click) or `classic` (the glass list) | `ring` |
| `labels` | `hub` (the middle names the item under the pointer), `around` (a label beside it, outside the ring), `always` (every item named under its icon; the ring grows to fit) | `hub` |
| `gesture` | `both`, `click` (right-click, then click an item), `drag` (hold the right button, move toward an item, let go; letting go anywhere else closes it) | `both` |
| `submenu` | when Add widget's outer ring opens: `hover` or `click` | `hover` |
| `radius` | centre to the items, logical px (80–160; it grows on its own when many items need room) | `100` |
| `item_size` | an item's button, logical px (36–56) | `44` |
| `opacity` | the glass (0.6–1) | `0.96` |
| `animation` | `follow` (Studio → Motion's popup speed, feel and reduced motion) or `own` | `follow` |
| `speed` | with `animation = "own"`: playback speed (0–3, 0 opens and closes at once); reduced motion still applies | `1` |
| `items` | the items in menu order (below) | every built-in item |

`[[desktop.menu.items]]` lists the items in order, each with an `id` and
`enabled`. The built-in ids are `edit-desktop`, `add-widget`,
`toggle-widgets` (shows only while the desktop has widgets),
`change-wallpaper`, `next-wallpaper` (with a slideshow or its folder),
`themes`, `displays`, `terminal`, `screenshot` and `studio`; a built-in
missing from the list comes back at the end, switched on, and an unknown id
is skipped. Up to eight `custom` items run a program of your own: `label`
(up to 40 characters), `icon` (a bundled icon name) and `command`, the
program and its arguments as a list, started directly in your home folder,
never through a shell.

```toml
[desktop.menu]
style = "ring"
labels = "hub"
gesture = "both"

[[desktop.menu.items]]
id = "edit-desktop"
enabled = true

[[desktop.menu.items]]
id = "custom"
enabled = true
label = "Files"
icon = "folder"
command = ["nautilus", "--new-window"]
```

## A bar on a side edge

`bar.position = "left"` or `"right"` puts a slim vertical bar
(`bar.vertical_width`, 32–64, default 40) on that edge. It is always drawn
as the edge frame (`bar.layout` is kept for when you move it back), it
reserves exactly its width (an exclusive zone on its side) and takes input
only on itself. Zones run top → middle → bottom: start group at the top,
center group centred, end group at the bottom. Plugins draw a compact
column form — stacked clock digits, number-only tags in a column, tray
icons stacked, icon over value for sound and mini stats; an item whose
content is still wider than the bar is left out there. Panels
and the main menu grow sideways out of the bar (the same morph, turned
90°); the launcher keeps its own edge and opens beside the bar.

`bar.screen_frame` draws a thin border (`bar.frame_thickness`, 2–16,
default 6) round the rest of the display, joined to the bar with concave
corners. It reserves no space of its own (keep the compositor's outer
gaps at least that wide) and never takes clicks. A flush top or bottom
edge frame or hairline can have it too: strips on the three edges the bar
doesn't cover, with the bar's corner curves moved in to them, and a regular
sidebar joined to the bar replaces the strip on its edge.

Interplay: auto-hide doesn't apply to a bar on a side edge; the dock can't share its
edge (it moves to the bottom there); the sidebar slides out beside the
bar when they share an edge (its hover trigger is then off — open it from
the bar or `mandara msg sidebar toggle`); the power dock's hover trigger
is off on the bar's edge. `mandara msg bar position left|right|top|bottom`.

### How a flush sidebar joins the bar

A flush sidebar (`sidebar.look.attach = "flush"`) is one piece with an
attached bar: the bar's own fill, and concave fillets of the bar's flare
radius wherever its inner edge meets the bar or a screen edge.

- **Edge frame:** it hangs from the frame, a fillet tucked under the
  frame and another into the far screen edge; the frame's screen corner on
  that side moves to the sidebar's edge as it slides out.
- **Hairline:** square joints (the hairline has no flares) and the accent
  line turns down the sidebar's inner edge.
- **Notch:** the sidebar rises to the notch's edge; once it reaches the
  notch the two merge, the notch ending square at the sidebar with a
  fillet under it. A sidebar narrower than the gap beside the notch hangs
  from the edge on its own shoulder.
- **A bar on a side edge:** beside a bar on its edge it continues the strip, carrying
  the bar's top and bottom fillets (or the screen frame's corners) to its
  own edge; on the other edge it flares into the top and bottom edges.

Glass pills, the island, the micro pill and a floating frame leave nothing
to join, so the sidebar floats there, `sidebar.look.margin` clear of the
screen edges and the bar.

### Multiple bars (`[bars]`)

A configuration can hold several bars, each a full set of the settings above
(its own edge, style, size, item look, auto-hide and widgets). They live
under `[bars]`, keyed by an id, with an explicit order:

```toml
[bars]
order = ["main", "status"]

[bars.main]
name = "Main bar"
position = "top"

[bars.status]
name = "Status"
position = "bottom"
layout = "hairline"
height = 24
right = ["resources", "net-speed"]
```

The first bar in `order` is the **primary** bar: global features (the
launcher, notifications joined to the bar, the session menu) and the
`/bar/...` config paths and `bar …` commands use it. Reordering the list
changes the primary; removing it promotes the next bar; the last bar can't
be removed. Studio → Bars → Items has the builder that adds, selects,
duplicates, reorders, renames and switches bars off without deleting them,
and the Items, Presets, Layout, Appearance and Behaviour tabs apply to the
selected bar (Studio moves it to the front internally, so saved values keep
their place).

- **Same edge:** two bars on one edge stack in list order, the first nearest
  the screen edge; each reserves its own strip, so windows tile below all of
  them. Separate edges never overlap: a vertical bar spans between the top
  and bottom stacks, and the regular sidebars span between them too. Each bar
  auto-hides on its own `auto_hide` (its reveal strip slides only that bar;
  `bar hide` hides them all).
- **Displays:** each bar has its own `displays` (`all`, `primary` or a list of
  outputs), replacing the old single `[displays.surfaces.bar]` (moved into
  the primary on load). Studio → Bars → Layout's *Choose displays* opens
  Displays → Shell for the selected bar, not the primary.
- **Widgets and styles:** every bar has its own `left` / `center` / `right`
  plugins, `style` and bookkeeping, so a style or an item on one bar never
  touches another.
- **Looks and presets** continue to change only the primary bar; your other
  bars and their items stay as you set them. `bars style <bar> …` applies a
  preset to one bar explicitly (styles whose rail is a regular sidebar stay on the
  primary).
- **Panels** open from the item's own bar and clear every bar stacked on that
  edge.
- **Compatibility:** an older single `[bar]` table is read once and moved
  into `bars.main`; `/bar/...` stays an alias for the primary, so existing
  configs, scripts and profiles keep working. `[bar]` is no longer written
  (a rollback to an older build shows the primary's defaults until it is
  upgraded again).
- **Limits:** Studio adds up to eight bars; a hand-edited file with more is
  kept (nothing is deleted silently) and Add stays disabled.

### Item shapes and bar styles

With `bar.item_capsules` on, every bar item sits on a shape of its own:

```toml
[bar]
item_capsules = false
item_capsule = ["clock"]   # a capsule under just these items
item_shape = "tile"      # capsule | tile (Material corners) | squircle | connected (a group whose items touch)
icon_shape = "circle"    # match (the item shape) | circle | cookie | clover | flower | burst | squircle
icon_fill = "accent"     # match (capsule_fill) | accent | tertiary: solid tones icon items are drawn in
item_inset = 6           # 0–14: space between the items and the bar's long edges (default 3)
```

An icon-sized item (about as long as it is thick) takes `icon_shape`; any
shape but `match` also makes it square, so it reads as a round button. The
round Material 3 Expressive shapes are painted from overlapping circles,
so over a see-through bar (`bar.opacity` below 1) they draw as plain
circles. `side_bars.icon_shape` does the same for a regular sidebar's pill items
(`match` follows the bar). `bar.height` goes up to 60 for the taller
styles.

With glass pills at the top or bottom, `bar.pill_rows` stacks a pill's items
on two rows: `single` (the default), `double`, or `auto`, which adds the
second row only to a pill whose items no longer fit. Windows and panels keep
clear of the taller pill.

**Bar styles** set all of this at once: Studio → Bars → Presets
(*Expressive*, *Tile dock*, *Rail*, *Segmented*, *System monitor*,
*Stanley Bridge*, *Pharos Beam*, *Raml Tram*, *Taskbar*, *Montaza Pier*) or
`mandara msg bar style expressive|tile-dock|rail|segmented|system-monitor|stanley-bridge|pharos-beam|raml-tram|taskbar|montaza-pier|none`.
*Taskbar* is a full-width bottom bar with the workspaces at its start, the
launcher and the **Taskbar** item (`taskbar`: the dock's pinned apps, then every app with a
window, from the window list; on a compositor without one, the
compositor's own client list marks what runs and a click starts the app)
centred, and the clock stacked over the date on the right.
The Taskbar item's own settings (Studio → Plugins → Taskbar,
`[plugins.settings.taskbar]`) leave it as it always looked until you change
them: `material` (`none`, `classic` or `liquid`: a tray of the dock's glass
under the buttons, at the bar's height), `grain` and `grain_amount` (the
tray's [grain](#surface-grain)), `indicator` (`line`, `dot`, `dots`,
`glow`, `none`), `focus_style` (`tint`, `raised`, `accent`, `none`),
`labels` (`none`, `focused`, `running`) and `label_width` (48–240 px),
`group_windows` (on: one button per app; off: one per window, named after
its title), `window_count`, `urgent` (apps asking for attention turn coral,
on by default), `icon_size` (14–24 px) and `spacing` (0–12 px).
`previews` shows pictures of an app's windows in the item's panel, to switch
to one or close it: `off` (the default), `click` (on a right click) or
`hover` (when the pointer rests on the app, and on a right click). Up to
`preview_count` (1–8, 4 by default) stand side by side, each
`preview_width` wide (160–320 px); an app with more windows gets a compact
list, or with `preview_scroll = "horizontal"` a row that scrolls sideways.
The panel pins and pops out like any other, and the pictures are dropped as
soon as it closes. On a compositor that can't capture windows, each window
shows its app's icon and title instead.
A style sets the layout, edge and height, the item and icon shapes and
colours, insets and spacing, the screen frame, the notch's width
(*Pharos Beam*), a floating frame with outlined items and wider side gaps
(*Montaza Pier*: `bar.floating_frame`, `bar.capsule_outline`,
`bar.side_gap`), the bar font (*System monitor* uses your monospace font,
`typography.bar_font`), and for *Expressive* and *Raml Tram* a rail joined
to the bar (`[side_bars]`, left side on, right side off: scalloped
buttons for Expressive, flowers for Raml Tram). The bar remembers it as
`bar.style`; picking any other preset or a Look, or `bar style none`,
first puts every field the style changed back to its default. The side
gap is the exception: *Montaza Pier* records the gap it found
(`bar.style_items.side_gap_was`) and gives that back. Once you set the
gap yourself while the pier is on (in Studio, with `mandara msg` or by
editing the file), the gap is yours and stays when the style goes, even
when you set it back to the pier's own 12 px. Picking or clearing the
style from an older copy of your settings (another Studio window, a save
racing yours) works out the gap it records or gives back from the bar
as it is when the change lands, so it never puts back a gap set in
between, and clearing it from a copy where the gap was already yours
still gives back the gap a pier picked again in between was keeping; a
gap you set yourself from an older copy is an ordinary edit,
and the last one saved wins, as for every setting. Mandara tells your gap
from the pier's by comparing the settings before and after a change, so
two cases still count as the pier's: a gap you change in the file and put
back to 12 px before Mandara reads the file again (it sees 12 both
times), and, from an older copy, a gap you set to the very one the pier
recorded in the same change that leaves the pier (the same before and
after as leaving the pier alone, so a gap set in between stays). A Look
of yours that sets the pier records the gap of the bar it lands on,
never its author's.
Studio's presets can lay out their own items too (*Use the preset's
items*); `bar style` never does.

**Hiding an item for now.** The eye beside an item in Studio's layout
designer hides it without taking it off: the item keeps its place, and the
bar's `hidden_items` lists it (`side_bars.left.hidden_items` and
`side_bars.right.hidden_items` for the regular sidebars). Moving a hidden item keeps
it hidden, taking it off forgets it, and Looks never carry the list.

**Your items stay.** Whatever a preset or a Look lays out on the bars is
recorded (`bar.layout_items`, and `bar.style_items` for what a style adds
while keeping your items), and the next one takes exactly that away. An
item is yours when you placed or moved it in Studio's bar builder
(`bar.yours`) or when no preset put it there; a config from before this
was recorded counts the shipped bar and regular sidebars, the active Look's and
the active style's own items as theirs and everything else as yours.
Your items come back after every switch, never twice: in their zone (in
the start and middle zones after the layout's own items, in the end zone
before them, so the session button keeps the far end); an item on a regular
sidebar that stops showing moves to the bar's zone in the same place (top →
start, middle → middle, bottom → end). A plugin you removed never comes
back, and the plugins your items and desktop widgets need stay on.
Switching back and forth gives the same bar every time.

While a bar draws its items on tiles of their own (every style, and a
regular sidebar with pill items), the workspace / tag buttons take its shapes
too: each tag is a flower, cookie, burst, squircle, tile or a piece of a
connected group, showing the icon of the app on it (or its number when
it's empty, or when `[plugins.settings.workspaces] app_icons = false`).

### Bar commands

`mandara msg bar hide` puts the bar away and frees its space until
`mandara msg bar show` (or `bar toggle`); touching its edge still peeks it
out, as with auto-hide. It isn't saved: a restart brings the bar back. A
bar on a side edge always stays.

## Regular sidebars (`[side_bars]`)

Besides the main bar, a slim **left and right regular sidebar** can hold plugin
chips: icons, pills and islands, never widget cards. Each side has three
groups (top, middle, bottom), and a chip opens its plugin's panel sideways
out of its bar, on that monitor only, like a chip in the main bar. Plugins
draw their column form there (stacked clock digits, a vertical workspace
strip, icon over value), whatever edge the main bar is on. Regular sidebars
appear on an output unless a bar shown there takes that same edge (each
bar's own `displays` decides where it shows), span between the top and
bottom bar stacks, and never join the main bar's own edge. They are off by
default:

```toml
[side_bars]
enabled = false          # the master switch
joined = true            # one frame with the top / bottom bar (see below)
shape = "pills"          # separate regular sidebars: pills | island | slab
width = 40               # 28–72 px
edge_gap = 6             # 0–32: gap to the screen edge (separate) and around the end groups
chip_size = 34           # 16–72: an item's extent across the bar (at most the width)
chip_padding = 7         # 0–20: space above and below an item's content
chip_spacing = 4         # 0–24: gap between items
chips = "icons"          # icons | pills (a pill per item) | island (one per group)
icon_shape = "match"     # pill items about as long as they're thick: match (the bar's icon_shape) | circle | cookie | clover | flower | burst | squircle
chip_fill = 1.0          # 0–3: strength of the pill / island wash
align = "screen"         # middle group: screen (middle of the edge) | between | start | end
corner_radius = 16       # 0–36: pills, island, slab and items (times Style → roundness)
flare_radius = 18        # 0–40: the curves where it meets the bar, the screen edge and its panels
opacity = 1.0            # separate regular sidebars: background opacity (0–1)
tint = 0.0               # separate: share of the side's accent in the fill (0–0.6)
glass = false            # separate: your wallpaper, frosted, under the fill
rim = true               # separate: the specular rim light…
rim_intensity = 1.0      # …and its strength (0–2)
shadow = true            # separate: a soft shadow (strength: bar.shadow_strength)
reveal_delay_ms = 150    # unpinned: rest on the edge this long to slide it out (0–1500)
hide_delay_ms = 600      # unpinned: it slides away this long after the pointer leaves (0–3000)

[side_bars.left]
enabled = true
pinned = true            # stays, with its depth reserved so windows tile beside it
accent = "theme"         # theme | secondary | tertiary | emerald | amber | coral
top = ["workspaces"]
middle = []
bottom = ["wallpaper", "screenshot"]

[side_bars.right]
enabled = true
pinned = true
accent = "theme"
top = ["clock"]
middle = ["power"]
bottom = ["notifications"]
```

Each regular sidebar can also have a look of its own, over the shared one. Any
key left out follows the shared `[side_bars]` setting (`chips`,
`icon_shape`) or the bar's (`item_shape`, `icon_fill`):

```toml
[side_bars.right]
chips = "pills"          # icons | pills | island
item_shape = "squircle"  # capsule | tile | squircle | connected
icon_shape = "squircle"  # match (like the other items) | circle | cookie | clover | flower | burst | squircle
icon_fill = "accent"     # match (the wash) | accent | tertiary
item_inset = 3           # 0–20: space between the items and the bar's long edges (sets the item size)
style = "tile-dock"      # the bar style that set these (see below)
```

A **bar style for one regular sidebar** sets those keys at once:
Studio → Bars → Sidebars (the *Style* chips above each bar's groups) or
`mandara msg side-bar style left|right expressive|tile-dock|rail|segmented|none`
(the four original styles; the newer ones shape the whole bar).
It shapes that bar alone: the main bar, the other regular sidebar and the shared
settings stay as they are. Another style, or `none` (*Shared*), clears
exactly what the last one set; a regular sidebar you shaped by hand is never
cleared.

- **Joined (the default).** The top (or bottom) bar and the regular sidebars
  become one frame, like a puzzle piece: each regular sidebar is a column of the
  bar's own fill hanging from it, with concave curves where it meets the
  bar and the far screen edge. The bar is drawn as the **edge frame**
  while they're joined (not floating); `bar.layout` and
  `bar.floating_frame` are kept and come back when they're separate. The
  frame shares the bar's material (`bar.opacity`, `bar.tint`), so the
  separate-only material settings above don't apply. Only a top or bottom
  bar joins; beside a left or right main bar the other regular sidebar floats.
- **Separate.** Each regular sidebar floats `edge_gap` clear of its edge, below
  the bar's reserved band: a glass pill per group, one island packing the
  groups, or a slab along the whole edge (panels pour out of the slab; they
  float beside pills and islands). They have their own opacity, accent
  tint, frosted glass, rim light and shadow.
- **Pinned or not.** A pinned regular sidebar reserves its depth (plus
  `bar.window_gap`) as an exclusive zone. Unpinned, it slides off its
  edge and reserves nothing; resting the pointer on that edge for
  `reveal_delay_ms` brings it back, and it stays out while the pointer is
  on it or one of its panels is open.
- **The widget sidebar gives way.** While a regular sidebar holds its
  edge, the widget sidebar (and its hover trigger, pin and reserved space) is not
  used; `[sidebar]` is kept unchanged and comes back when regular sidebars are
  off or that side is switched off. The power dock's hover edge is off on
  an edge with a regular sidebar.

Arrange each group's plugins in Studio → Bars → Sidebars. Its picker
gives each edge a regular sidebar, the widget sidebar or nothing (an edge
holds one of them; a preset's rail changes only with its preset). Below it,
*Regular sidebar* shows each one's top, middle and bottom groups, and its
*Settings* their behavior, shape, items and material.
Commands: `mandara msg side-bars on|off|toggle`, `side-bars join
on|off|toggle`, `side-bar pin left|right [on|off|toggle]`, `side-bar show
left|right [on|off|toggle]`, `side-bars status`.

## Main menu

Right-clicking empty bar space opens the main menu (`bar.right_click`).
`desktop-menu` opens the desktop's menu; `menu` opens the shortcuts menu
(`[bar_menu]`), which Studio → Bars → Behaviour can reorder, switch off, add a saved
profile to, or extend with a program. `[bar] item_capsule` lists plugin
ids that wear a capsule of their own. `[[edges.menus]]` adds a hover
menu or the sidebar on a screen edge (`open = "menu"` or `"sidebar"`).
A split bar (glass pills, the island, the micro pill, the notch, and the
*Segmented* and *Tile dock* styles built from them) has gaps between its
pieces, and those are the desktop: a right-click there opens the desktop's
menu. To have the main menu there too:

```toml
[bar]
right_click_gaps = true   # default false: the gaps are the desktop

[panels]
menu_rail_height = "stretch"   # hug (the default): as tall as its buttons
```

With `right_click_gaps` on, a right-click anywhere in the strip the bar
takes along its edge (between its pieces, past its ends, and in the margin
between a floating bar and the screen edge) opens the main menu. The
desktop's menu is still a right-click anywhere else on the desktop, and
the main menu's **Apps & tools** page gains a **Desktop menu** tile that
opens it where you clicked. Studio shows the setting (Bars →
Behaviour → *Main menu in the bar's gaps*) locked for a full-width bar or
a bar on a side edge (no gaps), while clicks pass through empty bar space, and while
empty bar space opens the desktop's menu or the shortcuts menu.

The glass menu and regular glass sidebars show your wallpaper, blurred. How much
is yours to set (Bars → Drop-down panels → Main menu → *Glass blur* and
*Blur strength*):

```toml
[panels]
surface_blur = "frost"   # solid (the default): the blur as designed
blur_intensity = 16.0    # 0 (sharp) to 30, used with "frost"
```

`menu_rail_height = "stretch"` (Bars → Drop-down panels → Main menu →
*Rail height*) makes the main menu's rail as tall as the panel beside it,
with its buttons spread evenly over that height: each sits in a slot of
the same height, so the gaps between them are equal and the divider stays
halfway between the pages and the shortcuts. With tile patterns on
(`panels.menu_patterns`) a mashrabiya lattice in the tiles' accent rises
from its foot behind the lowest buttons over a soft wash and fades out on
its way up.
Beside a panel no taller than its buttons it
looks like the hugging rail.

## Looks

`[looks]` remembers which one-click look is applied (`active`: a built-in
look's id or one of yours, empty = your own setup) and `wallpaper_colors`
(take the palette from the current wallpaper with the look's scheme
instead of the look's own seed). `fonts_version` is Mandara's own note of
which fonts the Looks came with.

**What a Look owns, and what stays yours.** A look
(`crates/mandara-config/src/looks.rs`) owns exactly what it writes: the
palette (`theme.source`, an HCT palette from an OKLCH seed, `theme.mode`
and `theme.adjustments`); the bar — its layout, edge, frame and opacity,
or a whole bar style with its height and rail — and the items **it** lays
out; `typography.ui_font` / `display_font`, `style.radius_scale` and its
**component designs** (one of the Components presets below, written to
`style.*`; `looks.keep_components = true` keeps yours instead); the
desktop's clocks, dates, monitors, progress, visualizers, decorations and
media and calendar cards (the kinds a look file holds) — applying a look
takes all of these away and then puts its own (`looks.widgets`: their ids
and fingerprints), so its widgets never cover yours or stand beside copies
of them; the settings it names on top — the dock, the motion feel, the
launcher look,
the notification corner, bar auto-hide, hot corners and the ink style —
recorded in `looks.settings` so the next look puts back what it changed;
and the plugins it switched on or off. Everything else is yours and no
look touches it: the wallpaper image, your other widgets (notes, to-dos,
photos, weather, plugin cards and the rest), your bar items (see *Your
items stay* above), the plugins you
switched on (only the dock: a look without one — Redmond and the looks
with a bottom bar — switches it off while it's on, and the next look
switches it back on), the bar's size unless the look carries a bar style, and
every other setting. The widgets a look takes away are not lost: *Restore
my look* brings back the desktop from before your first look, and a
widget you add, move, change or remove while a look is on makes it a look
of your own, which records them. Studio and `mandara msg look apply` /
`look restore` save that look of your own before they switch. Designed
themes (palette presets such as
Catppuccin) only set colours and carry no component designs: they combine
with any components. Applying one from your own setup first saves the
paths it touches as the look profile **Before looks** in
`~/.config/mandara/profiles/`; switching between looks keeps that
snapshot, and *Restore my look* / `mandara msg look restore` applies it
back. `mandara msg look list`, `mandara msg look apply <id>
[wallpaper-colors]`.

New snapshots include all nine plugin groups across the main and vertical
bars. Restoring keeps their original positions, including hidden groups,
while retaining plugins added during a Look. Older snapshots cannot recover
vertical positions that were never recorded.

| id | Look | Components |
|---|---|---|
| `corniche-dusk` | rose glass pills, headline clock, system monitor, now-playing card | Classic |
| `pharos-ink` | monochrome hairline bar with mini stats, greeting clock, calendar card | Minimal |
| `montaza-crimson` | red island bar, framed spectrum box, large clock, vertical calligraphy | Expressive |
| `qaitbay-forest` | green edge frame, giant stacked clock behind the subject, dock now-playing chip | Material You |
| `anfushi-wave` | ocean micro pill, full-width glowing wave, katakana accent | Expressive |
| `night-frame` | violet side bar with screen frame, greeting, calendar card, mirrored bars | Brutalist soft |
| `redmond` | a Windows 11-style desktop: the *Taskbar* style (launcher and apps centred, stacked clock), notifications bottom right, the launcher's drawer from the bottom, no dock, light | Minimal |
| `cupertino` | a macOS-style desktop: a slim top menu bar (launcher, focused app, status items, clock), the magnifying dock, a Spotlight-style search (Beacon), notifications top right, light | Classic |
| `corniche-frame` | the *Expressive* style in a framed screen, day-block clock, glowing wave | Expressive |
| `raml-line` | the *Raml Tram* style, split-flap clock, now-playing card | Material You |
| `lighthouse-rail` | the *Rail* style only, giant numerals, calendar card | Expressive |
| `phosphor` | the *System monitor* style in monospace, pixel clock, system monitor column | Brutalist soft |
| `pharos-lantern` | the *Pharos Beam* style, ring clock | Expressive |
| `stanley-arches` | the *Stanley Bridge* style, analog clock, mirrored bars | Material You |
| `souk-tiles` | the *Tile dock* style, a clock of boxes, light | Classic |
| `sea-glass` | the *Segmented* style (no bar, only islands), orbit clock, music and calendar cards | Expressive |
| `library-desk` | the *Productive* bar at the bottom (tasks, notes, focus timer), minimal clock, calendar, light | Minimal |
| `ink-rush` | a cel-shaded comic desktop: `[style.ink]` outlines, hard shadows and halftone, inked widget plates, the dock, bouncy motion, light | Expressive |
| `zen` | one tiny auto-hiding pill, hot corners (launcher, notifications, overview, session), word clock | Minimal |
| `antoniadis-garden` | an olive garden: the *Montaza Pier* style floating clear of every edge, a day-numeral clock in the serif Amiri face, now-playing card, drifting motion, the Grid launcher, notifications top centre, light | Material You |

The looks that name another app's desktop carry no logos, fonts or
artwork of theirs: they are arrangements of Mandara's own bar styles,
icons, fonts and settings.

### Your own Looks

Change anything a built-in look owns after applying it and Studio keeps the
result as a **child look**: *‹Look› · Custom* (renamable) in
`~/.config/mandara/looks/<id>.toml`, made once per look per Studio session.
While a look of your own is on, every change goes into that look's file, also
after a restart: no copy is made (a check runs 1.5 s after your last change, off
the UI thread; Studio does it while it runs, and when it starts for
changes made meanwhile, from the desktop edit mode or `mandara msg`).
*Save as new Look* or *Duplicate* makes another one when you want it. A
built-in look is
never written. A child records its built-in **parent** and only what you
changed (a delta): applying it applies the parent and then your changes,
so a parent improved in a later release passes on everything you didn't
change. Your looks have their own group in the gallery, before the built-in
ones, and are applied, renamed, duplicated, exported, hidden and deleted
there; built-in looks export too. The eye button puts one away (its id goes to
`looks.hidden`; themes of your own use `looks.hidden_themes`, which also takes
them out of the launcher, the main menu and *Next theme*); *Show hidden*
lists them again.

Versions up to 0.71 made a copy of a copy for each change after a restart
(*Mine · Custom · Custom*). The first start of a newer version gives those
plain names (*Mine 2*, *Mine 3*, the oldest first), makes one of copies that
are exactly the same, and follows the new names in the config and in saved
profiles. The files as they were stay in
`~/.config/mandara/looks/before-cleanup/`.

```toml
# ~/.config/mandara/looks/corniche-dusk-custom.toml
format = 1
id = "corniche-dusk-custom"
name = "Corniche Dusk · Custom"
author = ""
parent = "corniche-dusk"
created = "2026-11-11"
wallpaper_colors = false
unset = []                 # look-owned settings you unset (dotted paths)

[settings.bar]             # what differs from the parent
position = "bottom"

[settings.typography]
ui_font = "Rubik"

# [[widgets]] …            # only when the desktop's widgets differ from the parent's
```

Studio → Themes → Looks also **makes new Looks** for you, as many as you like:
answer a few questions (the mood, the colors, light or dark, where the bar is,
what the desktop shows) or set the style yourself, and *New look* draws the
rest. *Try it on* puts one on your desktop without saving it (`looks.trial` in
`config.toml`; no file in `looks/`), *Put back* returns to what you had, and
only *Save* makes it a look of your own.

A made Look is a whole desktop in one of 24 art styles (liquid glass, art
deco, comic book, zen, blueprint, mashrabiya, synthwave and more), so it
**starts from a clear desktop** and sets more than the others: the grain,
the dock's design, the panels, the sidebar, the window switcher, the
notifications, the volume pill, the lock screen, the power menu, the
wallpaper picker and the desktop menu. Your own widgets that no look
replaces (notes, weather, photos and the rest) are set aside, never deleted
(`desktop.widgets.aside`), and are back with *Put back*, *Restore my look*
or an ordinary look (each whole desktop keeps a set of its own); what the look set returns to what you had. Which corners
do what, where notifications pop up and which edge the dock is on stay
yours.

**Export and import** (`mandara msg look export <id> [file]`, by default
`~/Downloads/<id>.mandara-look.toml`; `look import <file>`; Studio's
*Export* button and *Import a Look…*, the desktop portal's file picker). A
look file carries no assets and nothing personal: its colours are a seed,
a built-in theme or the *wallpaper colors* flag (the importer's own
wallpaper drives it — a wallpaper path is never written); no file paths,
commands, output names, pinned apps, plugin settings or credentials, and
only portable desktop widgets (clocks, monitors, decorations, visualizers,
dates, progress and the built-in cards, on every display). On import a
file is refused when it is over 64 KiB, malformed, of a newer `format`,
based on a look this version doesn't have, or holds an unknown key, a
setting outside what a look owns, a value that doesn't fit, a path-like
value (`/`, `\`, `..`, `~`), a command, a theme that isn't built in or a
widget that isn't portable. Nothing in a file is ever run. An imported
look gets an id of its own (never a built-in's) and a numbered name when
the name is taken. A config from before this release loads unchanged; if
you're on a built-in look with tweaks, the first check (when Studio next
runs) makes the child from what differs.

### Ink style

`[style.ink]` draws surfaces like a comic: any look or you can use it
(Studio → Themes → Fine-tune → *Ink*).

```toml
[style.ink]
outline = 3.0          # px, 0–6: an ink outline round bar items, panels, popups,
                       #   the launcher, the dock, notifications and cards (0: hairlines)
shadow = 5.0           # px, 0–10: a hard offset ink shadow instead of the soft one
texture = "halftone"   # none | halftone (dots) | hatch: shading in the far corner
bubbles = true         # notifications pop up as comic speech bubbles, the tail
                       #   toward the notification corner (not inside a drawer
                       #   joined to the bar)
```

The ink has a touch of the accent's hue: near black on light surfaces and
a light ink on dark ones, over a near-black hard shadow, so the edge stays
strong in both schemes; outlines replace the glass rim. A speech bubble's
tail sits on the bubble's side toward the screen's edge (physical sides,
like the notification corner, also in right-to-left languages), near its
top or its foot, and is part of the area that takes clicks; bubbles pop in
with a little overshoot, and appear at once with reduced motion. Outlines
stay crisp: a hand-drawn wobble would need every edge drawn as a path
instead of the GPU's rounded rectangles, at a cost on every frame. The textures are one cached image each, drawn once on
first use; nothing animates. Text keeps its surface colours, so contrast
is unchanged.
### Surface grain

A fine texture a surface can wear: one settings table for every surface
that offers it (the dock's `[dock.grain]`; the taskbar's tray takes its
style and strength from `[plugins.settings.taskbar]`). New installs ship
film grain on the dock, Studio, cards, bars, launcher and panels. The
taskbar tray stays off unless you turn it on. An existing config keeps
the grain you already saved.

```toml
[dock.grain]
style = "film"      # shipped default; also none, fine, paper, speckle
amount = 0.045      # strongest speck's alpha, 0–0.12
scale = 1.0         # speck size, 1–3 logical px
contrast = 1.0      # 0.5–1.5: higher makes strong specks stand out
tint = "surface"    # shipped dock tint; "neutral" keeps specks grey
seed = 0            # another random field
```

The same table grains the rest of the shell, each surface on its own
(Studio → Themes → Components → Grain):

```toml
[grain.studio]      # Mandara Studio, behind its pages
style = "film"
amount = 0.035
[grain.cards]       # cards and grouped lists, in the shell and in Studio
style = "film"
amount = 0.035
[grain.bars]        # the bars and their capsules
[grain.launcher]    # the launcher
[grain.panels]      # drop-down and plugin panels
```

Tiles are drawn once off the UI thread and shared; a surface without a
style draws nothing.

*Fine* is an even single-pixel sand, *Film* soft clumps like fast film,
*Paper fibre* short horizontal fibres over a faint tooth, *Speckle* sparse
dark flecks on a clean surface. Every number is clamped to its range when
read. Each distinct grain is one 128 × 128 tile drawn once on a background
thread and painted pixel for pixel (crisp at fractional scales, and still
while a surface grows or slides); at most six tiles are kept, the least
recently used leaving the GPU atlas first.

## Font library

```toml
[font_library]
online = false   # true once you agree in Studio → Typography → Font library to browse online
sources = []     # up to 24 extra font indexes, https:// addresses only
```

The library belongs to the Typography plugin. Nothing is contacted until you
turn `online` on, or ask for something that needs it: a button such as
Install or Add, or `fonts install <family>`, `fonts sources refresh` and
`fonts sources add`. Mandara's offline mode blocks all of it.

**Where fonts come from.** The lists of Google Fonts and Noto come from the
public index
[storytold/craft-font-index](https://github.com/storytold/craft-font-index),
at one exact revision: from jsDelivr first, then from GitHub. The font files
come from the same two services, and previews, small pieces of each font,
from Google Fonts. An index you add is contacted at its own address, and its
files at the addresses it gives. All of them see your internet address.
Every file is checked against the size and SHA-256 hash in the list before
it is installed. An index you add is checked the same way, but nobody at
Mandara has looked at it, and Studio says so. An index may be up to 24 MiB
unpacked. No list can lead Mandara to your own computer or local network,
not through a redirect either; only an index you added at such an address is
fetched there, with its files, and from that one host. The services named
above keep working behind a proxy that gives every name a local address. A
server that sends almost nothing is given up.

**Where they go.** Each family gets a folder in
`$XDG_DATA_HOME/fonts/mandara/library` (normally
`~/.local/share/fonts/mandara/library`), written whole or not at all, with a
`.mandara-font.json` beside the files naming what was installed, from where
and under which license. Removing a family deletes only the files listed
there that are unchanged; anything you edited or added stays. Fonts you put
into the folder yourself work in Mandara too. Your other fonts are never
touched. Other apps see the fonts as soon as they next ask
Fontconfig.

**Your own files.** `.ttf`, `.otf`, `.ttc`, `.otc` and `.zip` archives with them.
Files are checked to be real fonts; folders inside an archive are ignored,
and links and archives that unpack to more than 2 GiB are refused. A newer
file of a font you installed before replaces it; other weights and styles
are added to the family.

**If you close Studio early.** A family being installed is finished first,
for up to ten seconds. The families still waiting are offered again the next
time you open the library.

The lists live in `$XDG_CACHE_HOME/mandara/font-library`. They are fetched
again only when you ask; after a month the library offers to refresh them.

## Launcher placement

```toml
[launcher.look]
position = "bottom-center"   # center | top-left | top-center | top-right | bottom-left | bottom-center | bottom-right
align_to_button = true       # in the bar's launcher-button zone, grow out of the button
width = 600.0                # attached (440–960)
height = 560.0               # attached, tallest it grows (240–1000)
center_width = 720.0         # the floating card (480–1280)
center_height = 640.0        # (240–1000)
dim = 0.0                    # 0–0.7; a bar the launcher hangs from stays bright
```

- **Attached at the bar's edge** it grows out of the bar exactly like a
  drop-down panel: the edge frame pours it out with concave flares (same
  radius, flare and fill as panels); floating pills and the island get a
  floating card the panels' `gap` away. Left / right follow the visible bar's
  ends, including a notch, micro pill or island, while staying inside the
  display. With `align_to_button`, a placement whose third of the bar
  holds the bar's launcher button centers on the button and morphs out of
  it.
- **At the other edge** (or on a display without the bar) it opens from the
  bare screen edge: with flares in the edge-frame style (the shipped bottom
  drawer), flush with rounded inner corners for the floating styles.
- **Center** floats a larger card in the middle (scale + fade), clear of the
  bar and the dock.
- With the **dock** on, bottom placements and the center card float above
  the dock (never covered by it), and the launcher opens on click only.
- The open animation follows `[panels] animation` (morph / slide / none)
  and `[panels] spring`; reduce motion makes it appear at once. Left and
  right are physical sides, also in right-to-left languages.
- Older configs' `position = "bottom"` / `"top"` load as `bottom-center` /
  `top-center` (the next save writes the new spelling); `width` stays the
  attached width.
- `mandara msg launcher placement <mode>` sets it (live, even while the
  launcher is open); without an argument it reports the current one.

## Launcher looks

Three ready-made looks set the launcher's style, layout and placement in
one click (Studio → Launcher → Looks, or `mandara msg launcher
look <id>`). Every value stays editable afterwards; the look then shows as
customized. `mandara msg launcher looks` lists them as JSON with the
applied one marked (`"active": "custom"` after your own changes).

| id | Look |
|---|---|
| `classic` (default) | the list launcher: a drawer rising from the bottom edge, search next to the edge |
| `grid` | every app as a large icon in a card in the middle, category chips above, the screen dimmed a little |
| `beacon` | a centred glass search bar in the upper part of the screen in the style of macOS Spotlight, mode buttons beside it, grouped results under it as you type |

```toml
[launcher.look]
style = "classic"            # classic | beacon (a centred search bar; the placement doesn't apply)
layout = "list"              # list | grid
grid_columns = 6             # most tiles per row (3–10); fewer fit a narrower launcher
grid_icon_size = 48.0        # px (32–96)
grid_categories = true       # All / Pinned / category chips above the grid (Tab switches)
group_results = false        # a Top hit, then headings: Applications, Actions & settings, Files…
hints = false                # keyboard hints under the results
beacon_width = 680.0         # the Beacon bar, px (240–960); its mode buttons sit beside it
beacon_top = 0.24            # the Beacon bar's top, a share of the screen height (0.08–0.45)
type_in_overview = false     # typing in Niri's or Umbriel's overview opens the launcher with it
```

- **Grid** shows while nothing is typed and while you type plain words;
  prefixed searches (`:` `@` `#` `*` `~` `>`), `/` and `=` switch to the
  list. Columns follow the launcher's width and the icon size, capped by
  `grid_columns`. Arrows move in two dimensions (left / right swap in
  right-to-left languages), Enter launches, Tab / Shift+Tab switch the
  category, and tiles reflow with a spring as you type. Rows are
  virtualized: only visible tiles lay out and decode their icons.
- **Beacon** floats a 56 px glass capsule centred across the screen with
  its top at `beacon_top` (never under the bar or over the dock), round
  mode buttons at its reading end — Apps, Files, Actions, Clipboard, also
  Ctrl+1–4 (a mode's button hides while its provider is off) — and the
  results in their own glass card under it once you type or pick a mode.
  Tab / Shift+Tab moves between search and the available mode buttons;
  Enter or Space selects the focused mode. Typing or pressing a result
  navigation key returns focus to search. This follows reading order in
  right-to-left languages too.
  Apps shows the grid. Backspace on an empty field or Esc leaves a mode.
  It uses the panels' fill, opacity, rim and shadow, so it follows your
  theme in light and dark.
- **Memory:** colour app icons are decoded at the size they are drawn,
  capped at 8 MiB while the launcher is open (the least recently drawn go
  first, never the visible ones), and every icon and thumbnail it decoded
  is freed when it closes. Nothing runs while it is closed.

## Launcher app synonyms

```toml
[launcher]
app_synonyms = true          # Mandara's everyday words for some apps (Files finds skwir, Music finds Playhead)
```

Some apps answer to everyday words Mandara gives them, in English and in
the language you use Mandara in, next to their own name and desktop-entry
keywords. Today these are skwir (`org.skwir.skwir`, Mandara's Files
app), which *Files*, *File manager* and *Folders* find, and Playhead
(`playhead`, its Music app), which *Music*, *Music player* and *Songs*
find. Typing a whole one of them (`files`, `file manager`, `folders`,
not just `file`) ranks it like an app with that exact name, in every
launcher look. The words come from Mandara's translations, so they work
even where skwir's own entry isn't translated, and an open launcher
picks up your language's words once its translations finish downloading.
Nothing is added for apps that aren't installed.

With `app_synonyms = false` (Studio → Launcher → Search → *Find
apps by everyday words*, or `mandara msg launcher synonyms off`), apps match
only their own names, keywords and desktop ids; skwir still answers to
`skwir`, to the keywords its desktop entry lists and to `org.skwir.skwir`. The launcher's app list refreshes as
soon as the setting changes.

## Launcher files from skwird

```toml
[launcher.file_engine]
enabled = true    # ask skwird, the file index behind skwir, when it runs
start = false     # true: opening the launcher starts skwird if it isn't running
```

The launcher's file search (`~`, and plain searches with *Files in plain
searches*) knows the recent files and the folders of your home it indexes
itself: Documents, Downloads, Pictures, Videos, Music and the desktop, four
levels deep. When skwird runs, it also asks skwird for the best matching
names in your whole home: every word must be in the name, the name's start
and its whole words first, then the last modified. Hidden files and folders
and `node_modules` are left out, with everything below them. skwird is
asked once a word has three bytes or more: three Latin letters, two of
most other alphabets, one Chinese, Japanese or Korean character. It looks
names up by the longest word, and the others only narrow what it found.
A link only skwird knows is shown as a file: it isn't followed.

The launcher never waits for it. Its own results show at once and
skwird's join a moment later, below the result you have selected, so the
selection never moves under you. In plain searches its names rank among
apps and the rest from the next letter you type. Typing again gives up on
the search before. `launcher search` and `launcher run` wait three seconds
at most for skwird's answer, then answer without it. When skwird isn't
running, is older than 0.4.0 (which ranks its answers) or says nothing for
five seconds, the results are the launcher's own, as without it. skwird
answers from what it has indexed already: a search never makes it read
your files.

Mandara only asks a skwird engine that already runs, the system service's
or yours. With `start = true` (Studio → Launcher → Search → *Start skwird when the
launcher opens*), opening the launcher starts `skwird` from your `PATH`
when none answers, and it stops on its own a minute after its last
client. Where skwird's systemd socket is enabled, the first search starts
it whatever this says. Nothing stays open between searches: each one is a
connection of its own, closed as soon as it is answered.

## Sidebar tabs

```toml
[sidebar]
notifications_tab = true    # the built-in Notifications tab, after yours
always_first_tab = false    # true: every opening shows the first tab
add_tab_button = true       # the "+" at the end of the tab strip

[[sidebar.tabs]]
id = "overview"             # stable id (commands, the last-tab state)
name = "Overview"
icon = "grid"
cards = ["quick-settings", "weather", "media", "todo"]

[[sidebar.tabs]]
id = "focus"
name = "Focus"
icon = "timer"
cards = ["pomodoro", "todo", "notes"]   # a widget may sit on several tabs (one shared instance)
```

Configs written before tabs had `[sidebar] cards = [...]`: that list loads
as the first tab, Overview, and the next save writes the `tabs` shape. The
tab shown last is state, not config: `$XDG_STATE_HOME/mandara/sidebar.toml`
(`last_tab = "focus"`).

## Per-widget overrides (`[bar_overrides.<id>]`)

One table per plugin or custom widget id, applied on every bar. In Studio → Bars,
click a widget, then **Settings** → **On the bar**.

```toml
[bar_overrides.clock]
icon_scale = 1.2    # 0.5 to 2.0, times the bar's icon_scale
bare = true         # no capsule behind it
fill = "accent"     # soft | container | accent; leave out to follow the bar
font = "Inter"      # leave out to follow the bar
color = "#7aa2f7"   # capsule: a role (primary, secondary, tertiary, text,
                    # surface, urgent, success, warning) or #rrggbb
capsule_opacity = 0.6
outline = true
outline_color = "primary"
outline_width = 2.0
radius = 8.0
text_color = "text"
text_scale = 1.1
weight = 600
opacity = 0.9       # the whole widget
nudge = -1.0        # px up or down
show_icon = true    # custom widgets only
show_label = false  # custom widgets only
```

`bar.keep_colors = true` keeps capsule and icon fills, capsule strength and
tint when you switch bar styles.

## Main menu grid (`[main_menu]`)

The tiles on the main menu's Apps & tools page. Leave `tiles` out for the
built-in grid; Studio → Bars edits it.

```toml
[main_menu]
columns = 4                 # 3 to 5
rail = ["audio", "network"]  # side rail shortcuts in order; leave out for all
home_hidden = ["volume"]    # profile | media | clock | toggles | volume

[[main_menu.tiles]]
id = "launcher"             # a built-in: its English name, dashed

[[main_menu.tiles]]
id = "network"              # a panel: audio, network, bluetooth, resources,
                            # weather, clock or notifications

[[main_menu.tiles]]
id = "custom"
label = "Files"
command = ["nautilus"]
```

At most 15 tiles are shown.

## Hover panels (`[hover_panels.<id>]`)

Panels that open when the pointer rests on a screen edge or corner. None
exist until you add one, by hand or with
`mandara msg hoverpanels add volume|controls|clock|dashboard|session|utilities`, which copies a preset
into your config for you to change. Studio edits them under Bars → Edges.

```toml
[hover_panels.volume]
edge = "right"            # left, right, top, bottom, top-left, top-right, bottom-left, bottom-right
widgets = ["audio"]       # ids of plugins with a sidebar card, and "clock"
```

| Key | Default | Range | Meaning |
|---|---|---|---|
| `enabled` | `true` | | Turns the panel off without removing it |
| `edge` | `"right"` | | Where it opens; left and right swap in right-to-left languages |
| `look` | `"drawer"` | `drawer`, `overlay` | Slide out of the edge, or fade in over the screen |
| `width` | `360` | 220–720 | |
| `height` | `0` | 0–900 | `0` fits the content; taller content scrolls |
| `margin` | `0` | 0–96 | Distance from the edge; `0` attaches a drawer to it |
| `trigger` | `3` | 1–32 | Depth of the strip that opens the panel |
| `trigger_length` | `0.4` | 0.05–1 | Share of the edge that triggers (not used by corners) |
| `open_delay_ms` | `150` | 0–2000 | |
| `close_delay_ms` | `350` | 0–3000 | |
| `keep_open` | `false` | | Stay open until Esc or a click outside |
| `click_to_pin` | `true` | | A click inside keeps it open the same way |
| `gap`, `padding` | `12`, `16` | 0–48 | Spacing between and around widgets |
| `radius` | `24` | 0–48 | Corner radius, scaled by the interface style |

Esc reaches a panel once it has keyboard focus, which a click inside gives it.
Panels do not open over fullscreen windows, follow **reduce motion**, and take
over the launcher, sidebar and edge-menu hover triggers on their edge.

Presets: `volume`, `controls`, `clock`, `dashboard`, `session`, `utilities`.
`columns = 2` (1 to 3) puts cards side by side.

## Custom bar widgets (`[bar_widgets.<id>]`, `[menus.<id>]`)

A widget appears once its id is in a bar zone, next to plugin ids. A plugin
with the same id wins.

```toml
[bar_widgets.apps]
kind = "button"             # action, button or drawer
icon = "grid"
label = "Apps"
menu = "apps"
open_on_hover = true

[[menus.apps.items]]
label = "Files"
icon = "folder"
command = ["nautilus"]

[bar_widgets.sound]
kind = "drawer"
icon = "volume-high"
panel = "volume"            # an id in [hover_panels]
```

Then add `"apps"` and `"sound"` to a zone of your bar.

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | |
| `kind` | `"action"` | `action` runs `command`; `button` opens `menu`, or runs `command`; `drawer` opens and closes `panel` |
| `icon` | `"sparkles"` | A Mandara icon name or a theme icon |
| `label` | | Shown for buttons and drawers on horizontal bars |
| `command` | | Program and arguments, run without a shell |
| `open_on_hover` | `false` | Open the menu or panel when the pointer rests on it, after `[edges] dwell_ms` |

Menu rows take `label`, `icon`, `command`, `enabled`, or an `id` of a
built-in shortcut.

## To-do lists and notes storage

To-dos live in `~/.local/share/mandara/productivity.json`: `lists`
(`id`, `name`, `color` — a tone `primary` … `urgent` or `hue:<0-359>` —
optional `icon`, `show_done`) and `todos` (each with its `list`). Files from
before lists load with every task in the Inbox.

Notes are Markdown files: the notes folder (`storage_folder`) holds the
default topic's notes, every sub-folder is a topic, and
`.mandara-notes.toml` in it keeps topic order, colours, icons and the
numeric note ids commands use. Files stay the source of truth — edits made
in another editor (Obsidian, a synced Nextcloud folder) show up live, new
folders become topics, and losing the index only loses colours. A note's
file is named after its title and renamed to follow it when you finish
editing. Notes kept in `productivity.json` by older versions are written
out as files on first start and only then removed from the JSON.

## Connected plugin settings

Studio → Plugins → the plugin → Settings writes these keys under
`[plugins.settings.<id>]`. API keys belong in Studio’s masked keyring
field and must not be placed in TOML.

| Plugin | Key | Default and bounds |
| --- | --- | --- |
| `translator` | `provider` | `deepl-free`; also `deepl-pro` and `libretranslate` |
| `translator` | `server` | Empty; LibreTranslate only, including any proxy path |
| `translator` | `use_api_key` | `false` for LibreTranslate; DeepL always needs a key |
| `translator` | `target` | `EN`, resolved against the provider’s language list |
| `feeds` | `feeds` | Empty; up to 64 `[[plugins.settings.feeds.feeds]]` tables with `url` and optional `title`, `folder` and `color` (`#rrggbb`) |
| `feeds` | `subscriptions` | Older space-separated addresses; read while `feeds` is absent |
| `feeds` | `refresh_seconds` | 300; 60–3,600; feeds older than this refresh when the panel opens |
| `feeds` | `background_refresh` | `false`; refresh while the panel is closed |
| `feeds` | `background_minutes` | 60; 15–360 |
| `feeds` | `notify` | `false`; one new-articles notification at most every 30 minutes |
| `feeds` | `items_per_feed` | 50; 10–200, saved articles on top |
| `feeds` | `retention_days` | 14; 1–90 days after an article left its feed |
| `feeds` | `images` | `thumbnails`; also `off` and `all` (pictures inside articles) |
| `feeds` | `open_in` | `reader`; or `browser` |
| `feeds` | `mark_read_on_open` | `true` |
| `feeds` | `bar_style` | `badge`; also `count` and `icon` (a dot) |
| `feeds` | `card_folder` | Empty (every feed); the sidebar card's folder |
| `home-assistant` | `server` | Empty; your instance address |
| `home-assistant` | `entities` | Empty; up to 24 space-separated entity ids |
| `home-assistant` | `refresh_seconds` | 30; 5–300 |
| `phone-connect` | `refresh_seconds` | 15; 5–300 |
| `phone-connect` | `show_unpaired` | `true`; pairing still requires confirmation |

[Connected plugins](integrations.md) explains their behaviour and privacy.

### Launcher button artwork

Studio → Launcher → Looks → Button icon offers the phoenix, thirteen bundled colour
SVG alternatives, system icons and your own image. The phoenix and bundled
artwork use a larger canvas that fits the current bar height; Bar icon scale
still controls their size. Only drawn icons are decoded, at the display scale.
For example, `mandara msg config set /appearance/launcher_icon mandara:teal-hourglass`
selects the bundled hourglass without relying on an installed icon theme.

## Local command agent

`[launcher.agent]` is opt-in: `enabled = false`, `engine = "function-gemma"`
(or `"qwen"`) and `debounce_ms = 180` (100–1000 ms). Studio → AI Shell Agent
shows these controls and manages the separately downloaded model files.
See [Local shell commands](command-agent.md).

### Motion and notification gestures

[Motion](motion.md) covers presets, accessibility and the `[motion.surfaces]`
playback speeds. Notification history supports horizontal swipe dismissal in
both its panel and sidebar card. Under `[notifications]`, `history_swipe`
defaults to `true` and `history_swipe_px` defaults to `120.0` logical pixels
(bounded to 40–240). Configure both under **Studio → Notifications → History**.
A swipe sends the same dismiss action as the card's close button.

[App themes](app-themes.md) documents the opt-in `cava`, `tmux`, `zellij` and
`spicetify` switches under `[integrations]`; all default to `false`.

### Imported app themes

`integrations.app_themes` holds opt-in `enabled` catalog IDs, `sources`,
user-authored `user` templates, `custom_colors` and `run_hooks`. Its `approved`
map records the reviewed revision and destinations for catalog entries; revision,
command or destination changes require another review. All applications
start disabled; `run_hooks` controls commands for entries you explicitly enable.
Installed templates follow palette and font changes without network access.
The default `sources` are the two catalogs built into Mandara; the file
writes them in the form older versions read (`kind = "index"` and
`"manifest"` at their old upstream addresses, which Mandara reads as the
built-in catalogs and never fetches), and Studio's Template sources shows
them as `kind = "builtin"`. A source you add is an HTTPS catalog
(`kind = "index"` or `"manifest"`).
See [App themes](app-themes.md#more-apps-and-your-own-templates) for the document
format and setup controls.

Studio and the shell merge changed fields when saving. A late edit to one
widget does not restore another widget that was removed; reordering preserves
concurrent additions. Unrelated display and app preferences remain intact.
Display edits made in Studio and through commands share one Keep/Revert
transaction. Kept arrangements are remembered across shell restarts and
updates, and their separate compositor fragment does not enable management of
keybinds, input or layout.
MangoWM requires `width`, `height` and `refresh_mhz` together when saving a
resolution; scale, position and rotation can be saved independently.


### Backups (`backups`)

The opt-in plugin's Settings stores these keys under `[plugins.settings.backups]`.
Locations start empty; Mandara never selects personal folders automatically.

| Key | Meaning | Default |
| --- | --- | --- |
| `repository` | Absolute local restic repository path | empty |
| `password_file` | Path to an existing private password file owned by you (`0600`); its contents are not stored in config | empty |
| `sources` | Up to 32 absolute source-folder paths | empty list |
| `snapshot_source` | Existing Btrfs subvolume on the selected mount | empty |
| `snapshot_directory` | Existing destination folder on that mount | empty |
| `cleanup_age_days` | Minimum cache-file age, 1–3650 days; separate from Trash previews | 30 |

See [Backups and storage](backups.md) for the review, restore and maintenance
flows. [App permissions](app-permissions.md) uses Flatpak's personal override
files directly; it does not put passwords or application grants in Mandara's
TOML config.
