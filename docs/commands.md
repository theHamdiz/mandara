# Commands

Everything Mandara's interface can do is also a documented command, for
scripts, keybinds and AI agents. The catalog is generated from the running
code, so it is always complete:

```bash
mandara commands            # every command, its arguments and examples
mandara commands --json     # the same, machine-readable
mandara msg <command> [args]          # run one against the running shell
mandara msg --json <command> [args]   # reply as JSON ({"ok": …, "data": …})
```

Third-party plugins can run most of these too. In the JSON catalog,
`plugin.permission` is what the plugin has to ask for and `plugin.level` how
careful Mandara is with the command (see
[Controlling the shell](../PLUGINS.md#controlling-the-shell)).

The lists below are a guided tour, grouped by area. Words after `#` are the
command's siblings and arguments.

## Updating Mandara

```bash
mandara update                   # check: "Mandara 0.2.0 is available … smart update: 7.2 MB instead of 42 MB", then what's in it
mandara update apply             # binary patch first, full download as the fallback; restarts the shell
mandara update apply --full      # skip the patch
mandara update apply --dry-run   # what would be downloaded
mandara update rollback          # put the previous binary (mandara.old) back, companions too
mandara update check --json      # machine-readable
mandara update plugins           # marketplace plugins with a newer release
mandara update plugins apply [ID] [--full] [--dry-run] [--force]   # --force: a release that fails the compliance check
mandara update plugins rollback ID
mandara update skwir             # skwir, Mandara's Files app: what's installed and the latest release (`mandara update skwir check --json`)
mandara update skwir apply       # install or update it (signed SHA256SUMS, patch set when there is one; --dry-run); up to date, writes its app menu entry, file chooser and PATH links again
mandara update skwir remove      # remove Mandara's copy, its desktop entries, icon, file chooser and PATH links
mandara update playhead          # Playhead, Mandara's Music app: what's installed and the latest release (`mandara update playhead check --json`)
mandara update playhead apply    # install or update it (checked against its SHA256SUMS; --dry-run); up to date, writes its app menu entry again
mandara update playhead remove   # remove Mandara's copy, its desktop entry and icon (your library stays)
mandara update con               # con, a terminal you can add: what's installed and the latest release (`mandara update con check --json`)
mandara update con apply         # install or update it (checked against its SHA256SUMS-linux.txt; --dry-run); up to date, writes its app menu entry again
mandara update con remove        # remove Mandara's copy, its desktop entry and icon (con's settings stay)
```

Studio → About → Update now does the same with one button. Either way, only
Mandara releases signed by Mandara's release key are installed: one whose
`SHA256SUMS.sig` is missing or wrong is refused. The apps that come along are
checked against their own project's checksums: skwir's are signed,
Playhead's and con's aren't, so they're only taken over https. Installed
[companions](command-agent.md#companions) update with the shell.

```bash
mandara companion list            # companions (agent, wallgen, boot-look) and their state
mandara companion status agent    # version, path, who manages it (--json)
mandara companion install agent   # from this version's signed release, beside mandara
mandara companion remove agent
```

## What changed

Every release comes with notes in plain words (`CHANGELOG.md`, compiled into
the binary). Studio → About → What's new shows the same.

```bash
mandara icons                       # Mandara's icon set, Colloid: whether it is installed
mandara icons install               # install it where it is missing (your choice of icons stays)
mandara changelog                   # this version's notes
mandara changelog 0.1.1             # one release
mandara changelog --since 0.1.0     # everything newer than 0.1.0, up to this version
mandara changelog --all             # every release, newest first
mandara changelog --markdown        # as written in CHANGELOG.md
mandara changelog --json            # machine-readable
```

Only installs Mandara made itself are replaced (`mandara install`'s
`~/.local/bin/mandara` or a `--prefix` you can write to). A package-managed
binary reports "Installed with pacman — update through your package
manager"; a cargo build (`target/…/mandara`) needs `--force-dev`. Offline
mode blocks every update request.

## Shell, panels and look

```bash
mandara msg launcher toggle
mandara msg shell state                     # what is open (panel, sidebar, launcher, menus) and whether the launcher opens on hover
mandara msg hotcorners status               # each corner's action and state per display, recent fires; hotcorners trigger top-left
mandara msg panel open media
mandara msg panel capture media             # copy a visible docked or floating panel as PNG
mandara msg theme set mandara-corniche      # theme list, current, next, mode toggle, wallpaper, seeds, export
mandara msg theme mode toggle
mandara msg theme desktop-colors off        # on|off|toggle: the palette in $XDG_RUNTIME_DIR/desktop-colors.toml for apps that draw their own controls
mandara msg look apply corniche-dusk        # built-in or yours; look list; look restore brings back your own setup
mandara msg studio look list               # Studio's independent window designs
mandara msg studio look apply cupertino-glass # changes Studio only
mandara msg studio look follow-shell       # let Studio follow the desktop's appearance again
mandara msg look save "My evening"          # keep what you changed on the active look as a look of yours
mandara msg look export phosphor            # to ~/Downloads/phosphor.mandara-look.toml (or a file you name)
mandara msg look import ~/Downloads/x.mandara-look.toml   # checked strictly; nothing in it runs
mandara msg look rename corniche-dusk-custom Evening      # look duplicate <id>, look delete <id> (yours only)
mandara msg motion preset tide              # motion presets lists them all with how each feels and the one in use (docs/motion.md)
mandara msg bar position left               # top|bottom|left|right (left/right = a bar on that side edge)
mandara msg bar layout hairline             # edge-frame|glass-pills|island|hairline|micro|notch|next
mandara msg bar style expressive            # expressive|tile-dock|rail|segmented|system-monitor|stanley-bridge|pharos-beam|raml-tram|taskbar|montaza-pier: a style preset's look (your items stay, fitted to it: a rail takes the workspaces off the bar, System monitor adds its meters); none puts back the plain bar and your items
mandara msg bar hide                        # put the bar away and free its space until bar show (bar toggle flips it; not saved)
mandara msg bar display resources sparkline # a plugin's bar item: its icon or a live chip (resources: rings|icon|numbers|sparkline|chart; notifications: icon|latest; network: icon|name|signal|both; bluetooth: icon|name|battery); no style shows the current one, no plugin lists all four
mandara msg bars list                       # every bar: id, name, edge, on/off, item count; the first in order is the primary
mandara msg bars add Status                 # an empty bar on the first free edge (name optional)
mandara msg bars duplicate main             # copy a bar's settings and widgets into a new bar
mandara msg bars remove bar-2               # remove a bar (the last one stays)
mandara msg bars reorder bar-2 0            # move it (0 = primary, and nearest its edge)
mandara msg bars position bar-2 bottom      # top|bottom|left|right for one bar
mandara msg bars layout bar-2 hairline      # edge-frame|glass-pills|island|hairline|micro|notch
mandara msg bars enable bar-2               # switch it on; bars disable keeps it without drawing it
mandara msg bars name bar-2 Status          # rename it in Studio
mandara msg bars style bar-2 segmented      # a style preset for one bar (none = plain); rail styles stay on the primary
mandara msg bars primary main               # make it the bar global features and /bar settings use
mandara msg side-bars on                    # the left and right regular sidebars of plugin chips: on|off|toggle; side-bars status
mandara msg side-bars join off              # one frame with the top bar, or floating apart: on|off|toggle
mandara msg side-bar pin right off          # pinned (reserves space) or sliding away until the pointer touches the edge
mandara msg side-bar show left off          # show or hide one side: on|off|toggle
mandara msg side-bar style right tile-dock  # one regular sidebar's own item look: expressive|tile-dock|rail|segmented|none
mandara msg desktop edit                    # move, resize, add and remove desktop widgets on the desktop (off|toggle)
mandara msg desktop widgets hide            # show|hide|toggle every desktop widget at once
mandara msg desktop widgets press todo-1 todo:3   # what a click on a widget does: todo:<id>, toggle:<wifi|dnd|…>, pomodoro, media:<play-pause|next|previous>, level:volume:0.4, step:brightness:1, copy:<text>, open:<path|url>, launch:<app>, next, refresh, panel:<id>, search, studio:<page>, read:<jannah|quran|hadith>:<ref>
mandara msg desktop widgets press todo-1 todo-edit:3  # edit task 3 at this visible widget; todo-add starts a new task
mandara msg desktop widgets press note-1 note    # edit the note directly on its visible desktop widget
mandara msg diagnostics frames              # frame build times, wallpaper_renderer (software/gpui/none), desktop_widgets / desktop_widgets_mapped, desktop_ms / desktop_live_ms
mandara msg desktop menu DP-1 800 500       # the desktop's right-click menu at a point (logical px)
mandara msg wallpaper picker toggle         # wallpaper set|next|random|list|current
mandara msg wallpaper slideshow on          # off|toggle|<interval: 45, 30m, 2h, 1d>
mandara msg wallpaper slideshow status      # settings, wallpapers in rotation, next_in_seconds, paused (fullscreen|battery|locked|hours)
mandara msg wallpaper slideshow next        # previous; interval 2h; order shuffle|random|alphabetical|newest
mandara msg wallpaper slideshow source folder ~/Pictures/Favourites   # source wallpapers|folder <dir>|playlist
mandara msg wallpaper slideshow playlist add ~/Pictures/Wallpapers/dunes.jpg   # playlist list|add|remove|clear
mandara msg wallpaper slideshow folder dark ~/Pictures/Night   # a folder for the light or dark theme (clear to remove)
mandara msg wallpaper slideshow hours 08:00-22:00   # only change between two times (off: always)
mandara msg wallpaper slideshow transition grow 1500   # desktop|fade|wipe|grow|none [ms]
mandara msg wallpaper slideshow option per-display on   # on-start|pause-fullscreen|pause-battery|pause-locked|subfolders|per-display on|off|toggle
mandara msg wallpaper output DP-1 ~/Pictures/side.jpg   # per-display wallpaper (clear to remove)
mandara msg wallpaper set ~/Pictures/Wallpapers/tide.webm  # video wallpapers loop on the desktop
mandara msg wallpaper set ~/Videos/beach.mp4                # converted once only when the clip cannot play as it is ("converting": true); an error says why one can't play
mandara msg wallpaper current                               # path, video, drawing, match_colors, converting ({path, progress} or null)
mandara msg wallpaper render-preview /tmp/desktop.png 3840x2160@1.5   # the desktop canvas offscreen (same painters as the live one)
mandara msg depth status                   # depth effect: mode (hand-tuned | model), current mask, model install, last model run
mandara msg depth download                 # the depth model (27 MB, checksum-verified) for the model mode
mandara msg depth regenerate               # find the current wallpaper's subject again with the chosen mode
mandara msg depth place-clock              # move the clock to where the subject rises into it
mandara msg language set ar                 # language list
mandara msg plugins reload                  # queue a background rescan; plugins list shows the result
# Also: plugins list|enable|disable|remove|restore <id>
mandara msg plugins remove prayer-times     # built-ins: off + out of bar/sidebar until `plugins restore` (core plugins refuse)
mandara msg plugins enable wallhaven        # opt-in built-ins: wallhaven, cursors, icon-themes, dock, notes, todo, pomodoro, … ([plugins](plugins.md): "ship switched off")
mandara msg config set /integrations/gtk4 true   # theme an app (all off by default); false takes Mandara's changes back
mandara msg theme apps catalog              # browse catalogs; add refresh to fetch metadata again
mandara msg theme apps enable community:rofi # download and review files and commands
mandara msg theme apps enable community:rofi "$APPROVAL_TOKEN" # set APPROVAL_TOKEN to the token returned by the review
mandara msg theme apps disable community:rofi # undo its managed changes (works with App templates off too)
mandara msg theme apps import ~/Themes/apps.toml # import new entries switched off
mandara msg theme apps status               # last export and setup errors
mandara msg plugins vet ./my-plugin          # the marketplace's compliance check: {"ok":true} or {"ok":false,"class":"broken|malicious|placeholder","reason":…}
mandara msg plugins commands                 # the commands third-party plugins offer (their [[commands]])
mandara msg plugins run moon-phase remind    # run one: bind it to a shortcut, a hook or a workflow
mandara msg plugins launch moon-phase moon full   # what Enter on a plugin's launcher result does
mandara msg config get /bar/height         # config set /bar/height 30, show, reload, export, import, reset
mandara msg studio displays                 # open Studio on a page (docs/studio.md)
mandara msg studio bars/sidebars            # Bars → Sidebars: what each edge holds, then its settings
mandara msg studio bars/sidebars/sidebar    # … the widget sidebar's tabs and widgets, or its settings while no edge holds it
mandara msg studio bars/sidebars/side-bar   # … the regular sidebars' items and settings, once an edge holds one
mandara msg studio desktop/context-menu     # Desktop → Context menu: the right-click ring or list
mandara msg studio templates                # open Templates: browse, theme native apps and edit templates
```

The Bars page also accepts `bars/bar`, `bars/panels` and `bars/edges`.
`plugins live <request>` is Studio's typed JSON bridge to the shell's live
wallpaper broker. It accepts a plugin id, its current permission generation,
and a `status`, `stop` or host-resolved `render` action. It cannot select a
program or command line. Plugin authors use `wallpaper.live` through the broker;
the guest command API cannot call this bridge. See [the plugin contract](../PLUGINS.md#capabilities).
The Desktop page accepts `desktop/widgets`, `desktop/cards` and
`desktop/context-menu`, and `desktop/widgets/<id>` opens one widget's
settings; the former `desktop-widgets` target still opens it.
`mandara studio bars --tab sidebar` opens the same tab from the CLI.
The former `bar` and `sidebar` Studio targets remain aliases. Config
commands still use their original paths, such as `/bar/height` and
`/sidebar/width`; `config reset bar` continues to reset only `[bar]`.

`shell state` reports `desktop_editor_ready`: `null` when no desktop text
editor is open, `false` while it awaits keyboard focus, and `true` when it can
receive keys. Automation should wait for `true` before typing into an editor.

## Sidebar tabs

Tabs are named by their name (one word), id or 1-based position; the
built-in Notifications tab is `notifications`.

```bash
mandara msg sidebar tab list                        # tabs, their widgets, notifications_tab, always_first_tab
mandara msg sidebar tab add Focus --icon timer      # rest of the line is the name
mandara msg sidebar tab rename 2 Deep work
mandara msg sidebar tab icon Focus leaf             # a Mandara or icon-theme icon name
mandara msg sidebar tab move Focus 1                # 1 = first
mandara msg sidebar tab remove Focus                # the last tab stays
mandara msg sidebar tab widget add Focus pomodoro 1 # any plugin with a sidebar card; turns it on
mandara msg sidebar tab widget remove Overview weather
mandara msg sidebar tab widget move media Overview Focus 1   # <plugin> <from> <to> [position]
mandara msg sidebar tab open notifications          # opens the sidebar on that tab
```

## To-do lists and notes

Every task belongs to a list; the Inbox (id 0) can be renamed but not
deleted. A leading `#List` files a task there and **creates the list when
no list matches** (matching ignores case, spaces and dashes, so `#side-project`
finds "Side project"). The launcher's `/todo #Work send the report` and
`/note #Recipes koshary` use the same rule.

```bash
mandara msg todo list [Work]                 # tasks (every list, or one) with list ids and names
mandara msg todo add #Work send the report   # without #List: the shown list, else the default list
mandara msg todo done 12                     # undo, remove, clear-done [list]
mandara msg todo move 12 Inbox
mandara msg todo lists                       # lists with open / done counts and what the card shows
mandara msg todo lists add Side project --color hue:160 --icon folder
mandara msg todo lists rename 0 Later        # color <list> <tone|hue:deg>, move <list> <position>
mandara msg todo lists remove Work           # tasks move to the Inbox; `… Work delete` deletes them
mandara msg todo lists show Work             # the card and panel show one list (or `all`)

mandara msg notes list [Recipes]             # notes with topic, file path and edit time
mandara msg notes add #Recipes Koshary for six   # Markdown; without #Topic: the shown topic, else the default
mandara msg notes show 7                     # full Markdown text; append <id> <line>, delete <id>
mandara msg notes search koshary             # fuzzy over every title and text
mandara msg notes move 7 Work
mandara msg notes topics                     # topics with folders and counts, the notes root
mandara msg notes topics add Recipes --color warning   # rename (renames the folder), color, move, show
mandara msg notes topics remove Old [delete] # notes move to the default topic unless `delete`
mandara msg notes export Recipes ~/Documents/recipes   # or `all`; writes .md files
```

Task and notes commands wait for their disk writes before reporting success.
Notes operations run in order, so an append sees earlier pending changes and
a failed save is reported to the caller. Rapid task changes share the latest
JSON save; a failed write can be retried without dropping the in-memory edits.

## Launcher, dock, windows

```bash
mandara msg launcher pin firefox     # unpin|hide|unhide|rename|icon <app>; launcher usage list|reset; launcher emoji <words>
mandara msg launcher workflow list   # your workflows: name, keyword, the kinds of their steps (JSON)
mandara msg launcher workflow run focus   # run one of yours by its name or its keyword (or --place=2, its place in that list) and wait for it; words after it fill {query}
mandara msg launcher synonyms off    # on|off|toggle: Files, File manager and Folders find skwir; Music, Music player and Songs find Playhead ([launcher] app_synonyms)
mandara msg universe search git      # GPUI Universe matches, each with the link that opens it
mandara msg universe open GitComet   # open a project by name or by its https link
mandara msg launcher placement top-left   # center|top-*|bottom-* (left/center/right); no argument reports it; re-places an open launcher live
mandara msg launcher look grid       # classic|grid|beacon: a ready-made look (no argument reports it); launcher looks lists them (JSON)
mandara msg dock on                  # off|show (reveals a hidden dock for 3 s); dock status (works while off)
mandara msg dock status              # pinned/running items plus spring_feel, click_behavior, middle_click, auto_squircle
mandara msg config set /dock/spring_feel crisp   # fluid|taut|off — live spring feel
mandara msg config set /dock/click_behavior focus-cycle  # or minimize-restore
mandara msg config set /dock/middle_click close-window  # or new-window
mandara msg config set /dock/auto_squircle true  # freestanding squircle atlas
mandara msg dock pin firefox         # unpin|toggle-pin <app> (desktop id or name; pin also fuzzy-matches)
mandara msg dock move firefox 0      # reorder a pinned app (0 = first)
mandara msg dock add                 # the searchable app picker over the dock
mandara msg dock stack add ~/Documents  # stack list|remove <folder|index>
mandara msg dock stack open Downloads   # open a stack's fan / grid by name, path or index; dock stack close
mandara msg dock applications open     # the Applications folder's app grid; close|toggle
mandara msg dock trash               # item count; dock trash empty --yes (deletes for good)
mandara msg switcher next            # prev|open|commit|cancel|demo|status|bind (Alt+Tab); refused while the Window switcher plugin is off
mandara msg switcher open --grouped  # one section per workspace (also next|prev|demo --grouped); status lists the sections
mandara msg window list              # window focus|close|minimize|maximize|fullscreen <id>, window active
mandara msg screentime today         # week, app <id>, reset today|all, track on|off
mandara msg clipboard pin <id>       # unpin, list, copy, delete, clear [all], record on|off, edit <id>
mandara msg clipboard kinds          # entries per kind; clipboard kind <text|link|markdown|code|css|color|image|files> [words]
mandara msg clipboard search rust    # entries matching every word (text, kind, language, site, app, collection)
mandara msg clipboard collections    # your collections with counts; collection show <name|id> [words]
mandara msg clipboard collection create Palette   # collection rename <name|id> <new name>, delete <name|id>
mandara msg clipboard collection add Palette <id> # collection remove <name|id> <id>
mandara msg clipboard view color     # the panel's filter: all, pinned, a kind or a collection, plus optional search words
```

In the clipboard panel, **Tab** moves from search to the filtered results.
Use **↑/↓** to select and **Enter** to copy or paste according to the
panel’s click action. Search editing and collection-name entry keep their
own keyboard input.

## Notifications, OSD, sound and media

```bash
mandara msg notifications dnd on 45m  # status, list, send [--low|--critical], reply <id> <text>, rules list|add|remove
mandara msg osd volume                # osd show <title> [--icon x] [--level 0-100] [--on|--off] [text], osd kinds; with the On-screen displays plugin off they still answer, and nothing shows
mandara msg sounds preview screenshot # play <event>, status, themes, enable on|off
mandara msg audio output next         # audio devices, volume up|down|set, mute, mic mute, streams, stream volume
mandara msg audio mute-all toggle     # on|off|toggle|status: every output and app; off restores your own mutes
mandara msg equalizer on              # on|off|toggle|status (opt-in plugin: plugins enable equalizer)
mandara msg equalizer preset night    # presets (list with gains), band <1-10> <dB>, preamp auto|<dB>, device own|shared
mandara msg equalizer save Desk       # save the curve you hear; rename <name> --to <new>, delete <name>
mandara msg equalizer export Desk     # to Downloads, or --to <folder|file>; import <file.equalizer.toml>
mandara msg privacy status            # who uses the microphone, camera or screen
mandara msg tray menu "Input Method"  # tray status|activate|secondary|scroll
mandara msg soundscapes preset corniche-night   # play|pause|toggle|status, volume <layer|master> <0-100>, sleep <min|off>
mandara msg radio play fip-jazz                 # play [station], pause|toggle|stop|next|previous|status, volume <0-100>, mute, sleep <min|off>
mandara msg radio stations jazz                 # list (a shelf); favourite <station>, add <url> [name], remove <station>
```

## Displays and night light

```bash
mandara msg display list               # set <output> mode|scale|transform|position|vrr|enabled <value>, confirm, revert
mandara msg display profile save Desk  # profile list|apply|delete <name>; persist / unpersist to the compositor drop-in
mandara msg display test '{"before":null,"outputs":[{"name":"DP-1","scale":1.5}]}' # test JSON; confirm or revert
mandara msg display brightness all 60  # external monitors (DDC/CI, or Plasma); display brightness status
mandara msg brightness up 10           # down, set, status (laptop backlight through logind)
mandara msg nightlight toggle          # on|off|auto, status, temperature <K>, schedule sun|fixed|always, preview <K> [s]
```

While the Displays plugin is off, `display list`, `confirm`, `revert` and
`unpersist` still work and the other `display` commands are refused.

`brightness status` also reports `soft_brightness`: whether the overlay is
enabled (`enabled`), the single slider's requested level (`requested`), the
hardware floor (`floor_percent`), where the software range ends
(`software_ceiling_percent`, three times the floor), the real hardware level (`hardware_level`),
whether the current dimming is partly software-based (`software_dimming`) and
the exact overlay opacity (`overlay_alpha`). Below the floor, hardware stays
at the floor and the overlay supplies the rest; on a machine with no
backlight, the whole range is software-based. Mandara's own lock screen is
dimmed too (the alpha is passed to it when it starts). On KWin, Mandara uses
Plasma's lock screen, which it cannot tint.

`nightlight status` lists the screens it warms (`outputs`), the ones that
refused (`held_by_another_app`), the night-light apps it found running
(`held_by`) and, if its connection dropped, `error`.

## Power, idle and session

```bash
mandara msg power profile balanced   # power status, cycle, battery, history, charge-limit on|off
mandara msg power alerts             # power alert-test low|critical
mandara msg idle status              # idle enable on|off, keep-awake [minutes|0], fade-preview
mandara msg session entries          # boot-entries, reboot-to <entry|firmware> confirm, do <action> [confirm], menu
mandara msg hooks list               # hooks status, test <event>; refused while the Automations plugin is off
mandara msg input layouts            # every keyboard layout and variant; refused while the Input devices plugin is off
mandara msg lock                     # lock now (--demo previews, --stop-demo closes it)
mandara msg polkit status            # is the polkit agent registered? (polkit demo previews the dialog)
mandara msg keyring-prompt status    # does Mandara answer gnome-keyring's unlock prompts? (close cancels one)
mandara msg keyring-prompt demo      # preview the unlock dialog: demo unlock|create|confirm (no D-Bus; "wrong" is rejected once)
```

## Keyrings and passwords

```bash
mandara msg keepassxc unlock             # Mandara's KeePassXC unlock dialog (picks the last active / a locked database)
mandara msg keepassxc unlock Passwords   # …for one database: its name, file name or path
mandara msg keepassxc lock               # lock every open KeePassXC database
mandara msg keepassxc status             # installed / running / databases and whether they're locked (JSON)
mandara greeter keyring-unlock           # GNOME Keyring + KWallet at login: status and plan (sudo … --apply / --remove)
```

The KeePassXC dialog (also in quick settings and the launcher when KeePassXC
is installed) lists the databases KeePassXC remembers (`keepassxc.ini`:
`LastOpenedDatabases`, `LastDatabases`, the remembered key files), takes the
password and an optional key file (portal file chooser), and calls KeePassXC's
`org.keepassxc.KeePassXC.MainWindow.openDatabase` on the session bus. KeePassXC
reports no failure there, so Mandara re-checks: with KeePassXC's Secret Service
integration on it reads its collections' `Locked` property and says when the
database is still locked; without it the result can't be confirmed (KeePassXC
shows its own unlock screen if it failed). Databases opened with a hardware key
(YubiKey challenge-response) can't be unlocked this way: the dialog offers
KeePassXC's own window. **Security:** the password travels to KeePassXC in
clear text on the session bus — only programs running as you can read it, but
unlike gnome-keyring's prompts it isn't encrypted. Mandara wipes its own copy
right after the call. Studio → General → Keyrings & passwords turns the dialog
off (`general.keepassxc_prompt`) or has it ask once after login when KeePassXC
runs with a locked database (`general.keepassxc_ask_at_login`).

## Login screen

These run directly (not through `msg`); see [login-manager.md](login-manager.md).

```bash
mandara greeter list                       # the active login screen and every choice (Mandara Login is the default)
mandara greeter use tuigreet --dry-run     # use <name> [--apply] [--install] [--compositor cage|niri|hyprland]; needs sudo to switch; --install first adds what it lacks (greeter, greetd, cage) with your package manager; `use mandara --apply --refresh-only` only updates an active Mandara Login (no login-manager switch, login compositor config kept)
sudo mandara greeter restore latest --apply # undo a switch from its backup, the display manager included
sudo mandara greeter keyring-unlock --apply  # unlock GNOME Keyring / KWallet at a password login (--remove undoes it)
sudo mandara greeter power-rule --apply     # FreeBSD: the login screen's power buttons through ConsoleKit2, a polkit rule for greetd's user alone (--remove undoes it)
sudo mandara greeter uninstall --apply     # remove Mandara Login: back to the login screen you had before (without --apply: print the plan)
mandara greeter --demo                     # preview Mandara Login; install, apply-config
```

## Network and Bluetooth

```bash
mandara msg network vpn up Office    # vpn list|down|import <file> [name]|remove; hotspot start|stop|status|share
mandara msg network saved list       # saved forget|autoconnect|priority
mandara msg network ipv4 set Home manual 192.168.1.20/24 192.168.1.1 1.1.1.1   # ipv4 show <name>; network devices
mandara msg network wifi scan        # wifi list|connect|disconnect|power|hidden <ssid>
mandara msg network agent            # is the password agent registered? network secrets-demo wifi|retry|enterprise|vpn
mandara msg bluetooth pair "WH-1000XM5"   # trust on|off, rename, forget, adapter hci1, auto-connect on, pairing-demo confirm
mandara msg bluetooth refresh        # reread adapter and device state without restarting the shell
mandara msg net-speed status         # addresses, public-ip, test [MB]
```

Bluetooth also refreshes after waking from sleep. Refreshing preserves the
selected adapter and auto-connect preference; it does not toggle power or discovery.

## System tools

```bash
mandara msg processes kill 4242      # processes list
mandara msg drives list              # mount|unmount|eject|unlock|lock|open <device>
mandara msg containers list          # start|stop|restart|pause|unpause|logs <name>, stats
mandara msg services failed          # list|status|logs|start|stop|restart|enable|disable <unit> [--user]
mandara msg updates check            # list, sources, news, run [source]
mandara msg updates apply [what]     # all (default: system sources), system, aur, flatpak or cargo
mandara msg updates run [source]     # in Mandara, never a terminal: all, or one source
mandara msg uptime status            # check: run every check now
mandara msg tailscale status         # up, down, exit-node <peer|none>
mandara msg crashes list             # info <pid>, seen
```

## Developer tools and progress

Scripts, builds and AI agents can show their progress in the bar with the
Task progress plugin:

```bash
mandara msg progress start build Building the release
mandara msg progress set build 40%           # or 3/10; an optional new label after it
mandara msg progress touch build "Still compiling"  # refresh activity, keep progress and elapsed
mandara msg progress wait build "Needs confirmation"  # blocked on the user: steady amber, no stall; touch resumes
mandara msg progress done build "All green"  # fail build "3 tests failed"; remove <id>; list; clear
```

```bash
mandara msg ports list               # kill <port>
mandara msg git list                 # fetch <repo>, refresh
mandara msg ci status                # refresh
mandara msg ai loaded                # models, load <model>, unload <model|all>
mandara msg ai chat send Explain this idea
mandara msg ai chat stop
mandara msg ai chat new
```

[Local AI](local-ai.md) uses the provider configured in Studio. `ai models`
lists models or AnythingLLM workspaces; loaded-memory and load/unload controls
apply to Ollama. IPC and the chat panel share one active reply.

## Everyday helpers

```bash
mandara msg keybinds toggle          # show, hide, list (every shortcut as JSON)
mandara msg breaks status            # now [short|long], skip, snooze [minutes], pause [minutes], resume
mandara msg presentation toggle      # on, off, status
mandara msg share clipboard          # text <text>, file <path>, screenshot, stop, status
mandara msg stash new                # a floating shelf; stash (state, edge catchers), new [x y [output]], list, show|hide [id|last|all], close [id|last|all] [--empty], clear [id], restore [id], add [shelf] <path|https://…|text:…>…
mandara msg jannah today             # the reminder on screen; next (a fresh one), prev (the one before), peek [n], show <ref>, search <query>, paths, step [done|peek [days]], saved, language [code|follow]
mandara msg jannah reminders           # the day's reminders and the next one due; count <n> [start] [end], add <HH:MM…>, remove <HH:MM…>, morning, off
mandara msg quran open                 # open the panel without a verse reference
mandara msg jannah open                # open the panel without a hadith reference
mandara msg quran read 2:255           # surahs, today, peek [days], search <q>, play <ref|surah>, pause, resume, stop, bookmark add|remove <ref>, download, status, remove, language [code|follow]
mandara msg hadith show bukhari 1      # or البخاري ١ (and quran read ٢:٢٥٥); collections, download|remove <collection|all>, today, peek [n], search <q> [--collection c] [--grade g], bookmarks, language [code|follow]
mandara msg quran copy-image 2:255     # full ayah design; meaning follows Study mode
mandara msg hadith copy-image bukhari 1 # full hadith design; shown chain/meaning follow settings
mandara msg jannah copy-image 89:30    # full reminder design with reference
mandara msg picture-puzzle new 48      # status, new [pieces], online [subject] [pieces], open <picture> [pieces], wallpaper [pieces], built-in [pieces], move <piece> <column,row>, turn <piece>, tray <piece>, undo
mandara msg number-slide new 5         # status, new [size 3-8] [seed], move up|down|left|right, tap <row,column>, undo
mandara msg minesweeper new expert     # status, new [beginner|intermediate|expert|custom] [seed], open|flag|chord <row,column>, undo, flag-mode
mandara msg prayer peek 1              # today, next, peek [days], language [code|follow], adhan [stop|play|download|remove]
```

## Compositor and Config doctor

```bash
mandara msg compositor status        # detected compositor, drop-in, include line
mandara msg compositor sync          # regenerate the drop-in (checked, rolled back if the compositor rejects it) and reload
mandara msg compositor install-include [mango|niri|hyprland|umbriel|sway]   # river: prints the line to add to init
mandara msg --json compositor check  # Config doctor: the compositor's own checker on your config; each problem with id, file, line, kind, owner, explanation and fixes
mandara msg compositor fix 1a2b3c4d comment   # comment | remove (your files) | regenerate (Mandara's drop-in); backed up, re-checked, rolled back if worse
mandara msg compositor snooze        # no reminders about the current problems until the config or the compositor changes
mandara msg compositor reload        # clients, monitors, dispatch <command> [args]
mandara msg compositor overview toggle [classic|all|occupied|scroll_all|scroll_occupied]
                                     # MangoWM: Studio style, or an explicit mode (0.19+ workspace overview)
```

Without a running shell (a session that won't start, a TTY), the same check
and fixes work from the terminal:

```bash
mandara setup --check                       # report only; exit 10 = conflicts, 11 = errors, missing config or disconnected MangoWM startup
mandara setup --compositor mango --autostart # connect startup, using a validated copy of system defaults if no user config exists
mandara setup --fix 1a2b3c4d=comment        # ID=comment|remove|regenerate, repeatable
mandara setup --restore ~/.local/share/mandara/doctor-backups/<backup>   # undo a fix
```

## Capture

```bash
mandara msg screenshot region
mandara msg screenshot region --delay 3   # count down first (Esc cancels); --delay alone uses the Countdown setting
mandara msg screenshot screen --delay=5   # window / screen capture directly after the countdown
mandara msg screenshot all                # every display in one image, in monitor-layout order
mandara msg record start                  # the default source (Studio → Plugins → Screenshot); the countdown setting applies
mandara msg record start window           # start screen|region|window; record screen DP-2 picks a display
mandara msg record toggle                 # stop a recording (or a countdown), else start one: bind it to a key
mandara msg record pause-toggle           # pause | resume | pause-toggle (GPU Screen Recorder and the built-in encoder)
mandara msg record mic off                # mute the recorded microphone (on | off | toggle); unmuted again at the end
mandara msg record stop                   # replies once the file is saved
mandara msg --json record status          # recording, paused, countdown, elapsed, path, backend, settings in use
mandara msg --json record backends        # installed recorders and what each supports
mandara msg --json record recent          # the last recordings: path, length, size
mandara msg ocr ~/Pictures/shot.png arabic
mandara msg color-picker pick        # replies with the picked color; show|select <#hex>, history, clear
```

## Fonts

The font library of the Typography plugin ([what it
contacts](configuration.md#font-library)). Replies are JSON.

```bash
mandara msg fonts sources refresh            # fetch the lists; search needs them once
mandara msg fonts search naskh --script Arab # --category sans|serif|headlines|handwriting|monospace, --variable, --sort name|styles|size, --limit 50
mandara msg fonts install Amiri, Noto Sans   # as many families as you like, separated by commas
mandara msg fonts install ~/Downloads/fonts.zip ./My.ttf   # files, as many as you like (*.ttf too), from the folder you are in; a file is never looked up online
mandara msg fonts list                       # what Mandara installed: source, license, size
mandara msg fonts remove Amiri
mandara msg fonts sources                    # where fonts are listed, and when each list was fetched
mandara msg fonts sources add https://example.org/index.json   # not checked by Mandara; sources remove <address>
mandara msg fonts sync                       # push the fonts in use to GTK, Qt and Fontconfig
```

A family name stays a family name when a folder of that name is beside you;
write `./name` for a file without a font's ending. Up to four of these
commands run at a time, and switching the Typography plugin off stops them:
fonts that were finished by then stay and work right away.

## Wallpaper generator

The `wallpaper-generator` plugin (opt-in: `plugins enable wallpaper-generator`).
Its pictures are made by the `mandara-wallgen` companion
(`mandara companion install wallgen`); without it these commands say how to
install it.
Replies are JSON with paths, sizes in bytes and times in seconds. A
`generate` that takes longer than about 12 s answers `{"status":
"running", "id": …}` and keeps going; `wallgen status` has the result.

```bash
mandara msg wallgen generate                 # the current recipe at the configured size and format
mandara msg wallgen generate random --apply  # random|variation|reseed|recipe|<style>; --apply / --no-apply
mandara msg wallgen generate aurora --size 8k --format png --palette nord --seed 0x2a --light   # lossless (default: the smaller of WebP and PNG)|webp|png|jpeg
mandara msg wallgen generate --size 3440x1440 --palette '#101820,#2aa3a8,#e9c98b'   # WxH or display|1080p|1440p|4k|5k|8k|uw1440|portrait4k; theme = live colors
mandara msg wallgen generate --video --seconds 8 --fps 24 --detach   # a seamless AV1 loop; --detach replies at once with the job id
mandara msg wallgen status                   # running job (progress, seconds), the last result, the schedule and its next run
mandara msg wallgen cancel
mandara msg wallgen list 20                  # generated files in the output folder, newest first (style, seed, palette, bytes)
mandara msg wallgen remix ~/Pictures/Wallpapers/Generated/aurora-1a2b3c-3840x2160.webp   # its recipe becomes the current one
mandara msg wallgen recipe show              # recipe set style=dunes palette=desert vignette=40 | set '<TOML recipe>', random [style], variation [0–1]
mandara msg wallgen styles                   # every style with its parameters (key, range, step, default, unit); wallgen palettes
mandara msg wallgen schedule on --every 6h --mode variation --keep 30   # off, status; --video|--still, --apply|--no-apply
```

## Apps, profiles, time and place

```bash
mandara msg apps default set browser firefox   # apps defaults, autostart list|enable|disable|add|remove (refused while Default apps & startup is off), preferred
mandara msg apps skwir off           # on | off | toggle: Mandara installs and updates skwir, its Files app (off keeps an installed copy)
mandara msg apps playhead off        # on | off | toggle: Mandara manages Playhead, its Music app: on lets you install it in Studio → About or with `mandara update playhead apply`, then keeps it up to date (off keeps an installed copy)
mandara msg apps con off             # on | off | toggle: Mandara updates con, a terminal you can add with `mandara update con apply` (off keeps an installed copy)
mandara msg apps installed           # every app with its source (pacman, apt, dnf, flatpak, snap, appimage, nix, mandara, local…)
mandara msg apps installed --by-mandara  # what the app installer installed, with every file it wrote (registry.toml)
mandara msg apps install ~/Downloads/Obsidian-1.6.7.AppImage  # [--yes] skip the on-screen card, [--no-path-shim], [--dry-run] print the plan
mandara msg apps jobs                # installer jobs: phase (inspect/confirm/install/integrate/done/failed/cancelled), progress 0..1, outcome
mandara msg apps jobs cancel 3       # stop a job (rootless installs roll back)
mandara msg apps jobs trash-file 3   # move a finished job's installer file to the Trash
mandara msg apps owner firefox       # who installed it, the exact removal command, what else goes, leftovers (changes nothing)
mandara msg apps uninstall org.gimp.GIMP --dry-run  # [--purge-data] leftovers to the Trash, [--confirm-default] for a default app
mandara msg profile save look Night  # profile list|apply|delete; config export <file> [changes] [redact], import, reset <section>
mandara msg profile save bar Desk    # only bar and side-bar settings; keep the theme and desktop widgets
mandara msg cursor list              # the cursor catalog: variants, licence, stars, installed / by Mandara / active, other installed themes
mandara msg cursor install bibata/ice   # download the pinned GitHub release, verify SHA-256, install to ~/.local/share/icons
mandara msg cursor apply bibata/ice 32  # theme (catalog id[/variant] or XCursor name) and optional size, live; `none` = your compositor's
mandara msg cursor remove bibata     # every variant Mandara installed (or one: bibata/ice); never a package's or your own
mandara msg cursor import ~/Downloads/Sweet-cursors.tar.xz  # your own: an archive or folder, or an https:// link with --unverified
mandara msg icons list               # the icon theme catalog: variants, licence, stars, style, installed / by Mandara / active, imports, other installed themes
mandara msg icons install papirus/dark  # download the pinned GitHub archive, verify SHA-256, install to ~/.local/share/icons (with Papirus, which it links into)
mandara msg icons apply papirus/dark # Mandara's icons and the desktop's (gsettings, GTK settings.ini, kdeglobals, qt5ct / qt6ct), live; `none` = follow your desktop
mandara msg icons remove papirus/dark   # only what Mandara installed; folders another installed theme needs stay
mandara msg icons import https://example.org/Some-icons.tar.xz --unverified  # your own: an archive, a folder, or a link (no checksum: needs --unverified)
mandara msg icons reload             # use the icons on disk now, after installing some outside the shell (works with the plugin off)
mandara msg calendar add webcal://example.com/holidays.ics Holidays  # calendar [days], sources, remove <n>, refresh
mandara msg calendar add ~/contacts.vcf Birthdays  # the birthdays in a contacts file (Google Contacts → Export → vCard), every year
mandara msg calendar open            # open the shell calendar without a calendar source
mandara msg calendar goto 2026-12     # open the clock panel's calendar there: today, next, prev, +N / -N days, YYYY-MM, YYYY-MM-DD
mandara msg calendar event add "Dentist" 2027-01-05 09:30 --minutes 45  # an event of your own; no time = all day (--days N), --repeat daily|weekly|monthly|yearly
mandara msg calendar event list       # your own events with their ids, as JSON
mandara msg calendar event edit 3f2a91c0 --time 10:00  # --title, --date, --time (or all-day), --minutes, --days, --repeat; an id's first characters are enough, a series changes as a whole
mandara msg calendar event remove 3f2a91c0  # delete one of your own events (a repeating one: the whole series)
mandara msg calendar day 2026-12-25   # one day as JSON: its events, ISO week, day of the year and Hijri date
mandara msg location locate          # geoclue|ip; location search <city>, geocode, set <lat> <lon> [name]
mandara msg time                     # time zone, network time, and your location's time zone (suggested_timezone when they differ)
mandara msg time zone Africa/Cairo   # set the system time zone (asks for your password); time zones [word] lists them
mandara msg time auto on             # set the clock from internet time servers (on / off / toggle; asks for your password; time … needs the Date, time & location plugin)
mandara msg world-clock add Mecca    # list, remove, search <query>, at <HH:MM>
mandara msg authenticator code github  # list, copy, add <otpauth://…>, remove <id>, scan, demo on|off
```

```bash
mandara msg boot status                 # bootloader in use (and how it was found), firmware, splash, files, backups, recent changes
mandara msg boot list menu              # boot menu catalog: licence, pinned URL + SHA-256, downloaded
mandara msg boot install vimix/2k       # download, verify and prepare (nothing on the system changes)
mandara msg boot import ~/Pictures/logo.svg --spinner ring   # splash, GRUB theme and Limine wallpaper from your image
mandara msg boot apply menu vimix/2k --dry-run               # the exact plan; without --dry-run: approval, backup, apply
mandara msg boot restore                # undo the last apply (--dry-run lists the files)
```

The `boot` commands belong to the opt-in **Boot look** plugin
(`mandara msg plugins enable boot-look`) and run in its companion,
`mandara-boot-look` (`mandara companion install boot-look`; without it they
say how to install it); the safety model, supported bootloaders and restore
are in [Boot look](boot-look.md).

The `sound` commands belong to the opt-in **Sound themes** plugin
(`mandara msg plugins enable sound-themes`); while it is off they answer
that the plugin is off and change nothing.

```bash
mandara msg sound list                     # catalog, installed themes, the active one, each event's file
mandara msg sound install ocean            # pinned upstream release, SHA-256 checked, to ~/.local/share/sounds
mandara msg sound apply ocean              # Mandara's sounds (and, with Apply to apps, GTK and KDE apps)
mandara msg sound apply none               # back to your desktop's own theme
mandara msg sound play notification ocean  # one event from a theme; replies with its length and level outline
mandara msg sound import ~/Downloads/my-sounds.tar.gz
mandara msg sound import https://example.org/sounds.tar.xz --unverified   # links need --unverified
mandara msg sound remove ocean             # only what Mandara installed
```

`sound install` keeps a download only when its size and SHA-256 match the
catalog and installs just the theme's sounds, `index.theme` and licence
files; nothing from an archive runs. Removing the active theme returns to
your desktop's own. The older `sounds play|preview|status|themes|enable`
commands keep working for Mandara's own event sounds.

The `cursor` commands belong to the opt-in **Cursor themes** plugin
(`mandara msg plugins enable cursors`); while it is off they answer that the
plugin is off and change nothing, and Mandara writes no cursor setting at
all. `cursor install` fetches only from the theme's own GitHub repository, keeps
the file only when its size and SHA-256 match the catalog, unpacks it with
pure-Rust readers that refuse paths leaving the folder, and installs just the
theme folder; it never runs anything from the archive. `cursor apply` checks
the theme is installed, then writes the compositor drop-in and reloads it
(Hyprland also gets `setcursor`) and points `~/.icons/default` at it when
that file is Mandara's. Removing the active theme returns to your
compositor's cursor. `cursor import` installs every cursor theme in an
archive, a folder or an `https://` link after the same checks; a link has
no checksum to verify, so it needs `--unverified`.

The `icons` commands belong to the opt-in **Icon themes** plugin
(`mandara msg plugins enable icon-themes`); while it is off they answer that
the plugin is off and change nothing. `icons install` fetches only the
catalog's pinned archive from the project's own GitHub repository, keeps it
only when its size and SHA-256 match, unpacks just the folders the variant
needs (refusing unsafe paths, dropping links that leave the theme, capping
size and file count), checks each `index.theme`, strips executable bits and
scripts, and moves the theme into `~/.local/share/icons`; it never runs
anything from the archive. `icons apply` sets `appearance.icon_theme` and
the desktop's icon theme one key at a time, recording what was there in
`~/.config/mandara/generated/icon-theme.json`; `icons apply none` restores
each key that still holds Mandara's value. Removing the active theme
follows your desktop again.

`apps uninstall` uses the app's own package manager, detected at runtime:
system packages run `pkexec <manager> …` (polkit asks for your password;
protected packages such as the shell, compositor and portals are refused),
Flatpak / Nix user installs need no password, AppImages and local entries
move to the Trash. Leftovers in your home folder are only touched with
`--purge-data`, and only ever moved to the Trash. `MANDARA_UNINSTALL_DRY_RUN=1`
in the shell's environment forces a dry run.

`apps install` (the **App installer** plugin) detects each file's format by
its magic bytes and never runs it: **AppImage** (read through its embedded
squashfs) and **portable archives** (`.tar`, `.tar.gz`, `.tar.xz`,
`.tar.zst`, `.tar.bz2`, `.zip`, whatever the file is called,
unpacked with path-traversal, link and size checks) install rootless into
`~/.local/share/mandara/apps/<id>/` with a desktop entry
(`~/.local/share/applications/mandara-<id>.desktop`), an icon in
`~/.local/share/icons/hicolor` and an optional `~/.local/bin/<name>` command
(never replacing an existing file); **Flatpak** bundles / `.flatpakref` run
`flatpak install --user --noninteractive`; **native packages** (`.deb`,
`.rpm`, `.pkg.tar.zst`/`.pkg.tar`, `.apk`, `.xbps`) go only through the system's own
package manager via `pkexec`, after its simulation, and a package for another
distribution is refused with an explanation (no conversion, no containers).
Without `--yes` the confirmation card appears on screen and the command
returns the queued job ids at once (follow them with `apps jobs`). A
duplicate (same app id) offers Update / Keep both. Once installed, the pill
offers to move the file to the Trash (`after_install = "ask"`, the default;
`keep` and `trash` skip the question); `apps jobs` shows it as `cleanup`, and
`apps jobs trash-file <id>` accepts the offer. Relative paths are made
absolute by `mandara msg`. `MANDARA_INSTALL_DRY_RUN=1` in the shell's
environment forces dry runs.

## Connected plugins

Enable these in Studio → Plugins and configure each plugin’s Settings first.
Requests wait for service work to finish, then return one result or error.
The UI stays responsive while the request runs.

```bash
mandara msg translate languages
mandara msg translate text ar Good morning
mandara msg feeds list
mandara msg feeds subscribe blog.rust-lang.org News
mandara msg feeds discover example.org
mandara msg feeds refresh
mandara msg feeds refresh https://example.org/feed.xml
mandara msg feeds items https://example.org/feed.xml
mandara msg feeds read https://example.org/feed.xml https://example.org/post
mandara msg feeds save https://example.org/feed.xml https://example.org/post
mandara msg feeds read-all
mandara msg feeds import ~/Downloads/subscriptions.opml
mandara msg feeds export ~/feeds.opml
mandara msg reddit open r/linux
mandara msg reddit posts linux top week
mandara msg reddit thread https://www.reddit.com/r/linux/comments/abc123/
mandara msg reddit subscribe r/rust
mandara msg reddit status
mandara msg phone devices
mandara msg phone action DEVICE_ID ring
mandara msg phone send DEVICE_ID Hello from my desktop
mandara msg home states
mandara msg home action light.desk toggle
mandara msg home action scene.evening activate
```

The translation provider and home server keys are saved through Studio in
your desktop keyring. [Setup and behaviour](integrations.md).

## Local command agent

`agent status` reports the agent's companion (`mandara-agent`), active
inference requests and installed model artifacts.
After installing the models, `agent prepare` builds the semantic command index.
`agent preview <request>` returns retrieved candidates and a compiled JSON
preview without running its actions. `agent purge` cancels the shell's active
requests. See [Local shell commands](command-agent.md).


## Backups, storage and app permissions

Enable the optional plugins in **Studio → Plugins** first. Configure the
backup locations in the plugin's Settings. These commands return the actual
job result; the IPC call stays pending while the work runs in the background.

```bash
mandara msg backups list
mandara msg backups init
mandara msg backups start
mandara msg backups check
mandara msg backups restore <full-snapshot-id> <absolute-parent-folder>
mandara msg backups cancel
mandara msg backups storage mounts
mandara msg backups cleanup locations
mandara msg backups cleanup preview /home/me/.cache/example
mandara msg backups cleanup review
mandara msg backups cleanup review 12
mandara msg backups cleanup confirm
mandara msg permissions apps
mandara msg permissions inspect <app-id> <installation>
mandara msg permissions set <app-id> <installation> <group> <grant> <true-or-false>
mandara msg permissions undo
```

Backup commands wait for the backend’s operation deadline, including long backups
and administrator approval. `backups cancel` remains available while they run.

The `backups storage inspect` command takes a JSON `inspect` request containing
a current mount returned by `backups storage mounts`. It can request
administrator approval to read protected snapshot metadata. For a change,
`backups storage preview` takes a typed `create`, `delete` or `maintain` request
and returns it for review. A separate `backups storage confirm` runs that
reviewed action; `backups cancel` discards the review. The helper independently
rechecks identities and protections. Use `mandara commands --json` for the
argument descriptions and [Backups and storage](backups.md) for the UI flow.

For permissions, use the exact installation returned by `permissions apps`.
Groups are `shared`, `sockets`, `devices` or `filesystems`; choose an editable
native grant from `permissions inspect`. Conditional and scoped grants stay
read-only. Restart the app after a change or Undo. See
[App permissions](app-permissions.md).
