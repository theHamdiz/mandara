# Plugins

Everything in Mandara is a plugin: every bar item, panel and sidebar card.
Studio keeps the two kinds apart: **Mandara plugins** are first-party,
bundled and updated with the shell; **third-party plugins** come from the
marketplace, your own folders or your distribution, and run sandboxed.

Studio → Plugins is a store: **Discover** opens on a featured hero over the
plugins' cover art and curated shelves (Essentials, For your desk,
Productivity, Media & capture, System tools, New & updated, Community
picks), with one search and filter chips; every card has a one-click
**Get / On** button. Each plugin has a product page with its art, what it
may access, its settings and where it fits. **Installed**, **Updates**,
**Community** (the GitHub marketplace) and **Develop** (the authoring
handbook) sit beside it.

Home Assistant and Phone Connect keep their data cached while enabled; Feeds
keeps only unread counts and loads its history while its panel is open.
Reddit keeps posts and comments only while its panel is open and for a
minute and a half after it closes; its pictures go as soon as it closes.
Switching one off clears its snapshots, and a late refresh cannot restore them.
Article read history stays on disk. An explicit home or device action already
running can finish; disabling the plugin prevents a follow-up refresh.

<table>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-marketplace-light.webp"/><img src="screenshots/studio-marketplace.webp" alt="Plugins → Discover: the categories and a featured plugin with its painted cover" width="100%"/></picture><br/><sub><b>Discover</b>: the categories and the featured plugins</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-plugin-detail-light.webp"/><img src="screenshots/studio-plugin-detail.webp" alt="The Desktop clocks product page: its icon, info strip, painted cover, more like this and what it does" width="100%"/></picture><br/><sub><b>Product page</b>: art, more like this, permissions and settings</sub></td>
</tr>
</table>

The 111 first-party plugins (57 of them ship switched off, marked *opt-in*):

