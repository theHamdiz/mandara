# App themes

Open **Studio → Templates → Mandara apps** and enable the apps you want to
match Mandara's palette. Every integration starts off. Changing the shell's
theme or light/dark mode regenerates enabled theme files in the background.
Light or dark itself needs none of these switches: with
**Themes → Match the desktop** on (the default), the shell sets the desktop's
color-scheme preference (apps that follow it switch at once), the light or
dark variant of your GTK 3 theme when it is installed, and the dark-theme
switch already present in your GTK `settings.ini` files. When the desktop's
preference changes elsewhere, the shell follows. Apps with an appearance
setting of their own keep it.

All of this belongs to the **App templates** plugin, on by default. Switched
off or removed in Studio → Plugins, Mandara writes no more app themes and the
`theme export` and `theme apps …` commands are refused, except `theme apps
disable`: undoing a template always works, and with the plugin off it runs
only the undo of the template you name (with its undo command when setup
commands are allowed as the undo starts), writing no other theme. Every
applied template that is switched off is undone the same way when the shell
next starts and when you allow setup commands again, so an undo the shell
didn't finish, or one left waiting while setup commands were off, is still
done; templates still switched on are left as they are. An update already waiting when you switch it off is
dropped, and one under way stops before its next app or template (never
between one app's files); a template already being applied finishes, with
its setup command. Built-in app themes switched off (`integrations.*`)
while the plugin is off keep their files until it is back on; its first
update then takes them back. The files already
written stay, so every app keeps its current colours, and your choices are
kept for when you turn it back on.
The apps themselves are optional and installed separately; Mandara's installer
does not install or launch them.

The chevron beside each switch shows its setup information. Existing GTK,
Qt, Kvantum, KDE, terminal and editor integrations are described in
[Color science](color-science.md). Four more apps have native theme files:

| App | Generated file, relative to `$XDG_CONFIG_HOME` (normally `~/.config`) | Activate it |
|---|---|---|
| Cava | `cava/themes/mandara` | Set `theme = 'mandara'` in your config's `[color]` section; press `r` to reload that selection, then `c` for later palette changes. |
| tmux | `tmux/mandara.conf` | Add `source-file ~/.config/tmux/mandara.conf` to your tmux config, adapting the path if you use another config directory. Reload that file in tmux after a palette change. |
| Zellij | `zellij/themes/mandara.kdl` | Set `theme "mandara"` in `zellij/config.kdl`. Theme files are reloaded live. |
| Spicetify | `spicetify/Themes/Mandara/color.ini` and `user.css` | After installing and setting up Spicetify, select `current_theme Mandara` and `color_scheme Mandara` with its `config` command, then run `spicetify apply`. Use `spicetify refresh` after palette changes. |

btop needs no step of yours: Mandara also sets `color_theme` in `btop/btop.conf`
to its theme, once. Restart btop, or press Ctrl+R in it, to see it. A theme you
pick in btop later stays, and switching btop off here brings back the one you had.

Except for btop, Qt and KDE, whose settings are pointed at Mandara's theme, the
built-in switches write only generated files or one include line. They never run
Spicetify. Switching a built-in integration
off removes its unchanged generated files and restores a file it backed up.
If you edited a generated file, your changes are preserved instead. Remove
your own include or theme selection when you stop using an integration.
Firefox's export stays under Mandara's cache and leaves `~/.cache/wal` alone.

Compositor borders use **Studio → Compositor → Integration → Sync border
colors**, where the backend supports it. They use Mandara's validated generated
drop-in, keeping your own compositor settings intact.

## Desktop colors for every app

Apps that draw their own controls, such as [skwir](https://github.com/skwir-org/skwir),
can wear Mandara's palette without a theme file of their own. While the shell
runs, it writes `$XDG_RUNTIME_DIR/desktop-colors.toml` (normally
`/run/user/<uid>/desktop-colors.toml`) in the open
[desktop-colors format](https://github.com/skwir-org/skwir/blob/main/docs/desktop-colors.md),
version 1. This is on by default: **Studio → Templates → Mandara apps →
Desktop colors**, `theme.desktop_colors` in the config, or
`mandara msg theme desktop-colors on|off|toggle`.

- **What it holds.** `version = 1`, `name = "Mandara"` and one table for the
  look in use, `[dark]` or `[light]`: `background`, `chrome`, `sidebar`,
  `text`, `text_muted`, `border`, `accent`, `accent_text`, `selection` and
  `selection_text` (a chosen row, drawn as Studio draws one), `error`,
  `warning`, `success`, and `terminal`, the 16 ANSI colors Mandara's terminal
  themes use. Colors are opaque `#rrggbb`.
- **Readable text.** Text on `background`, `accent_text` on `accent` and
  `selection_text` on `selection` reach 4.5:1. Every built-in theme already
  does, in both looks; with your own theme, wallpaper colors or the tuning
  sliders, Mandara moves the text's lightness as little as needed in this
  file only.
- **When it changes.** The shell writes the file when it starts, once its
  theme is ready (a wallpaper's colors are read first, and until then a file
  from the last session stays as it is), and again when its palette settles
  after a change: a theme, light or dark, the
  wallpaper's colors, the tuning sliders. It writes the whole file to a
  temporary file in the same folder and renames it into place, so apps never
  read half of it. Each time the shell starts it writes the file afresh,
  and after that it writes nothing while the colors are unchanged. While
  Mandara runs, a write or removal that fails (a full disk) is tried again
  for about a minute, then with the next change. Once it stops, retries
  end: on quit a failed removal is tried once more after a moment, and
  `mandara` makes one last attempt after its shell has stopped. The file belongs to the desktop, as
  the format says, so Mandara replaces one another desktop left in the
  same session; it only ever removes its own. Light
  or dark stays in step with the desktop's color-scheme preference through
  **Themes → Match the desktop**.
- **When it goes.** Switching it off removes the file, and apps go back to
  their own colors. So does stopping Mandara: `mandara msg quit`, logging
  out or `systemctl --user stop mandara.service`, since `mandara` tidies up after the shell
  it runs (a second `mandara`, refused while one already runs, leaves the
  running shell's file alone). A `mandara run` you started yourself and
  then killed leaves the file until the runtime folder is cleared at
  logout. So does stopping Mandara with a signal before you have logged in
  again after updating to this version, since the `mandara` that was
  already running predates the tidy-up. With `XDG_RUNTIME_DIR` unset, nothing is written. Only the shell writes the file; Mandara removes
  only a file that still starts with its own `version` and `name` lines, and
  leaves a symbolic link or anything but a plain file at that path alone.
  When `mandara` tidies up, it removes only the file its shell left: one
  written after the shell stopped, by Mandara or by another desktop, stays.

## GTK apps, including Celluloid and Rufin

The **GTK** switch covers Celluloid and Rufin. In Rufin, choose **System** for
both its theme and accent; an explicit Rufin theme or accent remains its own
choice. Mandara keeps its generated stylesheet beside `gtk.css` in each GTK
config folder. For Flatpak installs of these two apps, it also updates their
existing `~/.var/app/<app-id>/config/gtk-4.0` folders. Open a newly installed
app once before applying colours. No sandbox permissions need changing and
the stylesheet does not depend on Mandara's cache. Existing personal CSS,
imports and symlinks are preserved; switching GTK integration off restores
owned changes. Imported GTK 4 extensions use these same destinations.
Restart an app if it does not reload GTK styles itself.

## Helium and other Chromium browsers

Search **Helium** in **Studio → Templates** and review the **Chromium based**
package. The shared template also covers Chrome, Chromium and Brave. It sets
`BrowserThemeColor`; the browser derives its own theme from that colour, and
web pages keep their own styling.

Read the package's Instructions before enabling it. Its native Linux policy is
machine-wide and affects all profiles sharing the browser's policy directory.
First-time setup requires reviewed administrator approval through polkit;
prepared policy files receive later palette updates without elevation. Helium
uses the shared `/etc/chromium/policies/managed` location. Reload policies or
restart the browser if it does not pick up a change. Mandara neither installs
a browser nor changes an app's theme merely because it appears in the catalog.

## More apps and your own templates

**Studio → Templates** opens on the catalog so you can search available
templates directly. The community and official template catalogs ship inside
Mandara, compressed: opening the catalog, reviewing a template and installing
it make no network request and work offline. Every Mandara release carries the
newest snapshot of both catalogs, so updating Mandara brings new and improved
templates. **Review** opens a centered popup that unpacks just that app and
lists the files and commands it uses. Read the list, then use the card's switch
to apply your palette. **Update template** installs the revision this version
of Mandara carries; when it differs from the one you approved, the review asks
again.
An id you add to `enabled` in the config file by hand still needs that
review. Until then nothing is installed. Mandara's log says so once and the
Templates page shows it, with the command that starts the review:
`mandara msg theme apps enable <id>`. It lists the template's files and
commands; run it again with the token it returns to approve them.
Approved revisions keep working offline. Changing a theme, a Look or light/dark mode uses installed files and works
offline. Templates use Mandara's palette, so they work with built-in themes,
wallpaper colours and your own themes without a separate theme for each app.

The catalog is searched as a whole and shown without pagination. Clickable
category chips narrow it to one kind of app; search and category combine.
Each card keeps the template's name, source, category and Update action
together, and every card is the same height: a name or app list too long
for it ends in an ellipsis. Only the cards on screen are drawn, and leaving the
page lets go of the catalog. Tab walks through the cards, scrolling each into
view, and a focused card keeps its focus while the page scrolls away. A card's switch enables or retires the template immediately; **Review**
is there when you want to inspect the files first. Catalog entries already
present in **Your templates** are hidden here. The page tabs (the same
underlined bar as Themes, Desktop and Login & Lock) move between **Mandara
apps**, the catalog, **Your templates** and **Template sources**, so editing a
document never hides below the cards. Apps and their helper programs remain separate
installations. The installer offers Bash for imported scripts; app-specific
helpers are listed in each package’s instructions. **Template sources** lists
the catalogs in TOML: the two built-in ones (`kind = "builtin"`,
`index_url = "builtin:community"` or `"builtin:official"`) and any HTTPS catalog
you add, which is fetched when the catalog opens; save with Ctrl+Enter. In
the config file itself the built-in catalogs keep the form older versions
wrote (their old upstream addresses), so a config saved by this version still
loads in an older one with your catalogs, enabled templates and approvals;
Mandara reads exactly that form as the built-in catalog and never fetches it.
A config from an older version that still has those defaults therefore reads
the built-in catalogs, keeping the templates you enabled, which go on working
as installed. A catalog you pinned to another commit or gave any address of
its own keeps downloading from there. Nothing is approved for you: updating
one from the built-in catalog asks for a fresh review, because its files now
come from the snapshot. Nothing in a catalog is downloaded or enabled merely
by starting the shell.

The snapshot, with the commit it was taken from and the licence notices, is in
[`crates/mandara-services/data/app-templates`](../crates/mandara-services/data/app-templates/SOURCES.toml):
the official templates are MIT licensed (the licence ships beside them), and
the community templates come unchanged from their public repository (minus
screenshots and preview images no template uses). `cargo xtask templates sync`
refreshes it. Every shell release takes a fresh snapshot in its release commit
(the snapshot alone never starts a release), leaves out a template that can't
be bundled (a file too large, too many files, a manifest Mandara refuses) with
a warning, along with its entry in the official list, and keeps the committed
snapshot when GitHub can't be reached or the catalog can't be built. A preview
image too large to bundle that no template uses is simply left out. The
snapshot is read back with Mandara's own template reader and decompressor
before it is kept (`--check` reads the committed one the same way), so every
template the catalog lists installs.

**Run template setup commands** controls the selected templates' setup and
reload commands. Read each app's instructions before enabling its template.
Switch commands off to render files without running imported setup steps. They
run in the background with a deadline and bounded output; failures appear on
this page and in `theme apps status`. Managed file writes preserve symlinks,
back up existing files and undo only changes still owned by the template.
A template with nothing changed is left alone: its commands run again when its
files, its commands or the theme change, after an earlier step of the same
package (lower `index`) ran, and once each time the shell starts. **Apply** on
this page and `theme export` run every template again.
External setup commands follow the imported package's own undo instructions.
If commands are switched off before a template is disabled, its cleanup stays
pending and is retried when you allow commands again. Built-in integrations and
custom templates share an ownership record, so a whole-file template cannot
replace a file that contains managed imports.

Imported KDE schemes merge their colour keys into `kdeglobals`, preserving
unrelated settings. The browser integration can install an owned native-messaging
host on Linux, deliver the palette to the browser extension, and manage its
optional CSS across profiles. Font-size edits preserve unrelated CSS; excessive nesting is reported before a write. An existing host from another installation is
preserved. If that host requires the shared `~/.cache/wal/colors.json` palette,
it appears in the review with a warning: other Pywal apps will read those
colours too. The shared file is never replaced without that approval. In a
user-authored browser template, choose this output explicitly if you want to
share it with an existing host.
When you turn the template off, Mandara restores its files and
notifies connected extensions that its palette is unavailable. Use the browser
extension’s **Disable theme** control to reset its active browser colours;
its native messaging protocol does not provide a remote reset command.
Browser extensions and apps are never installed automatically.

Compositor templates use native validation and reversible changes. MangoWM,
Niri, Hyprland, Umbriel, Sway and scroll read generated colour includes. Jay and
DriftWM receive edits to their colour keys; labwc uses `themerc-override`.
Mandara backs up existing files, preserves unrelated settings and symlinks, and
restores only the values it still owns when you disable the template. Imported
scripts never replace a compositor's primary config. DriftWM's older catalog
keys are mapped to its current decoration settings. Jay follows its existing
reload policy; if automatic reloading is off, reload its TOML config to see the
new colours.
If you edit or retarget the config file while its native check runs, Mandara
keeps your edit and asks you to apply the theme again.

### Author a template

Open **Your templates** for a TOML editor, or import a local document:

```bash
mandara msg theme apps import ~/Themes/apps.toml
```

Importing adds entries without enabling new ones. Reusing an existing template
ID or custom-colour name is rejected so an import cannot replace your settings.
In Studio, edit your document and save with Ctrl+Enter:

<!-- {% raw %} -->
```toml
[templates.example]
enabled = true
output_path = '~/.config/example/colors.css'
content = '''
:root {
    --background: {{ colors.surface.default.hex }};
    --accent: {{ colors.primary.default.hex }};
}
'''
```
<!-- {% endraw %} -->

Use `input_path` instead of `content` for a template file; relative paths resolve
beside the imported document. `output_path` also accepts an array. Paths support
`~`, `$HOME` and the XDG directories. `input_path_modes` can select separate
`dark` and `light` files, and `requires_path` skips clients not installed yet.

The renderer exposes `colors.<role>.default`, `.dark` and `.light`, Material
colour roles, Mandara's semantic and terminal colours, tonal `palettes`, `mode`,
`image`, `config_dir`, `config_file` and `config.shell.font_family`. Formats
include `hex`, `hex_stripped`, `rgb`, `rgb_csv`, `rgba`, `hsl` and `hsla`.
Filters support channel changes, alpha, hue rotation, contrast and colour
blending. Conditions and loops use `<* ... *>` blocks.
Loops expose `loop.index` starting at zero, plus `loop.first` and `loop.last`.

Documents can declare `[config.custom_colors]`, including different light/dark
sources and optional harmonisation. Advanced entries support `index` ordering,
`compare_to` and `colors_to_compare`, GTK extensions, dynamic input/output paths,
and `pre_hook`, `post_hook` and `undo_hook`. Post hooks run with bounded
concurrency; `hook_async = false` waits for earlier hooks before running.
Commands require the setup-command
switch. Input and output sizes, render work and command runtimes are bounded;
invalid templates report an error without silently falling back to another
colour or replacing unrelated configuration.

Useful commands:

```bash
mandara msg theme apps catalog          # the catalogs; add refresh to fetch added sources again
mandara msg theme apps enable community:rofi  # install and review; does not activate
# Set APPROVAL_TOKEN to the token returned by the review after reading its file and command list.
mandara msg theme apps enable community:rofi "$APPROVAL_TOKEN"
mandara msg theme apps disable community:rofi
mandara msg theme apps status
mandara msg theme export                # files, skipped entries and errors as JSON
```

Format references: [Cava](https://github.com/karlstav/cava#configuration),
[tmux](https://man.openbsd.org/tmux#STYLES),
[Zellij](https://zellij.dev/documentation/themes.html), and
[Spicetify](https://github.com/spicetify/cli/blob/main/Themes/SpicetifyDefault/color.ini).

The review names the selected package. Focus its file list with Tab, then use
the arrow keys, Page Up/Down or Home/End. Escape closes the review.

Native compositor theme edits keep the 20 newest timestamped recovery copies
per file. The original backup used by managed-file undo is kept separately.

Owned files and import lines record their recovery information before they change. Interrupted apply or undo resumes at the next sync. Read or save failures keep that information for another try; recovered files, backups and removals are synchronized before the record is cleared. Failed record deletions also retry their directory sync. Restored originals keep their file identity, including symlinks.

Conflicts preserve personal edits, and import updates refuse to claim an existing personal line. A missing original backup is reported for repair. If a compositor check and its rollback both fail, the error keeps the original diagnostic and points to the pre-edit backup when one exists.

Browser CSS requests recheck the active integration after waiting for the theme worker, so a queued request cannot re-enable styling after it has been switched off. Catalog and review controls follow the interface’s reading direction.

The approval review also lists native actions, including applying a KDE color scheme and notifying running apps. These actions are separate from optional setup commands. All catalog entry controls, paging and review actions can be reached with the keyboard.
