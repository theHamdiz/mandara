# Dock and launcher

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/dock-light.png"/><img src="screenshots/dock.png" alt="The dock: pinned apps, the Applications folder, the Downloads stack and the Trash" width="70%"/></picture>
  <br/>
  <sub><b>Dock</b>: pinned and running apps, the Applications folder, Downloads and the Trash.</sub>
</p>

<table>
<tr>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/launcher-light.webp"/><img src="screenshots/launcher.webp" alt="The launcher above the dock: a list of apps (Browser, Calculator, Calendar, Camera, Chat, Clocks, Contacts) with their descriptions, and the search field for apps, settings, commands, calculations and emoji" width="100%"/></picture><br/><sub><b>Launcher</b>, attached above the dock</sub></td>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/dock-applications-light.webp"/><img src="screenshots/dock-applications.webp" alt="The dock's Applications folder: a searchable grid of apps with category chips" width="100%"/></picture><br/><sub><b>Applications folder</b></sub></td>
<td width="33%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/dock-downloads-fan-light.webp"/><img src="screenshots/dock-downloads-fan.webp" alt="The Downloads stack fanned out: the newest files on an arc, Open Downloads · 6 more at the top" width="100%"/></picture><br/><sub><b>Downloads fan</b></sub></td>
</tr>
</table>