| Plugin | What it does |
|---|---|
| **Session** | Power and session menu |
| **Launcher** | Application launcher (Super+Space) |
| **Workspaces** | Tags / workspaces with their apps |
| **Taskbar** | Pinned and running apps in the bar, sharing pins with the dock; click to launch, focus or minimize, or middle-click for a new window. Its settings pick a tray of the dock's classic or liquid glass (with grain), the running mark, how the focused app stands out, app names, one button per app or per window, window counts and coral for apps asking for attention, and whether resting the pointer on an app or right-clicking it shows **previews of its windows**, to switch to one or close it *(opt-in)* |
| **Active window** | Focused window title |
| **Clock** | Time, date and calendar, with events of your own |
| **Keyboard layout** | The active keyboard layout; click to switch, right-click to pick one |
| **Language** | Switch the interface language instantly |
| **Media** | MPRIS now playing and controls |
| **Prayer times** | Islamic daily prayer times and countdown *(opt-in)* |
| **Jannah** | A gentle daily reminder of Jannah: verses of the Qur'an and hadith from Sahih al-Bukhari and Sahih Muslim, their meaning in your language, and one good step for today, in the bar, the sidebar or on the desktop *(opt-in)* |
| **Qur'an** | Read the whole Qur'an with its meaning in your language and listen to it recited ayah by ayah, keep your place, your bookmarks and your khatm; the text downloads only once you turn it on *(opt-in)* |
| **Hadith** | A library of the hadith collections (Bukhari and Muslim, and the Sunan when you want them) with grades, a hadith of the day, search and bookmarks; collections download only once you turn it on *(opt-in)* |
| **Resources** | CPU, memory and disk usage |
| **Mini stats** | CPU, memory, network, temperature and battery as compact numbers in the bar *(opt-in)* |
| **Bar visualizer** | Live audio spectrum on the bar *(opt-in)* |
| **Performance** | Studio → Performance: the shell's live CPU, memory and video memory, Studio's own usage, and frame-time and memory diagnostics while the page is open. Switched off or removed (even with the page open), the page stops sampling and polling at once, drops the history it kept (all but the newest reading, which Home's Shell status keeps showing, and any still on their way, even if you switch it straight back on) and offers the plugin; Restart shell and Quit Mandara stay below the offer, `diagnostics …` keeps answering for bug reports, and Home's Shell status keeps its own sample (switched off while Home shows, Home keeps its CPU trend, but Performance switched back on graphs nothing older than the newest reading, nor one still on its way). It saves nothing, so switching it off loses nothing |
| **Process hunter** | Find running processes by name or PID and end them | *(opt-in)*
| **Backups** | Encrypted backup snapshots, native Btrfs snapshots and reviewed storage cleanup ([guide](backups.md)) *(opt-in)* |
| **Profiles & backups** | A bar item that opens a menu of your saved profiles and shows the name of the one you picked, plus Studio → Profiles & Backups: recent changes with Undo, saved profiles, export and import, page resets and the support report, plus `profile list\|save\|apply\|delete`. Switched off or removed, `profile …` is refused, Studio keeps no history of changes and lets go of the copies it held, and the page offers the plugin. Saved profiles stay on disk, “Reset a page” stays below the offer, and `config export\|import\|reset` always work |
| **App permissions** | Inspect Flatpak access and edit personal sandbox grants with backups and Undo ([guide](app-permissions.md)) *(opt-in)* |
| **Drives** | Mounted filesystems and removable drives: mount, unlock and safely remove | *(opt-in)*
| **Containers** | Docker and Podman containers: status, live usage, logs and controls | *(opt-in)*
| **Services** | systemd units: failed alerts, start, stop, enable and journal | *(opt-in)*
| **Power** | Power profiles, battery health and charge history |
| **Maintenance** | Studio → Maintenance: health checks with safe repairs, optional downloads (OCR and depth models, the Qur'an text), cache size and clearing, and backups to restore. Switched off or removed, no new check or storage scan starts (one already running finishes its remaining checks and its cache scan in the background, and Studio throws the results away), Studio drops the last results at once (even if you never reopen the page, and even if the plugin is switched off and straight back on from the terminal) and the page offers the plugin; “Back up now” and “Factory reset” stay below the offer, with the result of the last job (where a backup went, or why it failed), and downloaded models, data and backups stay on disk for the plugins that use them. A repair, download, removal or cache clean-up still running finishes its current step, then stops (a Hadith library download is handed to the Hadith plugin as it starts, and goes on in its panel): a file being written is written whole first (a download's half-done part is thrown away), and nothing after that step runs and no check runs, though a step that finished still tells the plugin using its files (a removed Qur'an download leaves the Qur'an panel too). A backup, restore or factory reset always finishes |
| **Updates** | Pending package updates from pacman, the AUR, APT, DNF, Zypper and Flatpak | *(opt-in)*
| **Network** | Wi-Fi and wired connectivity, with a switch per saved VPN |
| **Bluetooth** | Bluetooth devices |
| **Audio** | Output/input selection, volume and microphone |
| **Equalizer** | A ten-band equalizer for everything you hear, run by PipeWire: built-in and your own presets, a preset per output, a response curve and automatic clipping protection ([details](#equalizer)) *(opt-in)* |
| **Quick settings** | Toggles for the sidebar, and an optional brightness chip for the bar |
| **Screenshot** | Region, window and screen capture with drawing tools (pen, highlighter, arrows, shapes, numbered steps, blur), and screen recording (GPU Screen Recorder, wf-recorder or the built-in AV1 encoder) with pause, sound and recent recordings |
| **Clipboard** | Clipboard history sorted by kind, with collections |
| **Main menu** | Right-click empty bar space |
| **Notifications** | Notification center with history and do-not-disturb |
| **Privacy** | Shows when apps use your microphone, camera or screen | *(opt-in)*
| **Privacy center** | Studio → Privacy: Offline mode, what the privacy indicators watch and the apps they never report, and the privacy monitor itself (it watches only while the Privacy plugin above is on too). Switched off or removed, the microphone and camera aren't watched, nor the screen unless Presentation mode is set to follow screen sharing (it keeps watching the screen for itself, so sharing still shows its notice) or Notifications → *Watch for screen sharing* is switched on (off until you turn it on; it keeps watching the screen too, quietly, so do not disturb still starts while an app shares it; *While sharing the screen* alone starts no watch), and the page says which of them still watches and offers the plugin. Screen sharing counts only on the desktop portal's own word (and a session's own creator closing it), so other apps can't fake or end a share, and only shares that start while the watching runs are seen. Studio warns when the running shell is older than Privacy center (its switch wouldn't stop the watching there) and offers to restart it; Offline mode keeps its saved value, so switching it off never lets Mandara go back online |
| **To-do** | Tasks grouped into lists, for the sidebar and bar | *(opt-in)*
| **Notes** | Markdown notes in topics, saved as .md files | *(opt-in)*
| **Pomodoro** | Focus timer with breaks and session tracking | *(opt-in)*
| **Sudoku** | The number puzzle at four levels, with notes, highlights, hints, undo and a timer, in the bar and on the desktop *(opt-in)* |
| **2048** | Slide and merge tiles to 2048 on a 3 × 3 to 6 × 6 board, with smooth tiles, best scores and undo, in the bar and on the desktop *(opt-in)* |
| **Picture puzzle** | A jigsaw of an online photo of a subject you like, any picture you choose, your wallpaper or the one that ships with it, in 12 to 300 pieces that snap together, in the bar and on the desktop *(opt-in)* |
| **Number slide** | Slide numbered tiles into order round one gap, on boards from 3 × 3 to 8 × 8, with a best time and move count for every size, in the bar and on the desktop *(opt-in)* |
| **Minesweeper** | Clear the field at three levels or a size of your own: the first click always opens an area, and fields that never need a guess are one switch away, in the bar and on the desktop *(opt-in)* |
| **Date, time & location** | Studio → Date, Time & Location → Clock: the system time zone and network time (with a fix when they disagree with your location), the clock and date formats, and `time`, `time zone`, `time zones`, `time auto`. The clock is essential, so switching it off or removing it changes nothing you see: the formats and time zone keep applying and the clock still redraws when the system time changes. The system clock card is released the moment it goes off, the format rows wait behind the plugin's offer and the time commands are refused; the 24-hour clock, week start, location, weather and calendar events stay on the page, and the bar clock's *Show seconds* (also on the Bar page) and *Date in the bar* stay with the Clock plugin. The format rows waiting are *Leading zero*, the bar and lock screen time and date formats, *Date language*, *Week numbers*, *Weekend*, *Hijri dates in the clock panel* and *Eastern Arabic numerals in the clock panel*; the desktop clocks' *Digits* and *Calendar* stay. The Clock plugin's settings list the bar clock's and its calendar's among them (all but the lock screen formats) while Date, time & location is on. Switched off or removed, its own settings offer it back instead of an empty list. Its details list its access: the system time zone and network time through systemd-timedated (each change asks for your password) and, while Weather is on, a time zone lookup for your location at open-meteo.com |
| **Weather** | Animated current conditions, hourly and 5-day forecast |
| **Typography** | Studio → Typography: interface, display, Arabic and monospace fonts, size and weight, System font sync, and the **font library** (Typography → Font library): it browses Google Fonts, Noto and any index you add, and installs families or your own font files into `~/.local/share/fonts/mandara/library`. Switching the plugin off hides the library and stops its downloads, a running `mandara msg fonts install` too; the fonts you installed stay installed and in use. Fonts are essential, so switching it off or removing it changes nothing you see: the shell keeps drawing with the fonts already chosen and the page shows them under the plugin's offer. Automatic font sync pushes nothing more, and a sync already waiting or under way stops before its next group of targets (Fontconfig with browsers and Flatpak apps, then GTK, Qt and KDE): a group it has started finishes, every Flatpak app's drop-in included, and what it already wrote stays; a restore of fonts it set, for sync switched off or a target deselected, runs to its end once it has started and otherwise waits for the next one; `mandara msg fonts sync` still syncs on demand). The settings wait behind the offer, but the page still offers to authorize a Fontconfig folder owned by root, which `fonts sync` sends you there for. If that folder holds a drop-in at Mandara's file name that Mandara didn't write, the page keeps it and asks you to move or rename it instead of offering to authorize |
| **Motion** | Studio → Motion: animation presets with a live preview, choreography and per-surface speeds, plus `motion presets` / `motion preset`. Motion is essential, so switching it off or removing it changes nothing you see: every spring and speed already chosen keeps applying. The presets, their preview and the tuning rows wait behind the plugin's offer and the preset commands are refused; Follow system preference, Motion intensity, Reduce motion, the dock's animations and the window animation style and speed always stay reachable |
| **App templates** | Studio → Templates: Mandara's own app themes (GTK, Qt, terminals, editors…), the template catalog, your own templates and their sources, plus `theme export` and `theme apps …`. Switched off or removed, Mandara writes no more app themes and template setup commands don't run: an update already waiting or under way stops before its next app or template (one already being applied, with its setup command, finishes). The files already written stay, so apps keep their current colours and nothing is restored or deleted. The page offers the plugin and the commands are refused, except `theme apps disable`, which still undoes the template you name (only that one, and writes nothing else, by your latest settings; a template switched back on meanwhile is left applied and reported as not undone). Every applied template that is switched off is also undone when the shell next starts and when setup commands are allowed again, with its undo command when they are |
| **Wallpaper** | Wallpaper picker and desktop background |
| **Wallpaper depth** | Draws the wallpaper's subject over the desktop clock and widgets: hand-tuned, or with a small depth model downloaded on demand *(core)* |
| **Wallhaven** | Search and download wallpapers from wallhaven.cc right in the wallpaper picker *(opt-in)* |
| **Wallpaper generator** | Procedural wallpapers and seamless AV1 video loops at any size up to 8K: thirteen styles, every variable adjustable, on a schedule if you want *(opt-in)* |
| **System tray** | Status icons and menus of background apps |
| **World clock** | Cities around the world with daylight and a meeting planner | *(opt-in)*
| **Network speed** | Live upload and download rates, public IP and a speed test | *(opt-in)*
| **Color picker** | Pick colors from the screen, with formats, tonal ramps and contrast | *(opt-in)*
| **Authenticator** | Two-factor codes (TOTP / HOTP) stored in your keyring | *(opt-in)*
| **Soundscapes** | Ambient sea, rain, wind, café, fire and noise — synthesized live | *(opt-in)*
| **Radio** | Internet radio: curated stations by genre, your own stations and favourites, with live now-playing *(opt-in)* |
| **Dock** | A macOS-style dock: pinned, running and recent apps, stacks and the Trash, with magnification and auto-hide *(opt-in)* |
| **App installer** | Install apps by dropping AppImages, Flatpaks, archives or packages on the dock or Studio | *(opt-in)*
| **Screen time** | How long you spend in each app, per day, with limits *(opt-in)* |
| **Window switcher** | Alt+Tab between your windows with live previews, optionally grouped by workspace (`switcher open --grouped` opens that view on its own), and Studio → Window Switcher. Switched off or removed, an open switcher closes, its kept previews are dropped and `switcher …` is refused, so Alt+Tab opens nothing; your Alt+Tab binding and switcher settings stay as they are, and `window …` commands keep working. Screen time shares the page and is unaffected |
| **Cursor themes** | Install, preview and apply cursor themes, live, with size and hiding options *(opt-in)* |
| **Icon themes** | Install, preview and apply icon themes, live, from a curated gallery or your own files *(opt-in)* |
| **Boot look** | Restyle the boot menu (GRUB, Limine, rEFInd) and the boot splash (Plymouth) with popular themes or your own SVG or picture: a plan first, your approval, backups, the tools' own checkers and one-step restore ([Boot look](boot-look.md)) *(opt-in)* |
| **Sound themes** | Install, preview and apply desktop sound themes for Mandara's own sounds and your apps *(opt-in)* |
| **Shortcuts cheatsheet** | Every keyboard shortcut, Mandara's and your compositor's, in one searchable sheet (`mandara msg keybinds toggle`). On Aqueous, labwc, COSMIC and DriftWM it lists those that run Mandara; KWin's can't be read, so the sheet points to System Settings *(opt-in)* |
| **Keyboard shortcuts** | Studio → Keyboard Shortcuts: Mandara's own shortcuts (press the keys to set one; chords your compositor already uses are flagged) and the Compositor tab that edits your compositor's native shortcuts with a backup and undo. Not the cheatsheet above. Shortcuts must keep working, so switching it off or removing it never touches a binding: Mandara's stay in its compositor drop-in and your compositor's stay in its config (River's live mappings stay applied; its `init` is never changed). Only the editing stops: the page offers the plugin and the shortcut scan, conflict lists and any unsaved edit are released at once (the undo of a saved edit is kept). A **Save** or **Undo** in the Compositor tab still waiting to write when it goes off, from Studio or the terminal (even off and straight back on), stops and writes nothing of its own; one already writing is published completely or rolled back and keeps its undo. If a file can't be put back, the transaction record is kept and the next save or undo puts it back first, even one the switch-off stops, and the error (with the backup) still reaches you as a notification. A save that applied but couldn't remove that record reports the error and offers no undo |
| **On-screen displays** | The brief pill for volume, brightness, the keyboard layout, lock keys and more, plus Studio → On-screen displays and `osd`. Switched off or removed, no pill shows, and the shell stops listening for changes and ends its lock-key watcher. `osd …` still answers (`"shown": false`; `osd kinds` lists every kind as off), so a script, hook or workflow with a pill step carries on; external plugins get the same answer. Battery alerts set to show only as a pill arrive as notifications instead. Volume and brightness keys and the `brightness` and `volume` commands work as before |
| **Displays** | Studio → Displays: arrange your screens, with a keep-or-revert countdown, saved profiles that apply when the same monitors connect, and external monitor brightness, plus `display`. Switched off or removed, nothing moves: your screens keep their arrangement and the compositor drop-in stays as written. The shell stops watching for connected monitors and no profile applies by itself (nor does one while a change is being tested, on or off). A change still being tested counts down, and can be kept or undone in Studio or with `display confirm` and `display revert`; `display list` and `display unpersist` work too. Where each part of the shell shows, the brightness keys, the *External brightness* and *Software dimming* settings (on the page and in search) and the night light stay |
| **Input devices** | Studio → Input, with a Keyboard, a Mouse and a Touchpad tab: layouts and their bar labels, key repeat, Num Lock and how the pointer behaves, plus `input layouts`. Switched off or removed, your devices behave exactly as before, with the settings still in Mandara's drop-in; the page offers the plugin and lets go of the layout catalog. The cursor's card stays |
| **Default apps & startup** | Studio → Applications → Defaults and Startup: which app opens each kind of file and link, and what starts at login, plus `apps defaults`, `apps default set` and `apps autostart`. Switched off or removed, your default apps and startup entries stay as they are and still start at login; Studio stops reading them. Installed apps and the terminal, file manager and browser Mandara opens stay |
| **Automations** | Studio → Power & Idle → Hooks: run your own commands when something happens (lock, sleep, wallpaper, Wi-Fi, battery and more) or after app themes are written, plus `hooks`. Switched off or removed, no new hook runs and the shell stops listening for their events. Of a hook already running, the current step finishes within its time limit and the remaining steps of its skill are dropped. Your hooks stay saved for when you switch it back on. Idle commands, locking and Offline mode aren't hooks and carry on |
| **Users** | Studio → Users: the people who use this computer, with their accounts, photos, passwords and automatic login. Switched off or removed, no account changes; the page offers the plugin, and Studio forgets the accounts it read and closes its connection to AccountsService |
| **Task progress** | A bar ring that scripts, long builds and AI agents report progress to (`mandara msg progress set build 40%`) *(opt-in)* |
| **Eye breaks** | Gentle 20-20-20 reminders that count only active time and wait while a fullscreen app has focus *(opt-in)* |
| **Presentation mode** | One switch for talks and screen sharing: do not disturb, keep awake and hidden desktop widgets, all put back afterwards *(opt-in)* |
| **Translator** | Translate text with DeepL or your own LibreTranslate server; text is sent only when you ask *(opt-in)* |
| **Phone Connect** | Paired KDE Connect devices: battery, ring, ping and explicitly send clipboard text *(opt-in)* |
| **Feeds** | A reader for RSS, Atom and JSON feeds: one timeline, folders, saved articles, search, a clean reader view, starter feeds and OPML, and a sidebar card with your newest unread articles *(opt-in)* |
| **Stash** | Floating shelves you drop anything onto (files, folders, pictures, text, links, any data) and drag back out into any app; summoned by shaking the pointer, an edge catcher, the bar item, a keybind or `mandara msg stash new`; kept across restarts *(opt-in)* |
| **Reddit** | Browse your communities, posts and comment threads in a panel (cards, compact or grid) and a sidebar card: limited mode on Reddit's public feeds out of the box, full mode with your own installed-app client id; NSFW hidden and spoilers covered by default *(opt-in)* |
| **Home Assistant** | Your real home states and favourites, with controls for lights, switches, fans, scenes, scripts and buttons *(opt-in)* |
| **Share to phone** | Clipboard text, a screenshot or a file, served once on your network behind a QR code *(opt-in)* |
| **Tailscale** | Your tailnet: this device, peers, direct or relayed paths, exit nodes, connect and disconnect *(opt-in)* |
| **Uptime monitor** | Watches your sites and services (HTTP or TCP) and tells you when one goes down *(opt-in)* |
| **Local AI** | Streaming chat with local servers and AnythingLLM workspaces, plus Ollama memory and model controls ([setup](local-ai.md)) *(opt-in)* |
| **GPUI Universe** | Apps and libraries built with GPUI, from the awesome-gpui list: Studio's GPUI Universe page, the launcher's Universe search and `universe search\|open`. Switched off, Mandara downloads nothing from the list |
| **Compositor** | Window rules, window looks and input settings written to Mandara's own drop-in for MangoWM, Niri, Hyprland, Umbriel, Sway and scroll, plus tiling layouts for MangoWM and Hyprland and column settings for Niri (River gets borders, rules, input settings and keys as commands, but not tiling layouts), the Config doctor and Studio → Compositor. Switched off, Mandara stops syncing its drop-in automatically and stops checking your config; workspaces, windows, the overview and keyboard shortcuts continue working, and native bindings edited in the Compositor tab of Keyboard Shortcuts are still saved to your compositor's config (on River, applied to the running River), and such a save can also update a drop-in Mandara already wrote |
| **Listening ports** | Which apps listen on which ports, who can reach them, open in the browser or end them *(opt-in)* |
| **Git repositories** | Your local repositories: branch, uncommitted changes and unpushed commits, with a terminal a click away *(opt-in)* |
| **CI status** | GitHub Actions runs of your repositories, with a notification when a run finishes *(opt-in)* |
| **Crash reports** | Apps that crashed this week (systemd-coredump), with the report and a debugger a click away *(opt-in)* |
| **Desktop clocks** | Hero clocks on the desktop: analog and cookie dials, stacked cards, dot matrix, digit boxes, a slanted HUD, your own text lines, orbits, day and year progress, and the depth clock |
| **System monitor** | Live readings on the desktop as a column with graphs, ring or wavy gauges, segmented meters, tall bars or thermal arcs |
| **Desktop decorations** | Text and shapes on the desktop: lines of type, vertical poems, discs, stripes, waves and frames |
| **Desktop visualizers** | Audio visualizers on the desktop (bars, a mirrored strip, a wave, a ring or an LED meter), even behind the wallpaper's subject |
| **Now playing card** | Album art, progress and synced lyrics on the desktop while music plays, plus a turning record, a pocket player, a shaped or halftone cover, a side pill and lyrics |
| **Calendar card** | This month on the desktop, with your events, plus a painted month, a week strip, what's coming up and a date tile |
| **Desktop weather** | The weather and the days ahead on the desktop, a sentence about the sky, a disc and an hourly curve |
| **Desktop world clock** | The time in other cities on the desktop |
| **Countdown** | Days until (or since) a date, on the desktop |
| **Desktop productivity** | Your to-dos, a sticky note, the focus timer, a quote and notebook tabs on the desktop; tick tasks and run the timer right there |
| **Desktop sky** | The sun's arc from sunrise to sunset, tonight's moon and a globe lit where the sun is now |
| **Desktop shortcuts and you** | A profile card, launch tiles for apps, folders and links, quick toggles, volume and brightness sliders and your theme's palette |
| **Desktop fun** | A cat, a dog, a rabbit or a fox, soap bubbles, a photo frame and stickers on the desktop |
| **Desktop info** | A machine card, screen time, the next prayer, a search field, an "at a glance" line, your GitHub year, exchange rates, AI usage and your Steam games (the online ones fetch only once you switch that on) |

See [Connected plugins](integrations.md) for setup, API keys and privacy.

The desktop widget plugins draw nothing until you place one of their
widgets (Studio → Desktop → Widgets, or right-click the desktop → Add
widget); switching one off hides its widgets until you switch it back on.
Each has its own logo and a painted store cover; screenshots of the
widgets themselves are in [Your desktop](desktop.md#desktop-widgets).

**Sidebar cards** come from Quick settings, Weather, Notifications, Media,
Audio, Resources, To-do, Notes, Pomodoro, Prayer times, Jannah, the Qur'an,
Hadith, Radio, Feeds, Reddit, Sudoku, 2048, Picture puzzle, Number slide and
Minesweeper (and any third-party plugin).
Every one of them is in Studio → Bars → Sidebars → **Widget sidebar** →
*Tabs and widgets* → *Add a widget* (choose *Widget sidebar* for an edge first),
under *Add to sidebar* on its page in Studio → Plugins, and in
`mandara msg sidebar tab widget add <tab> <id>`. Placing a card switches its
plugin on; switching a plugin off hides its card, which stays on its tab
and comes back when you switch the plugin on again. Switching a plugin on
by itself doesn't add its card to a tab, so you choose where it goes.

Community plugins can control the shell itself: volume, displays, Wi-Fi,
bars, looks, power and everything else `mandara msg` can do. Each part of the
shell is its own permission, off until you switch it on under *Studio → Plugins
→ the plugin → Permissions*, and you can switch it off again at any time.
Before a plugin turns off or restarts the computer, installs or removes
software, runs a program, opens files or goes to a web address it picked,
Mandara shows you the exact command and asks. Smaller changes, such as deleting
a note or closing a window, need only a click in the plugin. Passwords,
permissions, other plugins and Mandara's settings file are never open to them
([how plugin authors use it](../PLUGINS.md#controlling-the-shell)).

Every Mandara plugin can be **switched off**, which stops everything it
runs (bar item, sidebar card, launcher entries and any background polling),
or **removed**: taken out of the bar and sidebar and parked under
*Studio → Plugins → Removed Mandara plugins* until you restore it to where it
was (`mandara msg plugins disable|enable|remove|restore <id>`). The
launcher, session menu, main menu and wallpaper depth are core and stay on
(the depth effect itself has its own switch in Studio → Wallpaper).

Mandara is **composable, not minimal**: a fresh install turns on a calm,
complete desktop (workspaces, active window, clock, keyboard layout and
language, network, Bluetooth, audio, tray, notifications, power, resources,
quick settings, media, weather, wallpaper, screenshot and clipboard, plus
the core launcher, session and main menus) and everything else ships
switched off: the dock, mini stats, screen time, prayer times, the wallpaper
generator, Wallhaven, cursor themes, icon themes, Boot look, containers, services, drives, updates,
the process hunter, the authenticator, soundscapes, the radio, world clock, network
speed, the color picker, Pomodoro, notes, to-do, privacy, the app
installer, the shortcuts cheatsheet, task progress, eye breaks,
presentation mode, share to phone, Tailscale, the uptime monitor, local
AI, listening ports, Git repositories, CI status, crash reports, Reddit, Stash, Sudoku, 2048, Picture puzzle, Number slide, Minesweeper, Jannah, the Qur'an and Hadith.
Turn any of them on in Studio → Plugins or with
`mandara msg plugins enable <id>`. **Upgrading from 0.1 changes nothing you
had:** a config written before these defaults keeps every plugin it had on
(the upgrade writes them into `[plugins] enabled`), Wallhaven stays on if it
was, and cursor themes stay on if you had picked a cursor.

## Live bar chips

Some bar items can be a small live chip instead of a button that only
opens a panel. Pick the look under *In the bar* in the plugin's settings
(Studio → Plugins → the plugin → Settings), or with
`mandara msg bar display <plugin> <look>`. A click still opens the panel,
and every plugin keeps its classic look until you pick another one.

| Plugin | Looks | Chip options |
|---|---|---|
| Resources | `rings` (the classic two rings with percentages), `icon`, `numbers` (CPU and RAM labels with their percentages), `sparkline` (a small live graph beside each percentage), `chart` (one inline area chart of the last 30 samples, CPU filled and memory as a line, with both figures) | *Readings*: CPU, memory or both; *Chip refresh every*: 0.5–10 s (1 s) |
| Notifications | `icon` (the classic bell and badge), `latest` (the bell, the latest notification's app and summary, and the count: unread ones in the accent, otherwise how many are kept) | *Text width* |
| Network | `icon` (classic), `name` (the network's name), `signal` (Wi-Fi signal bars and strength), `both` (name and strength) | *Text width* |
| Bluetooth | `icon` (the classic icon and count), `name` (the connected device, or how many are connected), `battery` (its name and battery ring) | *Text width* |

Chips are content only: the bar's own capsules, tiles and shapes go under
them, so they fit every bar style, in light and dark. Figures use tabular
numerals in fixed-width slots, so nothing shifts as values change; graphs
and figures read left to right in right-to-left languages too, while the
chip's parts follow the reading direction like the bar itself. A bar on a
side edge has no room for text, so it keeps each plugin's classic look there.

They cost nothing while hidden. The Notifications, Network and Bluetooth
chips redraw only when their service reports a change. The Resources
chips reuse the shell's CPU and memory sampler: while a Numbers or
Sparkline chip is drawn on a bar that shows, the sampler runs at the
chip's own refresh; when the bar slides away or the chip goes, it falls
back to the panel's *Refresh every* within a few samples. The Icon look
doesn't redraw on samples at all. Media, Audio and Power already show
their track, volume and charge beside the icon (`bar_title`, `bar_level`,
`bar_percent`).

## Icon themes

An opt-in gallery of the fifty most popular open-source icon themes
(Studio → Themes → Icons, `mandara studio themes/icons`, or
`mandara msg plugins enable icon-themes`). While it is off the tab shows
what it would do and one button to switch it on, and Mandara changes no
icon setting of your other apps. Its own icons are
[Colloid](install.md#icons-colloid) unless you chose another set.

- **The catalog** ranks themes by their GitHub stars and lists only those
  that install by copying ready-made folders out of one pinned archive
  from the project's own repository: Papirus, WhiteSur, La Capitaine, Tela,
  Flat Remix, Paper, Candy, Colloid, MoreWaita, Arc, Kora, Qogir, Gruvbox
  Plus, Numix, Zafiro, Obsidian, Pop, Mint-Y and more, each with its
  author, licence (all allow redistribution), style and light / dark
  variants. Nothing is bundled: a theme downloads when you pick it, over
  HTTPS, with a size cap, progress and Cancel, and is kept only when its
  SHA-256 matches the one pinned in Mandara.
- **Installing** unpacks only the folders the variant needs (with pure-Rust
  readers that refuse absolute paths, `..`, devices and links leaving the
  theme, and cap the size and file count), checks each `index.theme` (a
  name, icon folders that exist and hold icons, `Inherits=` naming themes),
  removes executable bits, scripts and repository files, and moves the
  theme into `~/.local/share/icons`. A variant that links into a sibling
  (`Papirus-Dark` into `Papirus`) brings it along. Install scripts that come
  with a theme are never run. `gtk-update-icon-cache` runs when it is
  installed.
- **Your own icon sets**: install from an archive or a folder you pick, or
  from an `https://` link. There is no known checksum for those, so a link
  is marked *unverified* and Studio asks before downloading it.
- **Applying** sets Mandara's own icons (launcher, dock, tray) and the
  desktop's: `gsettings` (`org.gnome.desktop.interface icon-theme`), GTK 3
  and 4 `settings.ini`, `kdeglobals` and qt5ct / qt6ct when you use them,
  one key at a time. *Follow your desktop* puts back exactly what was
  there, unless you changed it since.
- **Removing** deletes only what Mandara installed (recorded in
  `~/.local/share/mandara/icon-themes.json`); themes from packages or your
  own folders are listed under *Also installed* and stay.

`mandara msg icons list|install|apply|remove|import` scripts all of it.

## Stash: floating shelves

**Stash** (opt-in: Studio → Plugins, or `mandara msg plugins enable stash`)
gives you shelves: small glass cards that float above your windows, wherever
you summon them, and hold whatever you drop on them until you drag it out
again. Use one to carry a file between two folders, to gather pictures and
links for a message, or to park a snippet of text while you switch apps.

A shake or drag reaching an edge opens just the drop zone, without a shelf
frame or title bar. Once something lands, the shelf's controls appear.
Shelves opened from the bar, tray, a shortcut or `stash new` keep their usual
controls, including when empty.

- **Anything goes in.** Files and folders are kept by reference (the shelf
  holds where they are, not a copy). A picture dragged from a browser is
  saved into the stash; if a page offers only the picture's link, the shelf
  keeps the link and its menu's *Fetch the picture* downloads it on your
  click (HTTPS only, at most 32 MiB). Text keeps its formatting as HTML
  beside it, links keep their titles, and any other data is kept with its
  type. Switch on *Copy dropped picture files* to copy pictures dropped as
  files too.
- **Everything comes back out.** Drag a tile (or a selection, or the count
  badge for the whole shelf) into any app: files go as files, pictures as
  pictures and files, text as text and HTML, links as links. A tile's menu
  opens, shows in its folder, copies, previews (*Quick look*, also Space or
  holding the pointer still on a tile) and removes. Items stay on the shelf
  after a drag unless you switch on *Move items out* in its menu.
- **Shelves stay until you close them.** Drag one by its top edge anywhere,
  to any display; it settles against an edge it lands near. Resize it from
  its corner, switch between a grid, a list and a fanned stack, minimize it
  to the bar item and/or the tray, and close it (closing one that holds
  items asks first; *Empty & close* deletes what it kept). Shelves and their
  items come back after a restart, and a closed shelf can be reopened with
  `mandara msg stash restore` until the cache limit clears it.

- **It's one shelf with Files.** skwir, Mandara's Files app, has a shelf too,
  and from the version that shares it the two hold the same files: drop a file
  on either, or take it off, and it is so on both, and a file you rename or
  move in Files stays on the shelf under its new name. *Open in Files* in the
  shelf's menu shows them there. What isn't a file (text, links, pictures the
  stash keeps itself) stays on Mandara's shelf alone, and Files' *Share the
  shelf with the desktop* setting keeps the two apart. Other file managers can
  do the same: [The shelf on the bus](#the-shelf-on-the-bus).

**Summoning a shelf.** Wayland shows an app the pointer only while it is
over that app's own surfaces, and Mandara never reads your keyboard, mouse or
touchpad behind its back, so:

- **Shake** the pointer quickly from side to side while dragging or holding a
  mouse button over the desktop, the bar, the dock, a panel, the sidebar or a
  shelf: a shelf opens under it. Bare pointer motion or shaking over another
  app's window does nothing. Sensitivity (or off) is in the plugin's settings.
- **Edge catchers** (off by default) are thin strips along the screen edges
  you choose: a drag that reaches one springs a shelf open there, and the
  drop lands in it (if the drag goes elsewhere, the empty shelf goes
  away). A strip also takes clicks, so it is only allowed on an edge that
  nothing else uses: Studio names what does (the bar, the sidebar's
  open-on-hover edge, the launcher or power-menu edge, a regular sidebar, the
  dock) and offers to switch it off or move it first, and later turning on
  something that wants an edge with a catcher asks which one keeps it.
  Catchers leave a gap at hot corners and between displays, and step aside
  for fullscreen windows.
- **The bar item** (click or right-click: show or hide the shelf; drop on it:
  into the shelf), the tray, a keybind (Studio → Keyboard shortcuts → *New
  shelf*), and `mandara msg stash new`.

This works the same on every supported compositor, as it uses only layer
surfaces and the standard drag and drop.

**Commands:** `stash` (state, including each edge catcher and what blocks
it), `stash new [x y [output]]`, `stash list`, `stash show|hide [id|last|all]`,
`stash close [id|last|all] [--empty]`, `stash clear`, `stash restore [id]` and
`stash add [shelf] <path|https://…|text:…>…`.

**Memory.** Nothing runs while Stash is off, and nothing polls while it is
on: the shake detector reads pointer events Mandara already gets. Tile
pictures are decoded off the UI thread at the size they are drawn and kept
in a small cache that a minimized or closed shelf gives back. Files the
stash keeps live in `~/.cache/mandara/stash/`; the shelves themselves in
`~/.local/state/mandara/stash.json`. The cache limit (1 GiB by default)
removes what closed shelves kept, oldest first; it never removes items of
open shelves without asking.

### The shelf on the bus

While Stash is on, Mandara serves the files on its open shelves on the session
bus, so that a file manager's own shelf can be the same one. The name and the
interface are `sh.mandara.Shelf1`, the object `/sh/mandara/Shelf1`; nothing is
there while Stash is off. Another desktop may serve the same interface.

| Method | In | Out |
| --- | --- | --- |
| `List` | | `t` revision, `b` cut short, `a(tba{sv}a(tsba{sv}))` shelves |
| `Add` | `t` shelf, `as` URIs | `t` revision, `a(stt)` files: what became of each, its shelf and its item |
| `Remove` | `at` items | `t` revision |
| `Moved` | `a(ss)` files: the URI each had, and has | `t` revision, `as` files: what became of each |
| signal `Changed` | | `t` revision |

- `List` gives every open shelf, oldest first: its id, whether it is
  minimized, what else there is to say of it, and its files as id, `file://`
  URI, whether it is a folder, and what else there is to say. Nothing else is
  said yet: both dictionaries are empty, and a reader passes over the names it
  doesn't know. Anything on a shelf that isn't a file isn't listed.
- A list holds 5,000 files at most. Where the shelves have more, since the user
  can drop more, it is cut short and says so (`true`): a file that isn't in such
  a list may still be on a shelf, so don't take it for one taken off.
- `Add` and `Moved` answer for each file, in the order they were named. One that
  can't be done never keeps the others from it:

  | Answer | From | What became of the file |
  | --- | --- | --- |
  | `added` | `Add` | It is on that shelf now, as that item. |
  | `held` | `Add` | It was on that shelf already, as that item. |
  | `full` | `Add` | Left out: shelves share 5,000 files at most. |
  | `moved` | `Moved` | Its items are at its new place. |
  | `unheld` | `Moved` | No shelf has it where it was. |
  | `missing` | both | Nothing is there: left out, or left where it was. |
  | `unreachable` | both | Its drive didn't answer. Nothing was done, then or later; ask again after a while. |
  | `invalid` | both | Not the `file://` URI of a file on this computer. |

  Take an answer you don't know for one that wasn't done. Where a file is on no
  shelf, `Add` says shelf `0` and item `0`.
- `Add` keeps files by reference, also pictures while *Copy dropped picture
  files* is on. Shelf `0` is the newest open one, left minimized if it is; where
  none is open, one opens at the side of the screen once there is a file for it.
- `Remove` takes items off by id, whatever shelf they're on, and ignores ids
  that aren't there. It looks at no file, so it works while a drive doesn't
  answer. The files themselves are never touched.
- `Moved` puts each item of a moved file at its new place, all at once, closed
  shelves included. For a folder that moved, name the items inside it one by
  one. Files that take each other's names go together: where one of them stays,
  the one that takes its name stays too, with the same answer. Name each file
  once; said to be somewhere else too, the second is `invalid`.
- A call takes at most 500 files to add and 5,000 to remove or move
  (`LimitsExceeded` past that). A URI is absolute, of this computer, without `.`
  or `..`, never `/` itself, and 12 KiB long at most. A shelf that isn't open
  fails the whole call (`InvalidArgs`).
- Calls are done in the order they come, each before the next begins, `List`
  among them: a list shows everything asked before it, and nothing asked before
  it happens after it. Where an answer was lost, ask for the list before telling
  anything again: a second `Moved` could follow another file that has the old
  name by now.
- Files are looked at for a second each and three seconds in all. One that takes
  longer is `unreachable`, and until its drive answers so is every other file on
  it, at once; files elsewhere are done as ever. `List` and `Remove` wait only
  for the calls before them. The rest of Mandara doesn't wait at all.
- The same `Add` or `Moved` again, while the first still waits and nothing else
  was to change since, is that one. Up to 16 calls wait; more are refused
  (`LimitsExceeded`).
- `Changed` comes once for changes made close together. Revisions grow as long
  as one program owns the name, and mean nothing across two. Item ids are never
  given to another item.

A program that follows the shelf shouldn't answer a change with a change:
compare what `List` says with what it said last, and send only what differs
because of your own user. It shouldn't name files the shelf would show where
they shouldn't be seen, like those on an encrypted drive: the shelf keeps their
names once the drive is locked.

## Games

Five opt-in games: Sudoku, 2048, Picture puzzle, Number slide and
Minesweeper (Studio → Plugins, `mandara msg plugins enable sudoku` / `2048` /
`picture-puzzle` / `number-slide` / `minesweeper`, or type a game's name,
*games* or *puzzle* in the launcher and pick **Turn on**). Each has a bar item with a drop-down panel (put it
in a bar group from its page in Studio → Plugins), a playable sidebar card
(Studio → Bars → Sidebars, or `mandara msg sidebar tab widget add Overview
sudoku`) and a desktop widget (Studio → Desktop → Widgets → Add, or
right-click the desktop → Add widget) that you play right on the desktop:
click the board to give it the keyboard, click a window or the desktop to
give it back, and Escape lets go too. One game is shared by the panel, the
sidebar card and the widget, on every display.

- **Sudoku** deals a puzzle with exactly one solution at Easy, Medium,
  Hard or Expert. Levels follow the techniques a puzzle needs: Easy needs
  only singles, Medium also pointing and claiming, Hard pairs and triples,
  Expert more than that. The same seed always deals the same puzzle
  (`mandara msg sudoku new hard 42`). Arrows move, 1–9 write, Shift+digit
  or **N** switches to pencil marks, Backspace erases, **H** gives a hint,
  Ctrl+Z / Ctrl+Y undo and redo, Ctrl+N shows the levels; the mouse and touch work with the number
  pad and tools under the board. The timer counts only while the panel is
  open, or while you play on the widget or the sidebar card (it stops after
  a minute and a half without a key or click there, or when the widget lets
  go of the keyboard). Settings: level, highlights (row,
  column and box; the same digit), conflicts, the mistake counter, timer,
  hints, clearing notes automatically, the accent colour and the time in
  the bar.
- **2048** slides with the arrows or WASD, a mouse drag or a finger swipe;
  U or Ctrl+Z takes back one move. Tiles glide and pop on the shell's
  springs only while they move (they jump with reduced motion or
  Animations off). Reach 2048 to win, then keep going or start again.
  Settings: board size (3–6, used for the next game), animations, undo,
  the accent colour and the score in the bar.
- **Picture puzzle** cuts any picture into interlocking pieces: PNG, JPEG,
  WebP, GIF (its first frame) or BMP. It starts with an online photo;
  **New game** offers the *Same picture* cut anew, *Another photo*, an
  *Online photo* of a subject you pick, *Choose a picture*, *My wallpaper*
  and the *Built-in picture*, with about 12, 24, 48, 96, 150 or 300
  pieces, dealt upright or turned. Drag pieces out of the tray; they snap
  to their neighbours and into place, and joined pieces move together. A
  single piece can go back into the tray, and the tray scrolls with the
  wheel, a finger or its arrows. *Edges* keeps only edge pieces in the
  tray, *Guide* shows the finished picture faintly, and holding *Peek*
  shows it whole. In a turned puzzle, click a piece or right-click it to
  turn it. Keys: Tab picks a piece, Enter puts it on the table, arrows move
  it (Shift: a little), R turns it, Backspace returns it, E, G and P are
  the three buttons, I tells whose photo it is, U or Ctrl+Z takes a move back and N starts a new one.
  Solved, the picture shows whole, its seams a hairline.
  **Online photos** come from [Wikimedia Commons](https://commons.wikimedia.org):
  random *featured pictures* of animals, birds, flowers, food, buildings,
  landscapes, vehicles or outer space, or a surprise. Click ⓘ *Photo* under
  the game's name, in the panel or on a card, for the photo's title, author and
  licence, and a button that opens its page. Commons is contacted only when a
  puzzle you open or start needs a photo: when you open the game's panel
  before there is any puzzle, pick an online photo, or run a command that asks
  for one. It never is at login, in the background, for a saved puzzle, or
  because a card or a floating panel comes into sight; those wait with the
  choices. It gets only the subject you chose; like any website, Wikimedia
  also sees your network address, and the name and version of Mandara.
  Offline, or when no photo can be had, your puzzle stays as it is (the first
  one shows the built-in picture), and a line says so. *Picture of a new
  puzzle* (an online photo, the built-in picture, your wallpaper, or one you
  choose) and *Subject of online photos* in the settings change what comes
  next; a picture you chose in the game stays until you pick another.
  **Mandara keeps a smaller private copy of a picture you choose, or of an
  online photo,** in
  `~/.local/share/mandara/games/`, so the puzzle survives when the file
  moves or is deleted; the copy goes once another puzzle has taken its
  place. A large picture, up to about 50 megapixels, is made smaller by a
  short-lived process with limits of its own, so the shell never holds it
  whole; one that takes more than that is refused as too large. The pieces
  share one texture, cut at the size they are drawn, and it is freed when
  the last view closes. Settings: picture, subject, pieces, turned pieces,
  the faint picture, animations, undo, timer, the accent colour and the
  progress in the bar.
- **Number slide** is the sliding number puzzle. Click a tile in line with
  the gap to move it and every tile between at once; the arrows, WASD, a
  drag or a swipe slide one tile, and Shift with an arrow slides the whole
  line. Every board can be solved. U or Ctrl+Z takes back a move and N
  starts a new game. Best times and move counts are kept for each size.
  Settings: board size (3–8, used for the next game), marking tiles in
  place, animations, undo, timer, the accent colour and the time in the
  bar.
- **Minesweeper** has the classic Beginner (9 × 9, 10 mines), Intermediate
  (16 × 16, 40) and Expert (30 × 16, 99) fields and a Custom one (up to
  30 × 24). The first click never hits a mine and always opens an area.
  Click opens a cell, right click flags it (again: a question mark), and
  clicking a number with all its flags set (or a middle click on it) opens
  the cells around it. On a
  touch screen, press and hold to flag, or switch on *Flag mode*. Arrows
  move, Enter or Space opens, F flags, M switches *Flag mode*, U takes back
  a mine and N starts a new game. *Never needs a guess* looks for
  fields you can clear by thinking alone, in the background; on very dense
  fields it may give up and deal an ordinary one (`minesweeper status` tells).
  *Undo after a mine* takes a fatal click back, and that time no longer
  counts as a record. Settings: level, the custom field, no guessing, question
  marks, opening around a number, taking back, timer, the accent colour
  and the time in the bar.

Wherever a game offers choices (a level, a size, a picture, going on after a
win), the arrows, WASD or Tab walk along them, Enter or Space takes the one with
the ring. Escape or N puts the ones for a new game away again.

In the sidebar every game has a row under its board: **Enlarge** opens the
large board (it stands out when the cells of a big field get small in a
narrow sidebar) and **Settings** opens that game's page in Studio. *Style in
the sidebar* there (`sidebar_style`) draws the card solid, as glass or
without a card, and *Buttons in the sidebar* (`sidebar_buttons`) hides the row.

All of them keep the game in progress (with Sudoku's notes and undo history),
your best times, scores and statistics in
`~/.local/state/mandara/games/`, written a moment after you play, never on
every move. A file that can't be read is moved aside as `*.corrupt` and
the game starts fresh. Nothing runs while no game is on screen; the
widgets use the cards' small surfaces and draw only when something
changes. `mandara msg sudoku status|new|select|digit|note|erase|hint|undo|redo`,
`mandara msg 2048 status|new|move|undo|continue`,
`mandara msg picture-puzzle status|new|online|open|wallpaper|built-in|move|turn|tray|undo`,
`mandara msg number-slide status|new|move|tap|undo` and
`mandara msg minesweeper status|new|open|flag|chord|undo|flag-mode` play them
from a script or a key; the first one loads the game and then runs.

## Jannah, Qur'an, Hadith and Prayer times

These four opt-in plugins share these things (the last two are for Jannah, the Qur'an and Hadith):

- **Their own language.** Each has a *Language* setting in Studio →
  Plugins (`language`: *Follow Mandara*, or one of Mandara's twenty-one
  languages; `mandara msg <jannah|quran|hadith|prayer> language ar`). Its
  panel, bar item, sidebar card and desktop widgets, the meanings and
  prayer names it shows, and its reading direction (Arabic reads right to
  left) follow it, while the rest of the shell keeps its own. A meaning
  missing in that language downloads the way it always does (the Qur'an's
  translation, a hadith collection's meaning); what was downloaded for
  another language stays.
- **A peek.** *Previous* / *Next* under today's item shows another one
  without marking anything: the coming days' Jannah steps (only today's
  step can be marked done), the Qur'an's ayah of the day and the ayahs
  after your place (your place and khatm don't move), Hadith's coming
  hadith (nothing is marked read), and Prayer times' other days. *Back to
  today* returns; a peek is forgotten when the shell restarts. From the
  command line: `jannah step peek`, `quran peek`, `hadith peek`,
  `prayer peek`.
- **A fresh Jannah reminder every time you open it.** Each time the
  Jannah panel or the sidebar opens, it shows a verse or hadith picked at
  random from the ones you chose (Studio → Plugins → Jannah → *Reminders
  from*); a panel and a sidebar card open together show the same one.
  *Next* on the reminder shows another fresh one, and *Previous* goes back
  through the ones you saw (`jannah next`, `jannah prev`; `jannah peek`
  looks at another without changing it, `jannah peek -1` at the one
  before). The reminder shows its own number among the ones it is drawn
  from, such as *#104 of 230*: the same verse or hadith always has the
  same number (`jannah today` reports it as `number` and `of`). The
  desktop widgets keep theirs for the day (or the hour, with *New
  reminder*). Today's step stays one step a day.
- **Nothing you just read comes straight back.** *Next* never shows the
  item you were on. A fresh Jannah reminder is never one of the last 16
  you saw (a third of the items for a very small choice; two items simply
  alternate, one stays), and Jannah remembers them in
  `~/.local/state/mandara/jannah-recent.json`, so a restart doesn't bring
  them back either. Its desktop widgets, which skip items too long for
  them, avoid those too. Hadith's rotation walks every hadith once per
  round in a shuffled order, and a new round never starts with any of the
  previous round's last eight. The Jannah and Hadith readers stop at
  either end of a list instead of wrapping round.
- **A verse or hadith is always whole.** Wherever you read one, all of it
  is in one place from its first word to its last: the panel, the reader,
  the sidebar card, a step's evidence. A long one scrolls right there. Its
  reference stays in sight while you scroll, a soft fade shows there is
  more, and *End of the hadith* (or *verse*, or *surah*) closes it. The
  buttons under it say where they go: *Previous hadith*, *Next hadith*,
  *Next verse*. The wheel moves the text first; at its end it moves the
  panel or sidebar around it. Lists show one line of each, ending in an
  ellipsis, and open the whole of it.
- **The narrators, when you want them.** A hadith opens with the one who
  tells it: "From Abu Hurayra: the Messenger of Allah ﷺ said". Only the chain
  of narrators before that is set aside, and never a mention of the Prophet ﷺ.
  Where the chain isn't shown, a quiet line says so (on the cards, the desktop
  widgets, reminders, copied text and copied images too), and *Show the chain
  of narrators* or a click opens the full text. If Mandara can't tell who tells
  it, or several do and only one would show, it shows everything. The same goes
  for a text where someone later says "I" ("I asked Nafi'") and it may be
  another narrator than the one shown. Every hadith
  of al-Bukhari and Muslim went through a check of this; the other collections
  always show the whole text.
- **On the desktop too.** A widget shows the whole text when it fits. A
  longer one scrolls in place under the wheel or your finger, with a slim
  mark for where you are and its own *End of the hadith*, and a click opens it
  in its reader (`desktop widgets press <id> read:<jannah|quran|hadith>:<ref>`
  does the same). However large you set the text or the widget, it stays on the
  screen, clear of the bar and the dock: fewer rows show at once, two at the least, and past that the whole
  widget gets smaller.

**Jannah's reminders.** Studio → Plugins → Jannah → *Reminders* sends a
quiet notification with a fresh verse or hadith:

- *Each morning*: one, from 7 in the morning until noon.
- *Spread through the day*: as many as you like, evenly apart from the first
  time to the last. A last time earlier than the first runs past midnight,
  and the same time twice means the whole day. More than fit between the two
  times come one a minute from the first to the last, and Studio and the
  command say so.
- *At exact times*: one row for each time, as many as you like. **Add time**
  adds one, its arrows change the hour and the minute by one, and the cross
  removes it. Hold an arrow to go faster. With Shift, the minute arrows move a
  quarter of an hour; the hour arrows always move an hour. A time another row
  already has is passed over: the minute goes on to the next free minute, the
  hour to the next hour that is free at the same minute. With no times listed,
  Studio says that no reminder comes. In the config file, times may also be
  written `٠٨:٠٠، ١٣:٣٠` or `08：00、13：30`; one that can't be read is named in
  Studio and the others still work.

Each one follows your sources, your language and Do not disturb. The
notification shows the whole text; a very long one ends in an ellipsis with
the button *Read it all*. A click on it opens that very verse or hadith in
full. After sleep or a late
start at most one missed reminder is sent, and a restart never repeats one. A
time the clocks skip in spring comes right after the change, and one that
happens twice in autumn comes once. From the command line: `jannah reminders`
lists them with the next one due, `jannah reminders count 5 08:00 22:00`,
`jannah reminders add 13:30`, `jannah reminders remove 13:30`, `jannah
reminders morning` and `jannah reminders off`.

**Copy a complete card.** In Qur’an, Hadith and Jannah, the **Image** button
beside text copy puts the current entry on the clipboard as a PNG, using its
colours, ornaments and configured fonts. It includes every word, the reference,
and any meaning or chain currently shown, even when you have to scroll to read
it in the panel. Text copy remains a separate action. The success message
appears only after the clipboard accepts the image; oversized entries report an
error instead of being cropped. Closing the panel cancels unfinished preparation.

The same action is available as `quran copy-image 2:255`,
`hadith copy-image bukhari 1` and `jannah copy-image 89:30`. These explicit
references export the entry using the plugin’s reading settings; the Qur’an
command includes its meaning in Study mode. No screenshot or other desktop
content is copied.
**Qur'an recitation.** Studio → Plugins → Qur'an → *Reciter* includes
Yasser Al-Dossary, Abdulrashid Sufi and Abdul Basit Abdul Samad. All three
recordings use Hafs from Asim, matching the reader's text. Yasser is the
default; a saved Alafasy or Al-Ajamy choice falls back to Yasser without
rewriting your settings. The other available choices stay as you selected
them.

Yasser's and Abdul Basit's ayahs come from
[EveryAyah](https://everyayah.com/recitations_ayat.html), using its 128 kbit/s
Yasser and 192 kbit/s Abdul Basit Murattal recordings.
Sufi uses [MP3Quran's Hafs recording and official ayah timings](https://www.mp3quran.net/eng/timing-api):
the whole surah downloads before its first ayah plays, with progress in
the panel. A long surah takes more disk space and time to download than
one ayah. Pause or stop cancels an unfinished download; completed files
stay available offline. Chapters decode one packet at a time, and moving
to the next ayah reuses the open chapter. Offline playback needs both the
recording and its timing table. *Remove* removes the text, meanings
and cached recitations as before.

**The adhan.** Prayer times can play the call to prayer at each of the
five prayers (Studio → Plugins → Prayer times → *Adhan at prayer times*,
off by default). Nothing ships with Mandara: turning it on downloads the
recording once into `~/.local/share/mandara/prayer/adhan/` (about 1.8 MB,
with progress and *Try again*); turning it off keeps it, and *Remove*
(`mandara msg prayer adhan remove`) deletes it. It plays on its own stream
at the system volume, once per prayer and only on time (a prayer missed
while the computer slept is never played late), stays silent during do
not disturb and presentation mode, and stops from its notification, the
panel or `mandara msg prayer adhan stop`. The recording is
["Beautiful adhan"](https://commons.wikimedia.org/wiki/File:Beautiful_adhan.ogg)
by Adam-synagda, released into the public domain (CC0 1.0) on Wikimedia
Commons, fetched as Commons' MP3 rendering; the same recording plays at
Fajr.

## Equalizer

The **Equalizer** plugin (opt-in) shapes everything you hear with ten bands
(31 Hz to 16 kHz, ±12 dB) and a preamp. It needs only PipeWire: no separate
effects app.

- **Presets.** Flat, Bass boost, Vocal, Night (softer lows and highs for
  late listening), Treble boost, Loudness, Rock and Laptop speakers are built
  in.
  Moving a band on one of them makes it *Custom*; save that as a preset of
  yours, then rename, delete, import or export it. An output can have its
  own preset (headphones and speakers rarely want the same curve), so
  switching outputs switches the curve.
- **The panel.** On / off, the presets, the response curve of the curve you
  hear, ten upright band sliders and the preamp. *Automatic preamp* (on by
  default) lowers the level by the curve's highest point, so a boost never clips;
  switch it off to set the preamp yourself. Right-click the bar icon to
  turn the equalizer on or off.
- **Studio → Audio & Media → Devices** holds the same switches, the
  per-output presets and your presets (save, rename, delete, import and
  export). The launcher finds it by name or by words like *bass* and *eq*,
  and offers to switch the plugin on when it's off.
- **How it runs.** While it's on, Mandara starts a small `pipewire -c`
  process with PipeWire's filter-chain module and its built-in biquad
  filters (a low shelf, eight peaking bands and a high shelf, plus the
  preamp). It adds an output named *Mandara Equalizer* that plays to your
  real output, and makes it the default; the volume keys still change the
  real output. Turning the equalizer off, or quitting the shell, gives the
  default back, waits a moment for your apps' sound to follow it (so
  players keep playing), then stops that process. The process can't outlive the shell
  (it gets SIGTERM when the shell goes), and a leftover from a crash is
  cleaned up at the next start. Its config lives in
  `$XDG_RUNTIME_DIR/mandara/`; nothing is written to `~/.config/pipewire`.
- **Live changes.** Presets and bands apply at once (`pw-cli set-param`),
  without a gap in the sound; plugging in or switching outputs restarts the
  process on the new output. If it stops unexpectedly it is restarted after
  1, 2, 4, 8 and 16 s, then a notification says it gave up; like an
  unplugged output, a crash may pause what was playing.
- **When it can't run.** Without the `pipewire` program the equalizer stays
  off and says so. The filter-chain module and its biquads come with
  PipeWire on most distributions; where they're split out, `mandara install`
  adds them (Arch `pipewire-audio`, Alpine `pipewire-filter-graph` and
  `pipewire-filter-graph-builtin`; `pw-cli` comes from Fedora's
  `pipewire-utils` and Alpine's `pipewire-tools`).
- **Resources.** Off (as shipped), nothing runs and nothing is kept. On,
  the shell keeps one small worker thread, and the audio work happens in
  the separate PipeWire process.

### Preset files

Exported presets are small TOML files named `<name>.equalizer.toml`
(at most 16 KiB; unknown keys are refused):

```toml
# Mandara equalizer preset (docs/plugins.md#equalizer)
format = "mandara-equalizer-preset"
version = 1
name = "Warm speakers"
preamp_db = -4.0
bands_hz = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
gains_db = [4.0, 3.0, 1.5, 0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0]
```

`gains_db` holds ten gains from −12 to 12 dB, `preamp_db` −24 to 6 dB (used
when automatic preamp is off), and `bands_hz` is optional but must list
the ten bands above when present. Names are up to 48 characters, can't be
a built-in preset's name, and an import whose name you already use gets a
number added. Settings live in `[plugins.settings.equalizer]`
([configuration](configuration.md)). Commands: `mandara msg equalizer …`
([commands](commands.md)).

## Radio

The **Radio** plugin (opt-in) plays internet radio in pure Rust: MP3, AAC
and Ogg Vorbis streams, `.pls` and `.m3u` playlists and redirects, with the
song title the station sends (ICY metadata). It plays to your sound server
as "Mandara Radio" and offers itself to media keys, the media panel and
other apps' controls (MPRIS), so the media island and the lock screen show
what plays.

- **Stations.** It ships about seventy stations on thirteen shelves (News,
  Talk, Pop, Rock, Jazz, Classical, Electronic, Lo-fi & chill, Ambient,
  World, Arabic, Qur'an recitation and Kids). Every one is a public, free
  stream, and each was checked to connect and play on the date in the
  source (`mandara-services/src/radio/station.rs`). Search them by name,
  shelf, country or language, tap the heart to keep favourites (reorder
  them with *Reorder*), and add your own by address in the *Add* tab:
  Mandara listens for a moment first, so a station that wouldn't play is
  never saved.
- **The panel.** A large now-playing card (the station's art, a live
  badge, the title, format, bitrate and buffer health, and a level meter),
  previous / play / next, a favourite button, a sleep timer that fades the
  sound out, and the volume slider in your chosen slider design (with
  *Sliders as visualizers* on for volume, as it is by default, that slider
  shows the level instead of the meter).
- **The bar** shows the station's art, a live dot and the title, which
  scrolls only when it doesn't fit and stays still with reduced motion.
  Right-click it to play or pause.
- **The sidebar card** is a compact player: the station's art, what plays
  with a live dot, a favourite heart, previous / play / next through your
  favourites and the volume in your slider design. Put it on any sidebar tab
  in Studio → Bars → Sidebars → **Widget sidebar** → *Tabs and widgets* (or
  `mandara msg sidebar tab …`).
- **The directory** (off until you switch it on) searches
  [radio-browser.info](https://www.radio-browser.info) from the *Stations*
  tab. Nothing is sent until you press its search button; results are kept
  for ten minutes, then forgotten.
- **When it drops.** A stream that drops reconnects on its own, waiting a
  little longer each time, up to the number of tries you set; a wrong
  address or an unsupported stream says why instead of retrying.
- **Resources.** Nothing runs until you press play. While a station plays,
  two threads stream and decode it through a buffer of a few seconds
  (sized from the station's bitrate, so it never grows); pausing or
  stopping ends them and frees the buffer. HLS (`.m3u8`) and Opus streams
  aren't supported yet.

Its settings (Studio → Plugins → Radio) cover the usual station and
resuming at login, volume per station, reconnecting and the buffer, the
sleep timer's length, notifications when the song changes, media keys, the
bar item's style, the scrolling title's speed and width, the station art's
colours, the level meter and stream details, which shelves appear, and the
directory. Your favourites and stations live in
`~/.local/state/mandara/radio.toml`. Commands: `mandara msg radio …`
([commands](commands.md)).

## Sound themes

*Opt-in* (`sound-themes`). Studio → Themes → **Sounds**
(`mandara studio themes/sounds`). Switched off, the tab still shows the
plugin with what it touches and an *Enable* button, and Mandara installs
nothing and leaves the desktop's sound settings alone.

- **Your sound theme**: the theme playing now, Mandara's shell-sound
  settings (on, volume, quiet in do not disturb, quiet while media plays,
  *Apply to apps*) and every event with its switch, the file the theme
  plays for it (or *Silent in this theme*) and a test button: notifications
  (normal, critical, low), volume and brightness ticks, screenshots, the
  charger and low battery, drives plugged in or removed, emptying the
  Trash, an install finishing, logging in and locking.
- **The gallery**: freedesktop, Ocean (Plasma 6), Oxygen, Ubuntu,
  elementary, COSMIC, Deepin and Materia, plus every theme already
  installed on the system or by you. Each card shows its origin, author and
  licence, three sounds to try with a level outline that plays along, and
  one action: *Get* (the pinned upstream release, checked against its
  SHA-256) → *Apply* → *Active*; *Remove* deletes only what Mandara
  installed. Search and the *All / Installed / To get* chips narrow it.
- **Your own**: install a folder or an archive (`.tar.gz`, `.tar.xz`,
  `.tar.bz2`, `.tar.zst`, `.zip`) through the desktop's file picker, or an
  `https://` link. Links aren't pinned, so Studio asks before installing
  one. Only sounds, `index.theme` and licence files are kept, archives are
  unpacked with pure-Rust readers that refuse unsafe paths, and nothing in
  them runs.
- **Mandara's own sounds** follow the applied theme, with `Inherits=` and
  the freedesktop fallback. Do not disturb silences the sounds that come
  unasked (devices, the charger, logging in, locking, installs) and keeps
  the ones you cause (volume, screenshots, the Trash) and battery alerts.
  Sounds play from the sound server's sample cache; the worker that plays
  them keeps the 12 most recent ready and ends 30 s after the last one,
  taking them out of the server. On FreeBSD without a sound server they go
  straight to `/dev/dsp`, opened only for each sound.
- **Apply to apps** (on by default) also sets the theme in GTK's
  `org.gnome.desktop.sound theme-name` (through `gsettings`), in
  `~/.config/gtk-3.0` and `gtk-4.0/settings.ini` when they exist, and in
  `~/.config/kdeglobals` `[Sounds] Theme=` (when it exists or Plasma runs),
  which KWin and Plasma's notifications play from. Mandara records the
  values it replaces and puts them back when you pick *Your desktop's*,
  switch *Apply to apps* off or turn the plugin off. Other compositors play
  no sounds of their own.
- Themes install to `~/.local/share/sounds`; system themes are read from
  `/usr/local/share/sounds` (FreeBSD ports) and `/usr/share/sounds`.
- Commands: `mandara msg sound list|install|apply|remove|import|play`
  (see [commands](commands.md)).

## Wallpaper depth

The depth clock's subject (the part of your wallpaper drawn *over* the
clock and the widgets behind it) comes from the core **Wallpaper depth**
plugin, in one of two modes (Studio → Wallpaper → Depth clock, or
`[wallpaper.depth] mode`):

- **Hand-tuned** (the default): Mandara's own sky / subject finder, pure
  Rust, no download. It is conservative and skips wallpapers it isn't sure
  about.
- **Model**: [Depth Anything V2 Small](https://huggingface.co/onnx-community/depth-anything-v2-small)
  (Apache-2.0), a 27 MB quantized ONNX file run by the pure-Rust `tract`
  engine. It is downloaded once, checksum-verified, into
  `~/.local/share/mandara/models/` when you pick this mode (or press
  Download, or run `mandara msg depth download`); the binary never ships
  it. It orders the whole picture from far to near, so it also lets you
  choose how deep the clock sits: automatically per wallpaper (where the
  far backdrop ends), or with the **Clock depth** slider.

Picking one turns the other off. A mask you make yourself
(`~/.local/share/mandara/depth_masks/<wallpaper name>.png`) wins over both.
**Place the clock** (`mandara msg depth place-clock`) moves the clock to
where the subject rises into its digits.

The model never runs inside the shell. For each new wallpaper the shell
starts a short-lived helper (`mandara depth-worker`) at idle priority
(`SCHED_IDLE`, nice 19), single-threaded, with a 1 GiB data cap, a 45 s
CPU budget for the model run, a 60 s CPU cap and a 5-minute wall-clock
limit (at idle priority a busy machine only stretches the run); it runs once on a
518 × 518 downscale, writes a small depth map to
`~/.cache/mandara/depth_masks/` and exits, so its memory goes back to the
system at once. Masks and depth maps are reused until the wallpaper file
changes; nothing runs at idle and nothing polls. Measurements are in
[performance](performance.md#wallpaper-depth-model).

## The plugin system

- **Written in Rust, run as WebAssembly.** Third-party plugins compile to a
  WebAssembly component (`wasm32-wasip2`) against a small WIT contract and
  run inside `wasmtime`.
- **Sandboxed.** No files, no network, no environment and no subprocesses.
  Each call has a time budget (100 ms, 1 s for `init`), a plugin can't
  block or sleep, its memory is capped at 64 MiB and its views are capped
  in size. A plugin that traps or crosses a limit is switched off; the
  shell keeps running.
- **Native look for free.** A plugin returns a declarative view tree and
  Mandara draws it with the current theme in every palette, light or dark,
  right to left in Arabic, with rich controls: text fields, switches,
  sliders, segmented controls, grouped sections, grids, virtual lists,
  images and charts. Rows and grids turn around by themselves in
  right-to-left languages, on the bar too, so list their children in
  reading order. What always reads left to right, such as a time, goes in
  one text (`12:34`), not in a row of pieces.
- **Deeply integrated, on your terms.** Plugins can add tabs to
  Studio's Themes, Bars, Desktop and Wallpaper pages, and up to two whole
  pages of their own (listed under Extend in Studio's sidebar while the
  plugin is on, marked "Added by …"), offer launcher results and commands
  (`mandara msg plugins run`, shortcuts, hooks, workflows, agents), keep
  private storage and use timers. Media, wallpapers, folders you choose,
  windows, workspaces, system load, the clipboard, notifications,
  on-screen displays, desktop events, other plugins, live wallpapers, a web
  address, pictures from any public website and chosen appearance settings
  are each a permission you switch on in Studio → Plugins → the plugin →
  Permissions and can switch off at any moment. Reading the clipboard,
  opening a page, setting a wallpaper, starting a live wallpaper, closing a
  window and changing a setting only work right after you click or type in
  the plugin, or choose it in the launcher: a plugin command a shortcut, a
  hook, a script or an agent runs never counts as your click.
- **You hand it things, one at a time.** A plugin with your permission can
  ask for a file or where to save one, for a part of the screen, or for the
  picture you copied, each time after your click. You pick the file in your
  desktop's own dialog, and drag over the part of the screen you mean: the
  plugin sees that and nothing around it, and never where the file is. The
  camera is on only while the plugin's panel shows you what the camera sees.
  Close the panel, lock the screen or stop it, and it is off. Mandara can read
  QR codes and colors in those pictures for the plugin, on your computer.
- **Appearance settings, never the rest.** A settings permission (such as
  "Read and change Bars › Height") lets a theme switcher or a bar tuner
  change how Mandara looks, live, the way Studio does. It reaches
  appearance settings only: never apps, commands, files, web addresses,
  plugins, shortcuts, the compositor or security settings, whatever the
  plugin asks for. A change touches only the settings it names, never a
  theme you don't have, and never the fonts your other apps share while
  Typography → "Apply Mandara fonts to the desktop" is on. Nor can it
  reach past its own settings: it can't change your windows' gaps while
  they follow the bar, nor start fetching the weather by showing the
  desktop clock. The shell commits every change and checks the permission
  again first, also when Studio is open on its own. Only when no shell is
  running does Studio save the change itself, and only if the permission
  is still granted both in Studio and in the saved settings file; if the
  shell took a change but didn't answer in time, the plugin is told the
  change may have landed rather than that it failed.
- **Settings.** A plugin declares its settings in `plugin.toml`, and Studio
  builds its settings modal from them. The older `commands` permission
  lets it use Mandara's interface (open panels, control media and volume,
  post notifications, add notes and to-dos), never commands that run
  programs or change settings.
- **Links.** Every third-party plugin page and store card shows "Source
  code" and "Report an issue".
- **Live.** Drop a folder in, rebuild, edit a translation or delete it, and
  Mandara reloads it within about half a second.
- **Translated.** Plugins ship their own locale files; the shell picks the
  right language and translates their views.

## Shipping a plugin

There are two ways to get a plugin to people.

**1. The marketplace (GitHub).** There is no account, server or review queue:

1. Put the plugin in a **public GitHub repository**.
2. Add the repository topic **`mandara-plugin`** (repository → About → ⚙ →
   Topics). That topic is the only thing the marketplace searches for.
3. Publish a **release** with one asset named **`<id>.mandara.tar.gz`**: a
   folder holding `plugin.toml`, `plugin.wasm` and, optionally, `locales/`, `assets/`,
   `icon.png` and `cover.png`.

If the store policy permits it, your plugin is listed in **Studio → Plugins → Community**
(and Discover's *Community picks*), ranked by stars, as soon as GitHub's search picks up the topic.
One click installs it, switches it on and loads it live; updating and
removing are one click too. Forks and pre-release-only repositories count,
and the archive may hold the plugin folder or just its files. Archives are
checked before anything is unpacked: they must match the release's
`SHA256SUMS` when it publishes one, with no paths outside the plugin
folder, no links or device files, at most 64 MB, and the id comes from
`plugin.toml`. A plugin stays with the repository it came from: if that
repository is renamed or handed to another owner, Mandara won't follow it.
Every release then passes a compliance check in the sandbox (well under a
second): a broken, malicious or placeholder one doesn't install, and Studio
marks that version with the reason while still letting you install it
anyway. Run it before you publish with `mandara msg plugins vet <dir>`
([PLUGINS.md](../PLUGINS.md#before-you-publish-compliance-check)).

Community listings also follow the maintained
[store policy](https://github.com/theHamdiz/mandara-store-policy). Rules can
hide an account's plugins or one repository, and can block new installs
and updates. These rules update independently of Mandara releases. They
also apply to direct repository installs and cached update plans;
**Install anyway** only overrides a release's compliance warning.
Installed plugins keep running, and built-in plugins and local folders
are unaffected.

The policy is checked on community browsing and before installs and
updates, with up to a minute of caching and no background polling. If
verification fails, Mandara keeps its last valid rules; after 24 hours
without verification, installs and updates pause. The same limits apply when
another process holds the refresh lock too long; using the cache does not
renew its verification time. If it has never loaded
a valid policy, community browsing pauses too. An empty policy is valid
and allows all repositories. See [Store moderation](../PLUGINS.md#store-moderation)
for the format and cache behavior.

**2. A local folder.** Copy the plugin folder onto the machine:

| Folder | For | Starts |
|---|---|---|
| `~/.local/share/mandara/plugins-dev/<id>/` | plugins you are writing | enabled |
| `~/.local/share/mandara/plugins/<id>/` | plugins you install by hand (and marketplace installs) | off until you enable it |
| `/usr/share/mandara/plugins/<id>/` (any `$XDG_DATA_DIRS`) | distribution packages | off until you enable it |

It appears in Studio → Plugins within a second, no restart needed.
Studio → Plugins → **Develop** shows these folders resolved on your system,
the format and contract of your build, and a **Validate** list explaining
exactly why a plugin didn't load. A plugin whose `id` is a built-in
plugin's (such as `clock` or `privacy-center`) never loads, even while
the built-in is off: Validate lists it from any of these folders and asks
you to give it another `id` in its `plugin.toml`, and the shell's log says
so once.

→ **[The plugin guide](../PLUGINS.md)**: quick start, the WIT API, views,
settings, capabilities and their limits, the security model, Studio pages,
translations and a GitHub Actions release workflow.
