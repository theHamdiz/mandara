# Mandara artwork

Mandara's logo is a **phoenix rising from a Mediterranean wave**, in violet, cyan and silver. Mandara Studio's app icon is the phoenix too. Login's app mark keeps the **Pharos Current** shoreline, its beacon turned into a dawn keyhole.

## App icons

| Preview | Files | Notes |
| --- | --- | --- |
| <img src="brand/mandara-128.png" width="64" alt="Mandara Shell"> | [1024 PNG master](brand/mandara-1024.png) · [512 PNG](brand/mandara-512.png) · [256 PNG](brand/mandara-256.png) · [128 PNG](brand/mandara-128.png) | A phoenix rising from a Mediterranean wave, in violet, cyan and silver |
| <img src="brand/mandara-128.png" width="64" alt="Mandara Studio"> | [Mandara Studio SVG](../packaging/org.mandara.studio.svg) (installed as `org.mandara.studio`) | The phoenix: the scalable icon wraps the 512 PNG |
| <img src="brand/mandara-login-128.png" width="64" alt="Mandara Login"> | [Mandara Login SVG](brand/mandara-login.svg) · [512 PNG](brand/mandara-login-512.png) · [256 PNG](brand/mandara-login-256.png) · [128 PNG](brand/mandara-login-128.png) | Montaza Twilight with a dawn keyhole |
| <img src="brand/mandara-banner-dark.webp" width="160" alt="Mandara banner"> | [Dark-theme banner](brand/mandara-banner-dark.webp) · [Light-theme banner](brand/mandara-banner-light.webp) (2560×800, transparent) | The README header: the phoenix in a soft bloom beside the Alexandria wordmark; GitHub shows the one matching the reader's theme |
| <img src="brand/mandara-symbolic.svg" width="48" alt="Symbolic phoenix"> | [Symbolic SVG](brand/mandara-symbolic.svg) | The phoenix in one colour (`currentColor`), transparent: panels and the login screen |

The Pages site uses the existing [128 px phoenix](brand/mandara-128.png) as
its favicon. Its [page colours](css/pages.css) follow the same light or dark
preference as the transparent banner, including the image background.
The [homepage styles](css/site.css) and [script](js/site.js) draw the
homepage in the shell's Material You language and palettes, set in
[Alexandria and JetBrains Mono](fonts/OFL.txt), self-hosted WOFF2 subsets under
the SIL Open Font License. Its pictures are light and dark pairs of the demo
screenshots in `docs/screenshots/`, and its footer draws the sea at El-Mandara
in the page's own palette. The site uses no outside images or fonts.
The [banner source](artwork/banner.html) renders at 1280×400 CSS pixels
with a scale factor of two and a transparent background. Run
`cargo xtask banners` (headless Chromium or `MANDARA_SITE_BROWSER`) after
the fonts and logo change; it writes lossless WebP so small lettering stays
clean. Pass `--check` in CI when a browser is available to catch stale exports.

## Plugins

The 89 artwork entries below cover 88 of Mandara’s 89 built-in plugins and the Moon phase example. Taskbar uses the pinned and running applications’ own icons. Each SVG has a 512-unit viewBox; each icon PNG is 256×256. Covers are 1600×900. Screenshot covers retain the supplied panel content and proportions; the other covers are illustrations.