- **Dock** (opt-in), modelled on the macOS Dock: pinned, running and recent
  apps on a chromatic-glass strip at the bottom, left or right of each
  display, with freestanding icons (no per-icon plate), spring magnification,
  open-app dots, notification and progress badges, and launch and attention
  feedback. In Studio → Dock, pick a **Spring feel** (Crisp, Fluid, Taut or
  Off) under **Layout**, turn **Auto-squircle** on under **Appearance** to
  bake irregular theme icons into a disk-cached 128×128 tile, and choose what
  a click does (focus/cycle or minimize/restore) under **Behaviour**.
  - **Animations:** launching apps bounce, pulse or send out ripples until
    their first window appears; apps asking for attention bounce, pulse or
    wiggle; open-app dots grow in and shrink away; an icon dips when one of
    its windows minimizes; icons grow in, shrink out and slide over when
    you add, remove or reorder them; and the dock slides, fades or zooms
    in and out. Pick each style (or turn it off) in **Studio → Motion →
    Dock**; see [Motion](motion.md#dock). A **Hover** style there makes
    the icon under the pointer rise a little or gain a soft plate behind it.
  - **Border:** a line around the dock, as wide as you like, in your
    theme's accent, its neutral text color or a color of your own, and as
    see-through as you want. Off by default: **Studio → Dock → Appearance →
    Border width**.
  - **Material and grain:** the dock is *Classic glass* (the frame colour,
    a 1 px specular rim and a soft shadow) or *Liquid glass*: a translucent
    tinted body that deepens toward the bottom, a bright top edge, light
    gathered inside its edges and a soft lens across its upper half, with
    **Gloss** and **Refraction** to taste. Both are drawn by Mandara itself,
    so they look the same with or without your compositor's blur, and keep
    their shadows tight. Either can wear **grain** (*Fine*, *Film*, *Paper
    fibre* or *Speckle*, neutral or in the theme's surface colour, with its
    strength, speck size and contrast): one small tile drawn once in the
    background and painted pixel for pixel, so it stays crisp at fractional
    scales. Every edge, icon and mark lands on the device pixel grid, and
    the hover plate's corners are concentric with the glass round it.
  - **Indicators and labels:** running apps get one dot, a dot per window,
    a bar, a soft line of light (*Glow*) or nothing; separators are a
    hairline or only a gap; app names show as a pill or in the dock's own
    material, at once or after a delay you set (then they follow the
    pointer from icon to icon at once).
  - **Right-click any icon** for its windows, New Window and the app's own
    actions, **Options ▸ Keep in Dock ✓ · Open at Login ✓ · Show in
    Files**, Show All Windows, Hide and Quit / Force Quit. Hide is
    locked with an explanation when the compositor cannot minimize windows,
    including on Niri. Unpinning a
    running app keeps its icon until it quits.
  - **Add app…** (Studio → Dock → Apps, or right-click the dock) searches your
    installed apps. Drag icons to reorder, drag a running app in among
    your pinned apps to keep it, or drag one away from the dock to remove
    it with a poof. Running apps that aren't pinned can be dragged among
    themselves too; the dock keeps that order until they quit.
  - **The launcher button** is kept like a pinned app: first by default,
    drag it anywhere among your pinned apps (or `mandara msg dock move
    launcher 2`), remove it from its right-click menu or by dragging it
    away, and bring it back with **Keep the launcher in the Dock** in the
    dock's own right-click menu or **Add the launcher** in Studio → Dock →
    Apps.
    It opens the launcher and wears the bar's launcher icon. Docks from
    before 0.23 keep their button where it was (first, or after the pinned
    apps when it sat at the end).
  - **Applications folder:** a dock folder beside Downloads opens a
    Launchpad-style grid of every app (search, category chips, A–Z / Most
    used / Categories, right-click Keep in Dock / Open at Login /
    Uninstall…) and installs any app you drop on it, with a progress ring on
    the new icon.
  - **macOS stacks:** Downloads and any folder you add open as a fan of the
    newest files on an arc that pops up out of the icon as one piece, with
    *Open Downloads · N more* on top for the rest; or as a glass grid with
    keyboard navigation, type-to-filter and a right-click menu. A file
    opens in the app you picked for its type in Studio → Applications →
    Defaults (else your system's default), a folder in your file manager.
    The **Trash** takes dropped files and opens in your file manager too.
  - **The dock stays put** while a stack, menu or the Applications grid is
    open, and auto-hide resumes cleanly when you close it.
  - **Auto-hide** (off, on, or only when a window overlaps) reveals at the
    screen edge; every setting is live in Studio → Dock, and
    `mandara msg dock pin|unpin|toggle-pin|move <app>`, `dock add`,
    `dock stack add|open <folder>`, `dock applications open` and
    `dock trash` script it.
- **Launcher** (Super+Space): fuzzy search over apps, settings, every plugin
  and command, **slash commands** (`/g`, `/yt`, `/wiki`, `/gh`, `/todo`,
  `/note` and your own) and **[workflows](#launcher-workflows)**.
  **Answers** come first, on a card above the other results, in every
  launcher look and design language: Enter copies the answer, a click on one
  of the values under it copies that one.
  - **Sums:** `12*7`, `sqrt 16`, `200 * 15%`, or `=` before anything.
  - **Units:** `10 km to mi`, `72 f`, `1,5 kg`, `1 GiB in MB`: length, weight,
    temperature, volume, speed, area, data, time, energy, power, pressure and
    angles. A value on its own (`10 km`) turns into what it is usually
    compared with.
  - **Colors:** `#3a86ff`, `rgb(…)`, `hsl(…)`, `oklch(…)` and the others, each
    written as hex, `rgb`, `hsl` and `oklch` beside a swatch.
  - **Time and dates:** `time in tokyo`, `3pm london to cairo`, `days until
    25 dec`, `in 3 weeks`, `2027-03-20 + 10 days`.
  - **Money:** `25 usd to egp`, `€40 in yen`. The day's rates are fetched only
    when you ask, and kept for half a day.
  - **Numbers:** `0xff`, `0b1010`, `255 in hex`.
  - **Your system:** `fetch`, `fastfetch` or `neofetch` shows this computer
    (system, kernel, uptime, packages, shell, compositor, display, processor,
    graphics, memory and disk) and stays until you clear the search. Enter
    copies it as text. Nothing else needs to be installed for it.
  Digits and units can be written in Arabic too (`١٠ كم إلى ميل`).
  `mandara msg launcher search "10 km to mi"` returns the same answers.
  **Providers** with their own prefixes: `:` emoji (English or Arabic
  names), `@` open windows, `#` clipboard history, `*` wallpapers, `~` files,
  `&` GPUI Universe projects. Universe results show the project link, and
  Enter opens it. `mandara msg universe search <words>` returns the same
  matches with their links, and `mandara msg universe open <name|link>`
  opens one.
  **Files from skwird:** when [skwird](configuration.md#launcher-files-from-skwird),
  the file index behind skwir, is running, the `~` search (and plain
  searches, with *Files in plain searches*) adds the best matching names
  from your whole home. They arrive a moment after the launcher's own
  results and join below the selected one, which stays where it is.
  On a file or folder, Enter opens it and **Ctrl+Enter shows it in its
  folder**, selected, in the file manager that answers for your desktop
  (the `org.freedesktop.FileManager1` service, as browsers use). When none
  does, the folder opens in your file manager. With keyboard hints on
  (Beacon shows them), they show the shortcut while a file is selected.
  The empty search field shows what a query can start with as small chips, the
  same in every look: `/`, `=`, the AI Shell Agent's `!` while it is switched on
  ([Local shell commands](command-agent.md)), then each provider that is on
  with the prefix you gave it. Click one to start with it. Typed, a prefix or a
  workflow's keyword turns into a chip in front of your words; Backspace at its
  end takes it away again. They follow Studio while the launcher is open.
  Recent-file metadata, usage history, wallpaper folders, apps and icons load in the
  background, so a slow drive keeps typing and other shell commands responsive.
  Selection follows the same item when the results refresh. Catalog snapshots
  are released after the last launcher closes. `launcher search` and
  `launcher run` wait only for the data they need and stop waiting after ten
  seconds if a drive does not respond.
  **It learns your words.** What you choose for `fi` comes first the next time
  you type `fi`. Initials work (`vsc` for Visual Studio Code), a slip of the
  finger still finds the app (`fierfox`), and so does a name typed with the
  Arabic layout on, or the other way round. *Studio → Launcher → Search*
  switches the learning off or forgets it.
  It learns what you open (frecency, kept on this computer, with up to 1,024
  recent ranking entries), shows pinned
  and recent apps first (drag a pinned one onto another to give it that
  place), and lists desktop actions (*New Private Window*).
  **An app's own menu:** right-click an app, or press the **Menu** key or
  **Shift+F10** on the selected one, in every look. It has *Open*, *New
  Window* when the app already runs and *Open* would bring its window
  forward, the app's own actions (*New Private Window*, *Open Profile
  Manager*…) in your language when the app translates them, *Keep in Dock* or
  *Remove from Dock* while the dock is on, and *Pin in Launcher* or *Unpin
  from Launcher* (also Ctrl+P). ↑ and ↓, Home and End move through it and
  Enter runs an entry; Esc or a click beside it closes only the menu, and
  typing goes on with the search. Pinning leaves the launcher open.
  **Everyday words:** *Files*, *File manager* and *Folders* find skwir,
  Mandara's Files app, and *Music*, *Music player* and *Songs* find Playhead,
  its Music app, in English and in the language you use Mandara in,
  and typing a whole one of them (`files`, `file manager`, `folders`, not
  just `file`) ranks it like an app with that exact name, in every look.
  Turn it off with
  *Find apps by everyday words* in Studio → Launcher → Search
  (`mandara msg launcher synonyms off`, `[launcher] app_synonyms`); apps
  then answer only to their own names, keywords and desktop ids (skwir to
  `org.skwir.skwir`). skwir is also offered
  for folders in Studio → Applications → Defaults whenever it's installed.
  **Type in the overview** (Studio → Launcher → Behaviour, off by default): on Niri and
  Umbriel, typing while the compositor's own overview is open opens the
  launcher with what you typed. The arrow keys still move through the
  overview, Esc and Enter close it, and your compositor shortcuts keep
  working. Leaving the overview closes that launcher, and starting an app
  from it (or closing it) leaves the overview too.
  **Put it anywhere:** float it in the middle of the screen or attach it to
  the top or bottom edge at the left, middle or right. On the bar's edge it
  grows out of the bar like a panel (flares on the edge frame, a floating
  card under pills or the island), optionally out of the launcher button
  itself. Pick the spot on a screen diagram in Studio → Launcher → Placement, or run
  `mandara msg launcher placement top-left`. The launcher button in the bar
  shows Mandara's logo in colour; Studio → Launcher → Looks → Button icon swaps it
  for a bundled icon, your distribution's logo, any icon from your theme or
  your own image (`[appearance] launcher_icon`). Every app icon in the
  launcher, the dock and its Applications drawer sits on one shape, a
  squircle by default, so icons themes draw as squares, circles or free
  shapes read as one set; pick Circle, or Theme's own to keep each icon as
  drawn (Studio → Launcher → Results → App icon shape, `[appearance] app_icon_shape`).
  **Three looks, one click each** (Studio → Launcher → Looks, or
  `mandara msg launcher look classic|grid|beacon`; `launcher looks` lists
  them): **Classic** is the list drawer above (the default). **Grid** shows
  every app as a large icon with its name, in as many columns as fit, with
  All / Pinned / category chips on top; arrows move in two dimensions,
  Tab switches the category, and the tiles reflow with a spring as you
  type. It opens on All, or on your pinned apps with *First page* (Studio →
  Launcher → Results, `[launcher.look] grid_page = "pinned"`), and typing
  searches every app from either. **Beacon** is a centred glass search bar in the upper part of the
  screen, in the style of macOS Spotlight: round mode buttons beside it
  (Apps, Files, Actions, Clipboard, or Ctrl+1–4) and the results under it,
  grouped under a Top hit and headings by kind, once you type. Any look's
  settings (grid icon size, grouping, keyboard hints, the bar's width and
  height on the screen) can be changed afterwards. The launcher keeps only
  the icons it shows decoded (8 MiB at most) and frees them all when it
  closes.
- **They share the edge.** With the dock on, the bottom edge belongs to the
  dock: the launcher stops opening on hover, opens by click or keybind only,
  and floats above the dock instead of covering it.
- **Alt-Tab window switcher** with live window previews
  (`ext-image-copy-capture`), most-recently-used order and switch-on-release;
  started from a click or a script, it stays open until you choose.
  *Group by workspace* (Studio → Window Switcher, or
  `mandara msg switcher open --grouped` from a key of its own) shows one
  labelled section per workspace, in order, with the one you're on marked
  and each monitor named when there are several. MangoWM and Pinnacle list a window on
  several tags once, under its lowest; windows the compositor can't place
  (River, DriftWM, labwc and dwl don't say, nor does Jay to an ordinary program,
  nor do special workspaces) gather
  under "Other". Arrow keys and Alt+Tab still move one window at a time
  through the sections.

## Launcher workflows

A workflow is several actions in a row behind one name. Type its keyword in the
launcher, then any words it needs, and press Enter: `all lighthouse` looks the
word up on the web, in Wikipedia and on YouTube. Its name finds it too, and
`/keyword` works the same way.

Make them in **Studio → Launcher → Apps → Workflows**: a name, a
keyword and steps in order. A few ready-made ones, like the `all` above, are a
good start: add one there and it is yours. Each step is one of these:

| Step | What it does | Example |
| --- | --- | --- |
| Mandara command | what `mandara msg` can do, except `launcher workflow run`, and except `launcher run` and `hooks run` next to steps of another kind (they could start it again) | `theme mode dark` |
| Open | an app by its name or id, a file or a folder | `~/Documents` |
| Web address | opens it in your browser | `https://en.wikipedia.org/w/index.php?search={query}` |
| Read output | runs a shell line, waits for it (a minute at most) and keeps what it prints | `date +%A` |
| Start a program | starts it and goes on, without waiting to see how it ends | `steam` |
| Copy text | puts the text on the clipboard | `{result}` |
| Notification | shows the text | `{result}` |
| Pause | waits, up to ten minutes | `2s` |

Any step can hold `{query}` (what you typed after the keyword), `{clipboard}`
(what you copied) and `{result}` (what the last Mandara command or *Read output*
step answered; the other steps leave it as it was). In an address they are
encoded, and in a shell line they are quoted, so a stray character can't turn
into a command. For the same reason they can't stand where a shell works things
out itself: in a sum like `$((…))`, a `[[ … ]]` test or a here-document. A step
that fails ends the workflow, and a notification tells you which one and why. A
program from *Start a program* counts as done once it has started.

From a terminal, a shortcut or a hook:

```bash
mandara msg launcher workflow list
mandara msg launcher workflow run all lighthouse
```

The second one waits for the last step and fails when a step does, so a script
or a hook can go on from there.

In `config.toml` a workflow is a `[[launcher.skills]]` entry, each step a line
that begins with its kind (`mandara:` may be left out):

```toml
[[launcher.skills]]
name = "Room on the disk"
keyword = "disk"
icon = "disk"
steps = ["run:df -hP \"$HOME\" | awk 'NR==2 {print $4}'", "notify:{result}"]
```

The other kinds are `url:`, `open:`, `exec:`, `copy:` and `wait:`.