| Preview | Files | Notes |
| --- | --- | --- |
| <img src="plugins/session/icon.png" width="40" alt="Session icon"> <img src="plugins/session/cover.png" width="128" alt="Session cover"> | **Session** · [SVG](plugins/session/icon.svg) · [256 PNG](plugins/session/icon.png) · [Cover](plugins/session/cover.png) | Corniche · illustration |
| <img src="plugins/launcher/icon.png" width="40" alt="Launcher icon"> <img src="plugins/launcher/cover.png" width="128" alt="Launcher cover"> | **Launcher** · [SVG](plugins/launcher/icon.svg) · [256 PNG](plugins/launcher/icon.png) · [Cover](plugins/launcher/cover.png) | Corniche · illustration |
| <img src="plugins/workspaces/icon.png" width="40" alt="Workspaces icon"> <img src="plugins/workspaces/cover.png" width="128" alt="Workspaces cover"> | **Workspaces** · [SVG](plugins/workspaces/icon.svg) · [256 PNG](plugins/workspaces/icon.png) · [Cover](plugins/workspaces/cover.png) | Corniche · illustration |
| <img src="plugins/active-window/icon.png" width="40" alt="Active window icon"> <img src="plugins/active-window/cover.png" width="128" alt="Active window cover"> | **Active window** · [SVG](plugins/active-window/icon.svg) · [256 PNG](plugins/active-window/icon.png) · [Cover](plugins/active-window/cover.png) | Corniche · illustration |
| <img src="plugins/clock/icon.png" width="40" alt="Clock icon"> <img src="plugins/clock/cover.png" width="128" alt="Clock cover"> | **Clock** · [SVG](plugins/clock/icon.svg) · [256 PNG](plugins/clock/icon.png) · [Cover](plugins/clock/cover.png) | Twilight · illustration |
| <img src="plugins/keyboard-layout/icon.png" width="40" alt="Keyboard layout icon"> <img src="plugins/keyboard-layout/cover.png" width="128" alt="Keyboard layout cover"> | **Keyboard layout** · [SVG](plugins/keyboard-layout/icon.svg) · [256 PNG](plugins/keyboard-layout/icon.png) · [Cover](plugins/keyboard-layout/cover.png) | Corniche · illustration |
| <img src="plugins/language/icon.png" width="40" alt="Language icon"> <img src="plugins/language/cover.png" width="128" alt="Language cover"> | **Language** · [SVG](plugins/language/icon.svg) · [256 PNG](plugins/language/icon.png) · [Cover](plugins/language/cover.png) | Corniche · real panel |
| <img src="plugins/media/icon.png" width="40" alt="Media icon"> <img src="plugins/media/cover.png" width="128" alt="Media cover"> | **Media** · [SVG](plugins/media/icon.svg) · [256 PNG](plugins/media/icon.png) · [Cover](plugins/media/cover.png) | Twilight · real panel |
| <img src="plugins/prayer-times/icon.png" width="40" alt="Prayer times icon"> <img src="plugins/prayer-times/cover.png" width="128" alt="Prayer times cover"> | **Prayer times** · [SVG](plugins/prayer-times/icon.svg) · [256 PNG](plugins/prayer-times/icon.png) · [Cover](plugins/prayer-times/cover.png) | Twilight · real panel |
| <img src="plugins/resources/icon.png" width="40" alt="Resources icon"> <img src="plugins/resources/cover.png" width="128" alt="Resources cover"> | **Resources** · [SVG](plugins/resources/icon.svg) · [256 PNG](plugins/resources/icon.png) · [Cover](plugins/resources/cover.png) | Obsidian · real panel |
| <img src="plugins/processes/icon.png" width="40" alt="Process hunter icon"> <img src="plugins/processes/cover.png" width="128" alt="Process hunter cover"> | **Process hunter** · [SVG](plugins/processes/icon.svg) · [256 PNG](plugins/processes/icon.png) · [Cover](plugins/processes/cover.png) | Obsidian · real panel |
| <img src="plugins/network/icon.png" width="40" alt="Network icon"> <img src="plugins/network/cover.png" width="128" alt="Network cover"> | **Network** · [SVG](plugins/network/icon.svg) · [256 PNG](plugins/network/icon.png) · [Cover](plugins/network/cover.png) | Corniche · illustration |
| <img src="plugins/bluetooth/icon.png" width="40" alt="Bluetooth icon"> <img src="plugins/bluetooth/cover.png" width="128" alt="Bluetooth cover"> | **Bluetooth** · [SVG](plugins/bluetooth/icon.svg) · [256 PNG](plugins/bluetooth/icon.png) · [Cover](plugins/bluetooth/cover.png) | Corniche · real panel |
| <img src="plugins/audio/icon.png" width="40" alt="Audio icon"> <img src="plugins/audio/cover.png" width="128" alt="Audio cover"> | **Audio** · [SVG](plugins/audio/icon.svg) · [256 PNG](plugins/audio/icon.png) · [Cover](plugins/audio/cover.png) | Twilight · real panel |
| <img src="plugins/quick-settings/icon.png" width="40" alt="Quick settings icon"> <img src="plugins/quick-settings/cover.png" width="128" alt="Quick settings cover"> | **Quick settings** · [SVG](plugins/quick-settings/icon.svg) · [256 PNG](plugins/quick-settings/icon.png) · [Cover](plugins/quick-settings/cover.png) | Obsidian · illustration |
| <img src="plugins/screenshot/icon.png" width="40" alt="Screenshot icon"> <img src="plugins/screenshot/cover.png" width="128" alt="Screenshot cover"> | **Screenshot** · [SVG](plugins/screenshot/icon.svg) · [256 PNG](plugins/screenshot/icon.png) · [Cover](plugins/screenshot/cover.png) | Corniche · illustration |
| <img src="plugins/clipboard/icon.png" width="40" alt="Clipboard icon"> <img src="plugins/clipboard/cover.png" width="128" alt="Clipboard cover"> | **Clipboard** · [SVG](plugins/clipboard/icon.svg) · [256 PNG](plugins/clipboard/icon.png) · [Cover](plugins/clipboard/cover.png) | Obsidian · illustration |
| <img src="plugins/main-menu/icon.png" width="40" alt="Main menu icon"> <img src="plugins/main-menu/cover.png" width="128" alt="Main menu cover"> | **Main menu** · [SVG](plugins/main-menu/icon.svg) · [256 PNG](plugins/main-menu/icon.png) · [Cover](plugins/main-menu/cover.png) | Corniche · illustration |
| <img src="plugins/notifications/icon.png" width="40" alt="Notifications icon"> <img src="plugins/notifications/cover.png" width="128" alt="Notifications cover"> | **Notifications** · [SVG](plugins/notifications/icon.svg) · [256 PNG](plugins/notifications/icon.png) · [Cover](plugins/notifications/cover.png) | Twilight · real panel |
| <img src="plugins/todo/icon.png" width="40" alt="To-do icon"> <img src="plugins/todo/cover.png" width="128" alt="To-do cover"> | **To-do** · [SVG](plugins/todo/icon.svg) · [256 PNG](plugins/todo/icon.png) · [Cover](plugins/todo/cover.png) | Obsidian · illustration |
| <img src="plugins/notes/icon.png" width="40" alt="Notes icon"> <img src="plugins/notes/cover.png" width="128" alt="Notes cover"> | **Notes** · [SVG](plugins/notes/icon.svg) · [256 PNG](plugins/notes/icon.png) · [Cover](plugins/notes/cover.png) | Twilight · illustration |
| <img src="plugins/pomodoro/icon.png" width="40" alt="Pomodoro icon"> <img src="plugins/pomodoro/cover.png" width="128" alt="Pomodoro cover"> | **Pomodoro** · [SVG](plugins/pomodoro/icon.svg) · [256 PNG](plugins/pomodoro/icon.png) · [Cover](plugins/pomodoro/cover.png) | Twilight · real panel |
| <img src="plugins/weather/icon.png" width="40" alt="Weather icon"> <img src="plugins/weather/cover.png" width="128" alt="Weather cover"> | **Weather** · [SVG](plugins/weather/icon.svg) · [256 PNG](plugins/weather/icon.png) · [Cover](plugins/weather/cover.png) | Corniche · real panel |
| <img src="plugins/wallpaper/icon.png" width="40" alt="Wallpaper icon"> <img src="plugins/wallpaper/cover.png" width="128" alt="Wallpaper cover"> | **Wallpaper** · [SVG](plugins/wallpaper/icon.svg) · [256 PNG](plugins/wallpaper/icon.png) · [Cover](plugins/wallpaper/cover.png) | Corniche · illustration |
| <img src="plugins/moon-phase/icon.png" width="40" alt="Moon phase icon"> <img src="plugins/moon-phase/cover.png" width="128" alt="Moon phase cover"> | **Moon phase** · [SVG](plugins/moon-phase/icon.svg) · [256 PNG](plugins/moon-phase/icon.png) · [Cover](plugins/moon-phase/cover.png) | Twilight · illustration |
| <img src="plugins/color-picker/icon.png" width="40" alt="Color picker icon"> <img src="plugins/color-picker/cover.png" width="128" alt="Color picker cover"> | **Color picker** · [SVG](plugins/color-picker/icon.svg) · [256 PNG](plugins/color-picker/icon.png) · [Cover](plugins/color-picker/cover.png) | Twilight · real panel |
| <img src="plugins/soundscapes/icon.png" width="40" alt="Soundscapes icon"> <img src="plugins/soundscapes/cover.png" width="128" alt="Soundscapes cover"> | **Soundscapes** · [SVG](plugins/soundscapes/icon.svg) · [256 PNG](plugins/soundscapes/icon.png) · [Cover](plugins/soundscapes/cover.png) | Twilight · real panel (paused) |
| <img src="plugins/radio/icon.png" width="40" alt="Radio icon"> <img src="plugins/radio/cover.png" width="128" alt="Radio cover"> | **Radio** · [SVG](plugins/radio/icon.svg) · [256 PNG](plugins/radio/icon.png) · [Cover](plugins/radio/cover.png) | Twilight · illustration |
| <img src="plugins/world-clock/icon.png" width="40" alt="World clock icon"> <img src="plugins/world-clock/cover.png" width="128" alt="World clock cover"> | **World clock** · [SVG](plugins/world-clock/icon.svg) · [256 PNG](plugins/world-clock/icon.png) · [Cover](plugins/world-clock/cover.png) | Twilight · real panel |
| <img src="plugins/net-speed/icon.png" width="40" alt="Network speed icon"> <img src="plugins/net-speed/cover.png" width="128" alt="Network speed cover"> | **Network speed** · [SVG](plugins/net-speed/icon.svg) · [256 PNG](plugins/net-speed/icon.png) · [Cover](plugins/net-speed/cover.png) | Corniche · real panel (IP addresses blurred) |
| <img src="plugins/authenticator/icon.png" width="40" alt="Authenticator icon"> <img src="plugins/authenticator/cover.png" width="128" alt="Authenticator cover"> | **Authenticator** · [SVG](plugins/authenticator/icon.svg) · [256 PNG](plugins/authenticator/icon.png) · [Cover](plugins/authenticator/cover.png) | Obsidian · real panel (demo accounts) |
| <img src="plugins/drives/icon.png" width="40" alt="Drives icon"> <img src="plugins/drives/cover.png" width="128" alt="Drives cover"> | **Drives** · [SVG](plugins/drives/icon.svg) · [256 PNG](plugins/drives/icon.png) · [Cover](plugins/drives/cover.png) | Obsidian · real panel |
| <img src="plugins/containers/icon.png" width="40" alt="Containers icon"> <img src="plugins/containers/cover.png" width="128" alt="Containers cover"> | **Containers** · [SVG](plugins/containers/icon.svg) · [256 PNG](plugins/containers/icon.png) · [Cover](plugins/containers/cover.png) | Obsidian · real panel (summary only) |
| <img src="plugins/services/icon.png" width="40" alt="Services icon"> <img src="plugins/services/cover.png" width="128" alt="Services cover"> | **Services** · [SVG](plugins/services/icon.svg) · [256 PNG](plugins/services/icon.png) · [Cover](plugins/services/cover.png) | Obsidian · real panel |
| <img src="plugins/power/icon.png" width="40" alt="Power icon"> <img src="plugins/power/cover.png" width="128" alt="Power cover"> | **Power** · [SVG](plugins/power/icon.svg) · [256 PNG](plugins/power/icon.png) · [Cover](plugins/power/cover.png) | Obsidian · real panel |
| <img src="plugins/updates/icon.png" width="40" alt="Updates icon"> <img src="plugins/updates/cover.png" width="128" alt="Updates cover"> | **Updates** · [SVG](plugins/updates/icon.svg) · [256 PNG](plugins/updates/icon.png) · [Cover](plugins/updates/cover.png) | Corniche · real panel |
| <img src="plugins/privacy/icon.png" width="40" alt="Privacy icon"> <img src="plugins/privacy/cover.png" width="128" alt="Privacy cover"> | **Privacy** · [SVG](plugins/privacy/icon.svg) · [256 PNG](plugins/privacy/icon.png) · [Cover](plugins/privacy/cover.png) | Obsidian · eye and pupil · illustration |
| <img src="plugins/tray/icon.png" width="40" alt="System tray icon"> <img src="plugins/tray/cover.png" width="128" alt="System tray cover"> | **System tray** · [SVG](plugins/tray/icon.svg) · [256 PNG](plugins/tray/icon.png) · [Cover](plugins/tray/cover.png) | Corniche · status lozenges · illustration |
| <img src="plugins/dock/icon.png" width="40" alt="Dock icon"> <img src="plugins/dock/cover.png" width="128" alt="Dock cover"> | **Dock** · [SVG](plugins/dock/icon.svg) · [256 PNG](plugins/dock/icon.png) · [Cover](plugins/dock/cover.png) | Corniche · raised app tiles and shelf · real dock capture |
| <img src="plugins/app-installer/icon.png" width="40" alt="App installer icon"> <img src="plugins/app-installer/cover.png" width="128" alt="App installer cover"> | **App installer** · [SVG](plugins/app-installer/icon.svg) · [256 PNG](plugins/app-installer/icon.png) · [Cover](plugins/app-installer/cover.png) | Obsidian · open package and download arrow · illustration |
| <img src="plugins/screen-time/icon.png" width="40" alt="Screen time icon"> <img src="plugins/screen-time/cover.png" width="128" alt="Screen time cover"> | **Screen time** · [SVG](plugins/screen-time/icon.svg) · [256 PNG](plugins/screen-time/icon.png) · [Cover](plugins/screen-time/cover.png) | Twilight · hourglass and warm sand · illustration |
| <img src="plugins/mini-stats/icon.png" width="40" alt="Mini stats icon"> <img src="plugins/mini-stats/cover.png" width="128" alt="Mini stats cover"> | **Mini stats** · [SVG](plugins/mini-stats/icon.svg) · [256 PNG](plugins/mini-stats/icon.png) · [Cover](plugins/mini-stats/cover.png) | Obsidian · compact gauges · illustration |
| <img src="plugins/wallpaper-generator/icon.png" width="40" alt="Wallpaper generator icon"> <img src="plugins/wallpaper-generator/cover.png" width="128" alt="Wallpaper generator cover"> | **Wallpaper generator** · [SVG](plugins/wallpaper-generator/icon.svg) · [256 PNG](plugins/wallpaper-generator/icon.png) · [Cover](plugins/wallpaper-generator/cover.png) | Corniche · sea-glass paintbrush and gold paint drop · illustration; art prepared ahead of plugin registration |
| <img src="plugins/wallpaper-depth/icon.png" width="40" alt="Wallpaper depth icon"> <img src="plugins/wallpaper-depth/cover.png" width="128" alt="Wallpaper depth cover"> | **Wallpaper depth** · [SVG](plugins/wallpaper-depth/icon.svg) · [256 PNG](plugins/wallpaper-depth/icon.png) · [Cover](plugins/wallpaper-depth/cover.png) | Corniche · a clock tucked behind a rocky coast · painted scene |
| <img src="plugins/wallhaven/icon.png" width="40" alt="Wallhaven icon"> <img src="plugins/wallhaven/cover.png" width="128" alt="Wallhaven cover"> | **Wallhaven** · [SVG](plugins/wallhaven/icon.svg) · [256 PNG](plugins/wallhaven/icon.png) · [Cover](plugins/wallhaven/cover.png) | Twilight · cream cloud with a gold download arrow · illustration |
| <img src="plugins/cursors/icon.png" width="40" alt="Cursor themes icon"> <img src="plugins/cursors/cover.png" width="128" alt="Cursor themes cover"> | **Cursor themes** · [SVG](plugins/cursors/icon.svg) · [256 PNG](plugins/cursors/icon.png) · [Cover](plugins/cursors/cover.png) | Obsidian · cream pointer with a gold click dot · illustration |
| <img src="plugins/icon-themes/icon.png" width="40" alt="Icon themes icon"> <img src="plugins/icon-themes/cover.png" width="128" alt="Icon themes cover"> | **Icon themes** · [SVG](plugins/icon-themes/icon.svg) · [256 PNG](plugins/icon-themes/icon.png) · [Cover](plugins/icon-themes/cover.png) | Corniche · cream square, circle, rounded diamond and folder in a 2×2 grid on amber · illustration |
| <img src="plugins/boot-look/icon.png" width="40" alt="Boot look icon"> <img src="plugins/boot-look/cover.png" width="128" alt="Boot look cover"> | **Boot look** · [SVG](plugins/boot-look/icon.svg) · [256 PNG](plugins/boot-look/icon.png) · [Cover](plugins/boot-look/cover.png) | Obsidian · copper monitor with a boot menu and a rising sun · illustration |
| <img src="plugins/sound-themes/icon.png" width="40" alt="Sound themes icon"> <img src="plugins/sound-themes/cover.png" width="128" alt="Sound themes cover"> | **Sound themes** · [SVG](plugins/sound-themes/icon.svg) · [256 PNG](plugins/sound-themes/icon.png) · [Cover](plugins/sound-themes/cover.png) | Twilight · cream tuning fork and sand tone dots · illustration |
| <img src="plugins/desktop-clocks/icon.png" width="40" alt="Desktop clocks icon"> <img src="plugins/desktop-clocks/cover.png" width="128" alt="Desktop clocks cover"> | **Desktop clocks** · [SVG](plugins/desktop-clocks/icon.svg) · [256 PNG](plugins/desktop-clocks/icon.png) · [Cover](plugins/desktop-clocks/cover.png) | Twilight · glass numerals and a dial on the sea · painted scene |
| <img src="plugins/desktop-monitor/icon.png" width="40" alt="System monitor icon"> <img src="plugins/desktop-monitor/cover.png" width="128" alt="System monitor cover"> | **System monitor** · [SVG](plugins/desktop-monitor/icon.svg) · [256 PNG](plugins/desktop-monitor/icon.png) · [Cover](plugins/desktop-monitor/cover.png) | Obsidian · glowing gauge rings · painted scene |
| <img src="plugins/desktop-decorations/icon.png" width="40" alt="Desktop decorations icon"> <img src="plugins/desktop-decorations/cover.png" width="128" alt="Desktop decorations cover"> | **Desktop decorations** · [SVG](plugins/desktop-decorations/icon.svg) · [256 PNG](plugins/desktop-decorations/icon.png) · [Cover](plugins/desktop-decorations/cover.png) | Twilight · a glass disc and ribbons over the water · painted scene |
| <img src="plugins/desktop-visualizers/icon.png" width="40" alt="Desktop visualizers icon"> <img src="plugins/desktop-visualizers/cover.png" width="128" alt="Desktop visualizers cover"> | **Desktop visualizers** · [SVG](plugins/desktop-visualizers/icon.svg) · [256 PNG](plugins/desktop-visualizers/icon.png) · [Cover](plugins/desktop-visualizers/cover.png) | Twilight · light bars rising from the sea · painted scene |
| <img src="plugins/desktop-now-playing/icon.png" width="40" alt="Now playing card icon"> <img src="plugins/desktop-now-playing/cover.png" width="128" alt="Now playing card cover"> | **Now playing card** · [SVG](plugins/desktop-now-playing/icon.svg) · [256 PNG](plugins/desktop-now-playing/icon.png) · [Cover](plugins/desktop-now-playing/cover.png) | Twilight · a record sliding from its sleeve · painted scene |
| <img src="plugins/desktop-calendar/icon.png" width="40" alt="Calendar card icon"> <img src="plugins/desktop-calendar/cover.png" width="128" alt="Calendar card cover"> | **Calendar card** · [SVG](plugins/desktop-calendar/icon.svg) · [256 PNG](plugins/desktop-calendar/icon.png) · [Cover](plugins/desktop-calendar/cover.png) | Corniche · a glass calendar page on the shore · painted scene |
| <img src="plugins/desktop-weather/icon.png" width="40" alt="Desktop weather icon"> <img src="plugins/desktop-weather/cover.png" width="128" alt="Desktop weather cover"> | **Desktop weather** · [SVG](plugins/desktop-weather/icon.svg) · [256 PNG](plugins/desktop-weather/icon.png) · [Cover](plugins/desktop-weather/cover.png) | Corniche · sun breaking through clouds over the bay · painted scene |
| <img src="plugins/desktop-world-clock/icon.png" width="40" alt="Desktop world clock icon"> <img src="plugins/desktop-world-clock/cover.png" width="128" alt="Desktop world clock cover"> | **Desktop world clock** · [SVG](plugins/desktop-world-clock/icon.svg) · [256 PNG](plugins/desktop-world-clock/icon.png) · [Cover](plugins/desktop-world-clock/cover.png) | Obsidian · a night globe ringed in light · painted scene |
| <img src="plugins/desktop-countdown/icon.png" width="40" alt="Countdown icon"> <img src="plugins/desktop-countdown/cover.png" width="128" alt="Countdown cover"> | **Countdown** · [SVG](plugins/desktop-countdown/icon.svg) · [256 PNG](plugins/desktop-countdown/icon.png) · [Cover](plugins/desktop-countdown/cover.png) | Twilight · an hourglass in a ring of light · painted scene |
| <img src="plugins/desktop-productivity/icon.png" width="40" alt="Desktop productivity icon"> <img src="plugins/desktop-productivity/cover.png" width="128" alt="Desktop productivity cover"> | **Desktop productivity** · [SVG](plugins/desktop-productivity/icon.svg) · [256 PNG](plugins/desktop-productivity/icon.png) · [Cover](plugins/desktop-productivity/cover.png) | Corniche · a checklist and a sticky note in the shallows · painted scene |
| <img src="plugins/desktop-sky/icon.png" width="40" alt="Desktop sky icon"> <img src="plugins/desktop-sky/cover.png" width="128" alt="Desktop sky cover"> | **Desktop sky** · [SVG](plugins/desktop-sky/icon.svg) · [256 PNG](plugins/desktop-sky/icon.png) · [Cover](plugins/desktop-sky/cover.png) | Twilight · the sun on its arc and a crescent moon · painted scene |
| <img src="plugins/desktop-identity/icon.png" width="40" alt="Desktop shortcuts and you icon"> <img src="plugins/desktop-identity/cover.png" width="128" alt="Desktop shortcuts and you cover"> | **Desktop shortcuts and you** · [SVG](plugins/desktop-identity/icon.svg) · [256 PNG](plugins/desktop-identity/icon.png) · [Cover](plugins/desktop-identity/cover.png) | Obsidian · a profile and glass tiles · painted scene |
| <img src="plugins/desktop-fun/icon.png" width="40" alt="Desktop fun icon"> <img src="plugins/desktop-fun/cover.png" width="128" alt="Desktop fun cover"> | **Desktop fun** · [SVG](plugins/desktop-fun/icon.svg) · [256 PNG](plugins/desktop-fun/icon.png) · [Cover](plugins/desktop-fun/cover.png) | Corniche · bubbles and a polaroid on the beach · painted scene |
| <img src="plugins/desktop-info/icon.png" width="40" alt="Desktop info icon"> <img src="plugins/desktop-info/cover.png" width="128" alt="Desktop info cover"> | **Desktop info** · [SVG](plugins/desktop-info/icon.svg) · [256 PNG](plugins/desktop-info/icon.png) · [Cover](plugins/desktop-info/cover.png) | Twilight · glass info cards on the water · painted scene |
| <img src="plugins/ports/icon.png" width="40" alt="Listening ports icon"> <img src="plugins/ports/cover.png" width="128" alt="Listening ports cover"> | **Listening ports** · [SVG](plugins/ports/icon.svg) · [256 PNG](plugins/ports/icon.png) · [Cover](plugins/ports/cover.png) | Obsidian · illustration |
| <img src="plugins/git-repos/icon.png" width="40" alt="Git repositories icon"> <img src="plugins/git-repos/cover.png" width="128" alt="Git repositories cover"> | **Git repositories** · [SVG](plugins/git-repos/icon.svg) · [256 PNG](plugins/git-repos/icon.png) · [Cover](plugins/git-repos/cover.png) | Obsidian · illustration |
| <img src="plugins/ci/icon.png" width="40" alt="CI status icon"> <img src="plugins/ci/cover.png" width="128" alt="CI status cover"> | **CI status** · [SVG](plugins/ci/icon.svg) · [256 PNG](plugins/ci/icon.png) · [Cover](plugins/ci/cover.png) | Corniche · illustration |
| <img src="plugins/crashes/icon.png" width="40" alt="Crash reports icon"> <img src="plugins/crashes/cover.png" width="128" alt="Crash reports cover"> | **Crash reports** · [SVG](plugins/crashes/icon.svg) · [256 PNG](plugins/crashes/icon.png) · [Cover](plugins/crashes/cover.png) | Obsidian · illustration |
| <img src="plugins/tailscale/icon.png" width="40" alt="Tailscale icon"> <img src="plugins/tailscale/cover.png" width="128" alt="Tailscale cover"> | **Tailscale** · [SVG](plugins/tailscale/icon.svg) · [256 PNG](plugins/tailscale/icon.png) · [Cover](plugins/tailscale/cover.png) | Corniche · illustration |
| <img src="plugins/uptime/icon.png" width="40" alt="Uptime monitor icon"> <img src="plugins/uptime/cover.png" width="128" alt="Uptime monitor cover"> | **Uptime monitor** · [SVG](plugins/uptime/icon.svg) · [256 PNG](plugins/uptime/icon.png) · [Cover](plugins/uptime/cover.png) | Corniche · illustration |
| <img src="plugins/local-ai/icon.png" width="40" alt="Local AI icon"> <img src="plugins/local-ai/cover.png" width="128" alt="Local AI cover"> | **Local AI** · [SVG](plugins/local-ai/icon.svg) · [256 PNG](plugins/local-ai/icon.png) · [Cover](plugins/local-ai/cover.png) | Twilight · illustration |
| <img src="plugins/gpui-universe/icon.png" width="40" alt="GPUI Universe icon"> <img src="plugins/gpui-universe/cover.png" width="128" alt="GPUI Universe cover"> | **GPUI Universe** · [SVG](plugins/gpui-universe/icon.svg) · [256 PNG](plugins/gpui-universe/icon.png) · [Cover](plugins/gpui-universe/cover.png) | Twilight · illustration |
| <img src="plugins/share/icon.png" width="40" alt="Share to phone icon"> <img src="plugins/share/cover.png" width="128" alt="Share to phone cover"> | **Share to phone** · [SVG](plugins/share/icon.svg) · [256 PNG](plugins/share/icon.png) · [Cover](plugins/share/cover.png) | Twilight · illustration |
| <img src="plugins/keybinds/icon.png" width="40" alt="Shortcuts cheatsheet icon"> <img src="plugins/keybinds/cover.png" width="128" alt="Shortcuts cheatsheet cover"> | **Shortcuts cheatsheet** · [SVG](plugins/keybinds/icon.svg) · [256 PNG](plugins/keybinds/icon.png) · [Cover](plugins/keybinds/cover.png) | Corniche · illustration |
| <img src="plugins/progress/icon.png" width="40" alt="Task progress icon"> <img src="plugins/progress/cover.png" width="128" alt="Task progress cover"> | **Task progress** · [SVG](plugins/progress/icon.svg) · [256 PNG](plugins/progress/icon.png) · [Cover](plugins/progress/cover.png) | Obsidian · illustration |
| <img src="plugins/breaks/icon.png" width="40" alt="Eye breaks icon"> <img src="plugins/breaks/cover.png" width="128" alt="Eye breaks cover"> | **Eye breaks** · [SVG](plugins/breaks/icon.svg) · [256 PNG](plugins/breaks/icon.png) · [Cover](plugins/breaks/cover.png) | Twilight · illustration |
| <img src="plugins/presentation/icon.png" width="40" alt="Presentation mode icon"> <img src="plugins/presentation/cover.png" width="128" alt="Presentation mode cover"> | **Presentation mode** · [SVG](plugins/presentation/icon.svg) · [256 PNG](plugins/presentation/icon.png) · [Cover](plugins/presentation/cover.png) | Twilight · illustration |
| <img src="plugins/jannah/icon.png" width="40" alt="Jannah icon"> <img src="plugins/jannah/cover.png" width="128" alt="Jannah cover"> | **Jannah** · [SVG](plugins/jannah/icon.svg) · [256 PNG](plugins/jannah/icon.png) · [Cover](plugins/jannah/cover.png) | Twilight · pointed arch and gold eight-pointed star · illustration |
| <img src="plugins/quran/icon.png" width="40" alt="Qur'an icon"> <img src="plugins/quran/cover.png" width="128" alt="Qur'an cover"> | **Qur'an** · [SVG](plugins/quran/icon.svg) · [256 PNG](plugins/quran/icon.png) · [Cover](plugins/quran/cover.png) | Twilight · open book on a gold rahle with an eight-pointed star · illustration |
| <img src="plugins/hadith/icon.png" width="40" alt="Hadith icon"> <img src="plugins/hadith/cover.png" width="128" alt="Hadith cover"> | **Hadith** · [SVG](plugins/hadith/icon.svg) · [256 PNG](plugins/hadith/icon.png) · [Cover](plugins/hadith/cover.png) | Corniche · bound manuscript with a gold cover medallion and page edge · illustration |
| <img src="plugins/translator/icon.png" width="40" alt="Translator icon"> <img src="plugins/translator/cover.png" width="128" alt="Translator cover"> | **Translator** · [SVG](plugins/translator/icon.svg) · [256 PNG](plugins/translator/icon.png) · [Cover](plugins/translator/cover.png) | Twilight · illustration |
| <img src="plugins/phone-connect/icon.png" width="40" alt="Phone Connect icon"> <img src="plugins/phone-connect/cover.png" width="128" alt="Phone Connect cover"> | **Phone Connect** · [SVG](plugins/phone-connect/icon.svg) · [256 PNG](plugins/phone-connect/icon.png) · [Cover](plugins/phone-connect/cover.png) | Corniche · illustration |
| <img src="plugins/feeds/icon.png" width="40" alt="Feeds icon"> <img src="plugins/feeds/cover.png" width="128" alt="Feeds cover"> | **Feeds** · [SVG](plugins/feeds/icon.svg) · [256 PNG](plugins/feeds/icon.png) · [Cover](plugins/feeds/cover.png) | Obsidian · illustration |
| <img src="plugins/reddit/icon.png" width="40" alt="Reddit icon"> <img src="plugins/reddit/cover.png" width="128" alt="Reddit cover"> | **Reddit** · [SVG](plugins/reddit/icon.svg) · [256 PNG](plugins/reddit/icon.png) · [Cover](plugins/reddit/cover.png) | Corniche · threaded conversation with a gold upvote arrow · illustration |
| <img src="plugins/stash/icon.png" width="40" alt="Stash icon"> <img src="plugins/stash/cover.png" width="128" alt="Stash cover"> | **Stash** · [SVG](plugins/stash/icon.svg) · [256 PNG](plugins/stash/icon.png) · [Cover](plugins/stash/cover.png) | Corniche · a floating tray with a document and a picture, a card dropping in on a gold arc · illustration |
| <img src="plugins/home-assistant/icon.png" width="40" alt="Home Assistant icon"> <img src="plugins/home-assistant/cover.png" width="128" alt="Home Assistant cover"> | **Home Assistant** · [SVG](plugins/home-assistant/icon.svg) · [256 PNG](plugins/home-assistant/icon.png) · [Cover](plugins/home-assistant/cover.png) | Corniche · illustration |
| <img src="plugins/sudoku/icon.png" width="40" alt="Sudoku icon"> <img src="plugins/sudoku/cover.png" width="128" alt="Sudoku cover"> | **Sudoku** · [SVG](plugins/sudoku/icon.svg) · [256 PNG](plugins/sudoku/icon.png) · [Cover](plugins/sudoku/cover.png) | Obsidian · cream puzzle lattice and gold selected cell · illustration |
| <img src="plugins/2048/icon.png" width="40" alt="2048 icon"> <img src="plugins/2048/cover.png" width="128" alt="2048 cover"> | **2048** · [SVG](plugins/2048/icon.svg) · [256 PNG](plugins/2048/icon.png) · [Cover](plugins/2048/cover.png) | Twilight · sliding tiles and a gold merged tile · illustration |
| <img src="plugins/backups/icon.png" width="40" alt="Backups icon"> <img src="plugins/backups/cover.png" width="128" alt="Backups cover"> | **Backups** · [SVG](plugins/backups/icon.svg) · [256 PNG](plugins/backups/icon.png) · [Cover](plugins/backups/cover.png) | Obsidian · layered archive and a gold return arc · illustration |
| <img src="plugins/app-permissions/icon.png" width="40" alt="App permissions icon"> <img src="plugins/app-permissions/cover.png" width="128" alt="App permissions cover"> | **App permissions** · [SVG](plugins/app-permissions/icon.svg) · [256 PNG](plugins/app-permissions/icon.png) · [Cover](plugins/app-permissions/cover.png) | Corniche · access grid and a key · illustration |

## Launcher alternatives

Studio → Launcher → Button icon includes thirteen colour SVG alternatives.
They keep their original gradients, render at the display scale and decode only
when drawn.

| Icon | Source |
| --- | --- |
| Amethyst medallion | [SVG](launcher-icons/amethyst-medallion.svg) |
| Blue whorl | [SVG](launcher-icons/blue-whorl.svg) |
| Coral knot | [SVG](launcher-icons/coral-knot.svg) |
| Golden rosette | [SVG](launcher-icons/golden-rosette.svg) |
| Golden sunwheel | [SVG](launcher-icons/golden-sunwheel.svg) |
| Leaf pinwheel | [SVG](launcher-icons/leaf-pinwheel.svg) |
| Lilac lattice | [SVG](launcher-icons/lilac-lattice.svg) |
| Pink rosette | [SVG](launcher-icons/pink-rosette.svg) |
| Scarlet quatrefoil | [SVG](launcher-icons/scarlet-quatrefoil.svg) |
| Teal hourglass | [SVG](launcher-icons/teal-hourglass.svg) |
| Turquoise weave | [SVG](launcher-icons/turquoise-weave.svg) |
| Violet clover | [SVG](launcher-icons/violet-clover.svg) |
| Violet woven diamond | [SVG](launcher-icons/violet-woven-diamond.svg) |

## Palette and grid

| Palette | sRGB anchors | Equivalent OKLCH anchors (L C h) |
| --- | --- | --- |
| Mandara Corniche | Blue `#103C63` · sea glass `#40C8BD` · limestone `#FFE4AB` | `0.348 0.083 249.4` · `0.758 0.116 187.2` · `0.928 0.079 85.5` |
| Montaza Twilight | Indigo `#30265E` · violet `#7063B5` · coral `#EE9182` | `0.313 0.096 287.7` · `0.549 0.125 288.9` · `0.750 0.116 29.9` |
| Mandara Obsidian | Onyx `#101C23` · emerald `#185D54` · gold `#D9B774` | `0.219 0.022 234.7` · `0.434 0.068 182.5` · `0.794 0.094 83.5` |

SVGs store sRGB values for desktop renderer compatibility. Use the OKLCH anchors when extending the palette. Keep glyph contrast high and reserve warm sand for functional accents.

| Plugin category | Tile gradient | Plugins |
| --- | --- | --- |
| Navigation | `#103C63` → `#286B91` | Session, Launcher, Workspaces, Active window, Keyboard layout, Language, Main menu, System tray, Dock, CI status, Shortcuts cheatsheet |
| System | `#124D4B` → `#268878` | Resources, Process hunter, Quick settings, Drives, Power, Privacy, Mini stats, Task progress |
| Connections | `#125477` → `#329DA7` | Network, Bluetooth, Network speed, Tailscale, Uptime monitor |
| Media | `#40316F` → `#8666AA` | Media, Audio, Radio, Sound themes, Screenshot, Color picker, Local AI, Share to phone |
| Productivity | `#843D58` → `#C47268` | Clipboard, Notifications, To-do, Notes, Pomodoro, Authenticator, Screen time |
| Time | `#765323` → `#B78D47` | Clock, World clock |
| Sky | `#30265E` → `#7063B5` | Prayer times, Weather, Wallpaper, Moon phase, Soundscapes, Eye breaks, Presentation mode, Jannah |
| Reading | Qur'an: `#30265E` → `#7063B5`; Hadith: `#103C63` → `#286B91` | Qur'an, Hadith |
| Creation | `#185D54` → `#40C8BD` | Wallpaper generator |
| Games | Sudoku: `#19483E` → `#101C23`; 2048: `#543675` → `#25244A` | Sudoku, 2048 |
| Maintenance | `#14303A` → `#2F6C70` | Updates, Services, Containers, App installer, Listening ports, Git repositories, Crash reports |

- App tiles: 1024-unit square; tile inset 32, radius 216, primary shoreline stroke 88, rim 8. The main mark was checked at 16 px. Symbolic artwork fills its own 704-unit viewBox.
- Plugin tiles: 512-unit square; tile inset 16, radius 108, primary stroke 28. Use rounded caps and joins, a centered glyph around 112–400, cream `#FFF2D5`, and sand `#FFD58A`.
- Glass: one quiet diagonal gradient, a top-left highlight, a thin inner rim, and a translucent lower shoreline. Keep the glyph dominant. Language cards use simple letter-shaped paths; puzzle tiles use path-drawn numerals. Icons contain no text elements or borrowed project marks; Bluetooth uses two wireless peers.
- Covers: name at the upper left in Inter; a large icon; restrained thematic linework; a floating real panel where supplied. Preserve panel proportions and use a soft shadow. UI appears only in the 21 real captures linked through the catalog; captures never show private data (demo accounts, blurred addresses, or a crop to non-identifying parts). The dock retains its full transparent capture and source corner shape, with no desktop background. The other new covers use illustrations because no suitable isolated capture is available. The desktop widget plugins and Wallpaper depth have painted scenes of their own (`assets/artwork/scenes/`, the catalog's `scene`) behind the name and icon; screenshots of the widgets themselves are in [docs/desktop.md](../docs/desktop.md#desktop-widgets).
- The added cover motifs are `watch` (eye contours), `shelf` (dock rails), `package` (open carton), `hourglass`, `aurora` (flowing contours), `lattice` (a tilted puzzle box) and `slide` (spaced tiles and a merge arrow). System tray and Mini stats reuse `peers` and `bars` respectively. Mini stats is visible in Studio's uncategorized store group; the internal Compositor commands are hidden and have no marketplace art.
- Listening ports, Git repositories, CI status, Crash reports, Tailscale, Uptime monitor, Local AI, Share to phone, Shortcuts cheatsheet, Task progress, Eye breaks and Presentation mode reuse the existing motifs and palette backgrounds. Their covers are illustrations with no panel capture. Their glyph and motif notes are in `artwork/prompts.json`.
- Sudoku pairs the Obsidian background with the `lattice` motif and a deep emerald-to-onyx tile. Its cream puzzle box holds a path-drawn 9 and a gold selected cell. 2048 pairs the Twilight background with the `slide` motif and a dusk violet-to-indigo tile: three cream tiles lead into a larger gold tile with an indigo 8. Both covers are illustrations with no panel capture; glyph notes are in `artwork/prompts.json`.
- Jannah uses the Twilight background and existing `dawn` motif. Its cream pointed doorway frames a gold eight-pointed star and a soft glow, suggesting a gate opening onto light. The cover is an illustration with no panel capture; the glyph note is in `artwork/prompts.json`.
- Qur'an uses the Twilight background and existing `paper` motif: a cream open book rests on a gold X-shaped rahle beneath a small eight-pointed star. Hadith uses the Corniche background and existing `tiles` motif: a closed manuscript has a gold cover medallion and page edge. Both use broad contours that remain readable at 32 px, with no text, calligraphy or figures. Their covers are illustrations with no panel capture; glyph notes are in `artwork/prompts.json`.

## Promo film

The homepage hero's film (`index.html`, `.film`), 40 s at 1920×1080 and 60 fps, looping.

| Preview | File | Notes |
| --- | --- | --- |
| <img src="video/mandara-promo-poster.webp" width="128" alt="The film's first frame: Qaitbay Forest's big stacked clock over green glass ribbons"> | [WebM](video/mandara-promo.webm) | AV1 (SVT-AV1, 10-bit, CRF 28) with Opus 112 kbit/s; the page tries it first |
| — | [MP4](video/mandara-promo.mp4) | H.264 High (CRF 22) with AAC 128 kbit/s, `+faststart`; the fallback |
| — | [Poster frame](video/mandara-promo-poster.webp) | The film's first frame, so a poster swap is seamless |

How it is made, so it can be remade for a release:

- **Recording.** Only the headless sandbox, never a real session: `MANDARA_SANDBOX_RUNTIME=/tmp/mdr-promo WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128 SANDBOX_TZ=Asia/Tokyo cargo xtask sandbox up --bin <release build> --size 2880x1620 --scale 2 --studio-size 1240x700`, then `sandbox audio play` for the fictional tracks. Render on the discrete GPU (the integrated one drops frames at this size), and add `cursor_hide_timeout=1` to the sandbox's `config/mango/config.conf` (then `msg compositor dispatch reload_config`) so the pointer only shows while it moves. Each scene is recorded on its own with `wl-screenrec --no-cursor --low-power=off -b "24 MB" --codec hevc` on the sandbox's Wayland socket (damage-driven, so frames come at the display's 60 Hz while something moves), driven by timed `mandara msg` commands, `wtype` for typing (wait 200 ms after it starts: the first key after its keymap upload is lost) and `sandbox pointer` for Studio's click.
- **Scenes.** Wallpapers come from `msg wallgen generate` (liquid, low-poly and glass styles, seeds `0x41`–`0x55`). Looks (`look apply qaitbay-forest`, `anfushi-wave`, `night-frame`, each with its own wallpaper); the four `bar style`s; the launcher's *beacon* look with `music` and `=12*24+7` typed; `panel open media`, `panel open clock`, `sidebar toggle`; desktop widgets with the System monitor's GPU gauges (`MANDARA_RESOURCES_DEMO` readings) and `desktop widgets press … media:next`; Studio's Themes page switched to light, then to two themes with `theme set`; the Material You lock (`lock.design`, `lock --demo`) unlocked by typing. Run `look restore` and `bar style none` between scenes. No notifications, no personal data, no faith content.
- **Edit.** Every scene is cut to whole beats of a 120 BPM grid, framed (a gentle crop or push on the 2880×1620 frames), given an Alexandria caption pill and followed by an end card rendered frame by frame from HTML with headless Chromium. The last 0.3 s fade into the first frame, so the loop has no seam.
- **Music.** Original and fully synthesised: 20 bars of 120 BPM in D major (Bm–G–D–A), with a four-on-the-floor kick, claps, hats, a side-chained supersaw pad, a sub bass, a plucked arpeggio, a short lead hook, a riser into the end card and a swish on each cut, all built from oscillators and noise with no samples, then mixed to about −15 LUFS. The reverb tail wraps to the start so the music loops too.

## Sources and checks

| Preview | File | Notes |
| --- | --- | --- |
| <img src="artwork/corniche.png" width="128" alt="Corniche glass"> | [Corniche background](artwork/corniche.png) | Original generated sea-glass ribbons; RGB source |
| <img src="artwork/twilight.png" width="128" alt="Twilight glass"> | [Twilight background](artwork/twilight.png) | Original generated dusk arc and warm horizon; RGB source |
| <img src="artwork/obsidian.png" width="128" alt="Obsidian glass"> | [Obsidian background](artwork/obsidian.png) | Original generated emerald glass and gold caustic; RGB source |
| — | [Generation prompts and art notes](artwork/prompts.json) | Three original background prompts; glyph, motif and panel notes for the added plugins |
| — | [Cover catalog](catalog.json) | Names, palettes, motifs, angles, original panel paths and crop bounds |
| — | [Cover compositor](../xtask/src/art.rs) | `cargo xtask art --compose`: deterministic composition; NeuQuant 256-color PNG with Floyd–Steinberg dithering |
| — | [Artwork checks](../xtask/src/art.rs) | `cargo xtask art --check` (also `cargo test -p xtask`): brand and icon sources and exports, cover dimensions, budget and provenance, panel masks, motif renders, this file list and the embedded set |
| — | [Complete file list](FILES.txt) | Every file in this artwork delivery |

The backgrounds were generated separately with the built-in image generation tool. Icons and cover linework are hand-authored vectors. Screenshot sources stay in `../docs/screenshots/`; their interiors are preserved before final color optimization. Studio captures informed the family styling.

The whole pipeline is Rust (`xtask/src/art.rs`): SVGs render with [resvg](https://github.com/linebender/resvg), cover lettering is drawn with ab_glyph from the installed Inter font (`MANDARA_COVER_FONT` overrides), and covers are quantized to a 256-color palette with dithering. Icon PNGs are losslessly optimized.

## Embedded in the binary

`cargo xtask art` turns every built-in plugin's art into the compact set the shell and Studio embed, in [`crates/mandara-ui/assets/plugin-art/<id>/`](../crates/mandara-ui/assets/plugin-art): `icon.webp` (128 px, rendered from the SVG), `icon@2x.webp` (256 px) and `cover.jpg` (960×540, JPEG quality 82; lossless `cover.webp` when the cover has transparency), plus the generated `index.rs` table. The generated files are committed — they are build inputs. Example plugins in `plugins/examples/` ship their own `icon.png` / `cover.png` inside their package instead.

The embedded-art ceiling is **8,850,000 bytes (8.44 MiB)**, rounded to 50,000 bytes. Icons are embedded as pixel-exact lossless WebP and covers as 960×540 JPEG. The 88 artwork sets use **8,768,193 bytes (8.36 MiB)**, leaving **81,807 bytes (80 KiB)** of headroom. New artwork must fit this budget or raise it explicitly.

```sh
cargo xtask art --compose            # render source icons and compose covers (--only ID)
cargo xtask art --compose --out /tmp/mandara-covers  # preview covers without source changes
cargo xtask art                      # rebuild the embedded icons and covers
cargo xtask art --check              # validate everything
```
