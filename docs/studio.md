# Mandara Studio

Mandara Studio (`mandara studio`, app id `org.mandara.studio`) is the one
place where Mandara is configured. It runs as its own process, so its CPU and
memory never count against the shell, and every change is mirrored to the
running shell over IPC: drag a slider and the bar follows on the very next frame.
Settings never live in bar dropdowns. Pages decode their pictures (plugin
covers and icons, the login-screen preview, cursor previews) at the size they
are drawn and hand them back, textures included, when you leave the page.

Studio draws its own title bar. If KWin requires native window
decorations, Studio uses those controls so there is only one set of buttons.
Its last logical window size is remembered in
`$XDG_STATE_HOME/mandara/studio-ui.toml`, alongside its navigation choices.
The compositor still controls window placement and tiling.

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-home-light.webp"/><img src="screenshots/studio-home.webp" alt="Studio Home: a greeting over the wallpaper, live shell status, the theme with one-click switching, quick settings, recent changes and every page by group" width="100%"/></picture>
  <br/><sub><b>Home</b>: a widget dashboard with live shell status, the current theme and its one-click switches, quick settings and recent changes</sub>
</p>

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-themes-light.webp"/><img src="screenshots/studio-themes.webp" alt="Studio Themes: a live preview of the shell in the current theme with its palette and text contrast, the light / dark switch and the designed themes" width="100%"/></picture>
  <br/><sub><b>Themes</b>: a live preview of the shell in the current theme, its palette and contrast, light / dark, then the designed themes and wallpaper colors</sub>
</p>

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-looks-light.webp"/><img src="screenshots/studio-looks.webp" alt="The Looks tab: a large preview of a new Look with its bar and clock, its name, and more ideas, beside questions about feel, colors, bar and shapes" width="100%"/></picture>
  <br/><sub><b>Looks</b>: answer a few questions and get a new Look whenever you want one; nothing is saved until you press Save</sub>
</p>

<table>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-nav-light.webp"/><img src="screenshots/studio-nav.webp" alt="The grouped sidebar beside the Dock page and its tabs" width="100%"/></picture><br/><sub><b>Navigation</b>: grouped, collapsible, searchable</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-desktop-widgets-light.webp"/><img src="screenshots/studio-desktop-widgets.webp" alt="Desktop, Widgets tab: a live preview of the desktop beside the list of placed widgets, with the settings for all widgets below" width="100%"/></picture><br/><sub><b>Desktop</b>: the preview and your widgets</sub></td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-bar-light.webp"/><img src="screenshots/studio-bar.webp" alt="Bars, Items tab: the bar builder with the bar drawn on the screen, its edge, and its items in three lists" width="100%"/></picture><br/><sub><b>Bars</b>: build each bar in one place</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-plugins-light.webp"/><img src="screenshots/studio-plugins.webp" alt="Plugins → Installed: the Mandara plugins with on / off counts, filter chips and switches" width="100%"/></picture><br/><sub><b>Plugins → Installed</b></sub></td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-power-menu-light.webp"/><img src="screenshots/studio-power-menu.webp" alt="Power &amp; Idle, Session menu tab: the entries, with the menu drawn at the edge it opens from" width="100%"/></picture><br/><sub><b>Power &amp; Idle</b>: the session menu editor</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-about-light.webp"/><img src="screenshots/studio-about.webp" alt="About: the version, how many plugins, commands and languages are built in, and updates" width="100%"/></picture><br/><sub><b>About</b>: version and binary-patch updates</sub></td>
</tr>
<tr>
<td colspan="2" align="center"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-compositor-light.webp"/><img src="screenshots/studio-compositor.webp" alt="Compositor, Window rules tab: common rules to add, and a rule with one line per option and the compositors that have it" width="100%"/></picture><br/><sub><b>Compositor</b>: window rules, one line per option</sub></td>
</tr>
<tr>
<td colspan="2" align="center"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-home-ar-light.webp"/><img src="screenshots/studio-home-ar.webp" alt="العربية: right to left, «ستوديو المندرة»" width="100%"/></picture><br/><sub><b>العربية</b>: every page mirrored right to left, «ستوديو المندرة»</sub></td>
</tr>
</table>

Every setting is live: drag a slider and the bar changes on the very next frame. The
slider's handle and its value bubble follow the pointer on the next frame;
the setting is applied at most once a frame and saved to disk once it rests.
Changes that make the compositor re-tile your windows (the bar's height and
the space it reserves, compositor gaps and borders) wait until the slider
rests, so windows move once instead of on every step. Studio
opens on **Home**, a widget dashboard (a greeting over your wallpaper, live
shell CPU / memory / VRAM, the theme with one-click switching, quick toggles,
recent changes with Undo, and a card per group), and
its sidebar groups 34 pages into **Look & Feel**, **Desktop**, **System**,
**Security & Accounts**, **Extend** and **Mandara**: collapsible, searchable
across every setting, keyboard-driven (Ctrl+F, Alt+↑/↓) and mirrored for
Arabic, Persian and Urdu. Every page is responsive, from an icon rail and one column to
ultra-wide.

- **Look & Feel**: appearance and palette tuning, themes with live mock-ups,
  cursor and icon themes (download, preview, apply, or your own),
  templates (browse, review, import and edit app templates),
  wallpaper (per display, light / dark, slideshow, depth clock),
  typography, motion (spring tuning, reduce motion).
- **Desktop**: a drag-and-drop **bar builder** with one-click presets,
  bar behaviour, sidebar and hot corners, dock, launcher, Alt-Tab switcher,
  notifications (rules, quiet hours) and on-screen displays.
- **System**: displays and night light, audio (per-app mixer and outputs,
  device names, shell sounds), network (VPN, hotspot, saved networks,
  static IP) and Bluetooth pairing, power and idle (timeouts, battery
  alerts, power-menu editor, event hooks), input devices, keyboard
  shortcuts with conflict detection, date / time / location and calendars,
  default and startup apps.
- **Security & Accounts**: users (AccountsService, photos, passwords),
  Mandara Login with a live preview, the lock screen's look, privacy
  indicators and offline mode.
- **Extend**: a plugin store (featured hero, curated shelves, search,
  one-click Get / On, product pages, installed library, updates, the GitHub
  marketplace, a local authoring handbook and validator, per-plugin settings) and compositor control for
  MangoWM, Niri, Hyprland, Umbriel, Sway, scroll and River written to `~/.config/mandara/generated/*` (sent over River's protocol on River);
  **your own config only gets one include line** (with a backup).
- **Mandara**: language, profiles with undo / export / import, performance,
  maintenance (health checks, repair, factory reset) and about.

Open any page directly: `mandara studio displays`,
`mandara studio plugins --plugin weather --settings`.

Every page of the **Desktop** group, and the ones of **System** with settings of
their own, are split into tabs, as are Applications and Plugins: a few short groups at
a time, open from the start. A tab has a link of its own:
`mandara studio dock/appearance`, `launcher/search`,
`notifications/do-not-disturb`, `window-switcher/screen-time`,
`on-screen-displays/indicators`, `bars/presets`, `displays/night-light`,
`audio/devices`, `network/vpn`, `power/hooks`. Search results name the page,
the tab and the group a setting is in. A small number beside a tab counts what
it holds (your rules, folders, hooks, installed apps and plugins), in amber
when something waits for you, such as plugin updates. A page builds and reads
only the tab you have open.

**Bars** has eight tabs. Items, Presets, Layout, Appearance and Behaviour are
about one bar; Sidebars, Drop-down panels, and Edges & corners are about the
whole desktop. **Items** is the
bar builder: your bars in a row (a click picks the one the five tabs edit,
a drag reorders them, *Add bar* starts a new one; the first is the primary
bar), the picked bar drawn on a small screen with its items, then its name,
its edge, the arrows, *Duplicate*, *Remove* and its switch, its zones as
lists, and links to its other tabs that say what each is set to. With two or
more bars, the other four tabs start with a line to switch between them. The
*widget sidebar* is the panel that slides out with tabs and widgets; a
*regular sidebar* is a slim bar of items down a screen edge, like the top bar
standing on its side.
**Sidebars** sets up both: pick what each edge holds (nothing, a regular
sidebar or the widget sidebar), then switch between *Widget sidebar* and
*Regular sidebar* below, and between what it holds (*Tabs and widgets*, or
*Items*) and its *Settings*. Open it directly with `mandara studio bars --tab sidebars` or
`mandara msg studio bars/sidebars`; `bars/sidebars/side-bar` and
`bars/sidebars/sidebar` show the regular or the widget sidebar. The
older `bars/side-bars` and `bars/sidebar` links and the `mandara studio
sidebar` shortcut still lead there; `bars/bar` and `mandara studio bar` open
**Items**.
The configuration keys and saved bar profiles keep their existing format.

Studio uses the window it gets. On wide windows pages grow (up to about
1840 px), card grids gain columns, a page's settings groups sit in two
columns, and filter chips spread over the width in even rows; on narrow
windows the chips become a strip you scroll with the wheel, a drag or its
arrows. Text keeps a comfortable line length either way.

## Navigation

The sidebar starts with **Home**, then groups every page by what it shapes.
Groups collapse with a click on their header; Studio remembers which ones
you closed in `$XDG_STATE_HOME/mandara/studio-ui.toml` (not in
`config.toml`, so it isn't synced, exported or reset with your settings).
A collapsed group still shows the page you're on. The list is compact
enough to fit with every group open on a 1440 px tall screen, and it
scrolls when it doesn't. Every scrolling area (the sidebar, the page, long
lists and dialogs) has a slim overlay scroll bar on its end edge: it shows
while you scroll or point at the edge, widens under the pointer, can be
dragged or clicked to jump, and fades out after a moment (at once with
reduced motion). Under 900 px of window width it becomes an icon
rail. In Arabic, Persian and Urdu the whole frame mirrors: the sidebar moves to the right and
chevrons point the other way.

## Sections

Every page is a short list of collapsible sections: related settings sit
together (the bar's spacing, its screen frame, how panels animate; a
popup's look and what it shows). A closed section shows a one-line preview
of what's inside and how many settings it holds, or how many you've
changed, and its **Reset** works without opening it. The first settings
section on a page starts open, and every section of a page split into short
tabs (the Desktop and System groups); the long extras (designed themes, the tag
studio, each display's shell surfaces, sound previews) start closed.
**Expand all** / **Collapse all** sit next to the title of pages with
several sections, search results open everything, and Studio remembers
what you opened per page (in the same `studio-ui.toml`).

**Search** (top of the sidebar) looks through every setting of every page,
in English and in your language, and also finds pages by topic ("vpn",
"cursor", "autostart"). While you search, every group opens, each page shows
how many of its settings match, and pages without matches fade.

**Keyboard**

| Keys | Action |
|---|---|
| Ctrl+F · Ctrl+K | Focus search |
| Alt+↑ / Alt+↓ · Ctrl+PgUp / Ctrl+PgDn | Previous / next page, from anywhere |
| Ctrl+L | Focus the sidebar |
| ↑ / ↓ (sidebar focused) | Previous / next page |
| Home / End (sidebar focused) | Home / last page |
| ← / → (sidebar focused; mirrored in RTL) | Collapse / expand the current group |
| Enter · Space (sidebar focused) | Toggle the current group |
| Esc (sidebar focused) | Leave the sidebar |
| Tab · Shift+Tab | Next / previous switch, choice, button, slider or section header on the page (a ring shows which; the page scrolls to it) |
| Space · Enter (a switch, choice, button or section header focused) | Flip or press it, or open / close the section |
| ← / → · ↑ / ↓ (a slider focused; ← / → mirrored in RTL) | Step the slider |
| PgUp / PgDn · Home / End (a slider focused) | A tenth of its range · its ends |

<picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-nav-light.webp"/><img src="screenshots/studio-nav.webp" alt="The grouped sidebar beside the Dock page and its tabs"/></picture>

## Pages

### Home

The landing page, laid out like a widget dashboard:

* **Greeting** — good morning / afternoon / evening and today's date over
  your live wallpaper with an accent wash, the theme, mode and compositor,
  the version, and shortcuts to Themes, Wallpaper and Plugins.
* **Shell status** — running or not, live CPU (with the last minute as a
  sparkline), memory and video memory, sampled once a second only while Home
  is on screen, plus the compositor and how many plugins are on. The arrow
  opens Performance.
* **Theme** — a live mock of the shell in the current palette over your
  wallpaper, a sun / moon button that flips light and dark, and swatches of
  the designed themes: one click switches. *All themes* opens Themes.
* **Quick settings** — light / dark, bar style and contrast as choices, then
  night light and reduce motion as switches (one that can't apply in
  your setup says why).
* **Recent changes** — the newest edits made in Studio with how long ago and
  an Undo, your saved profiles and a button to Profiles & Backups.
* **Browse settings** — every page by group, one click each.

The two rows of widgets sit side by side on wide windows and stack on
narrow ones; everything mirrors for right-to-left languages.

### Look & feel

| Page | What it covers |
|---|---|
| **Themes** | Every color and shape choice on one page, in eight tabs: Colors & style, Looks, Studio, Components, Cursors, Icons, Boot and Sounds. **Colors & style** (the first) opens with the **design language** (Mandara, liquid glass or Material 3, each drawn over your wallpaper, the settings of the one in use under it) and a **live preview**: a large mock of the shell (bar, desktop clock, a panel, a media card and the dock) in the current palette over your wallpaper, beside the theme's name and description, its palette strip, the text contrast ratio and the light / dark switch. Then **Designed themes**: your own themes in the same kind of group, then every built-in one, as a compact row (a swatch of its surface and accents, its name and description, the active one checked, a mock of the shell in it on hover), or with **Show previews** as cards with a mock in the current mode, the other mode inset in its corner, a palette strip and its description. Then **Colors from your wallpaper**: on / off, the wallpaper, its lead colors and every Material You scheme style drawn as the palette it would make. The **Looks** tab (`mandara studio themes/looks`) starts with **Make a new look**: answer friendly questions (how your desktop should feel, which of 25 art styles you like, which **design language** to draw it in, which colors, light or dark, where the bar goes, what the desktop shows, the corners and the motion), each with *Surprise me*, or switch to **Style** and set the art style, hue, color strength, roundness, color scheme, bar, components, motion, display font, clock, ornaments and cards yourself. Each art style (liquid glass, art deco, comic book, zen, blueprint, mashrabiya, synthwave, bold tonal and more) brings clocks, dates, meters and drawn ornaments that belong together, and dresses every other surface to match, from the dock and the panels to the lock screen. In liquid glass it also picks a cast of glass (clear, frosted, a prism, milk or a lens) and clocks that let the light through; in Material 3, tonal plates, shaped clocks and connected buttons; so one art style has three ways to look. **What should it bring?** switches off what you don't want from it: *Drawn shapes*, *Desktop widgets* or *Bars*. Without its bars or its widgets, yours stay just as you have them, in the preview too; without drawn shapes it makes do with clocks and cards. The bar's items are drawn too: the launcher, workspaces, clock, sound, notifications and power button are always there, the tray, network, music and other everyday items nearly always, and tools like notes, timers and meters now and then (**Bar items** sets how many, **Other items** draws them again, and items you placed on the bar yourself stay). A large preview shows the result with its bar and its widgets as your desktop would draw them, *More ideas* shows others that fit the same answers, *New look* draws another one without end and *Previous* goes back. Every look comes with a two-word name that suits its colors; the arrows suggest another, or type your own. Nothing is saved until you press **Save**, and then **Rename** changes the name: *Try it on* only puts the look on your desktop, where it follows what you change, and *Put back* returns to what you had. A made look starts from a clear desktop: your own widgets are set aside while it is on and come back with your setup or any other look, unless you chose to keep them. Below it, the gallery: twenty built-in one-click looks — the six originals (Corniche Dusk, Pharos Ink, Montaza Crimson, Qaitbay Forest, Anfushi Wave, Night Frame), one on every bar style (Corniche Frame, Raml Line, Lighthouse Rail, Phosphor, Pharos Lantern, Stanley Arches, Souk Tiles, Sea Glass, Antoniadis Garden), Redmond (a Windows 11-style taskbar desktop), Cupertino (a macOS-style menu bar and dock), Library Desk, the cel-shaded comic Ink Rush and Zen — after your own, each bringing its own component designs (named on the Look, e.g. *Expressive components*, unless *Keep my component designs when changing looks* is on in the Components tab), as big cards with a live mock (the default) or, with **Show previews** off, as a compact list — a swatch of the look's palette, its name in its own display face and one line, the current one checked, the mock on hover (Studio remembers the choice in `studio-ui.toml`); a click saves your setup, swaps the desktop's clocks, monitors, decorations and cards for the look's own and sets the bar, colors, fonts and roundness together; your bar items and other widgets (notes, photos, weather…) stay. *Use my wallpaper's colors* keeps the look but takes the palette from your wallpaper, *Restore my look* brings your setup back (looks never touch the wallpaper). Change anything after applying a built-in look and it is kept as a look of yours (*‹Look› · Custom*, one per look per session); what you change while a look of your own is on is saved in that look; **Save as new Look** keeps your desktop as it is now, with or without a look on, and lets you name it right away, **Import a Look…** adds one from a file. Your looks sit in a group of their own, **Your looks**, before the ones that come with Mandara: fold it away, or put single looks away with the eye button and list them again with **Show hidden**. Their cards say which look they come from, with **Rename**, **Duplicate**, **Hide**, **Export** and **Delete** (click twice); every built-in card has **Export** (see [Your own Looks](configuration.md#your-own-looks)). The **Cursors** and **Icons** tabs (`themes/cursors`, `themes/icons`) hold the cursor and icon theme galleries (see *Cursor themes* and *Icon themes* below; while their opt-in plugin is off, each shows what it does with one button to switch it on). The **Components** tab (`mandara studio themes/components`) shapes the shell's controls. Studio follows them until you choose an independent Studio Look; **Studio design** below the component gallery then holds its own controls and frame settings. Every design tile has the same size (the name on one line, its description clamped to three lines), and the previews are still pictures or the real controls with nothing kept alive between visits. At the top, **Presets**: *Classic* (the default), *Material You*, *Expressive*, *Minimal*, *Brutalist soft*, *Glass* (glossy pills with a rim of light, round toggles, a thin-rail meter and squircle cards), *Hairline* (fine lines: underlined fields, tabs, a slim switch, thin rails and outlined cards), *Soft touch* (raised buttons and a slim switch with a raised knob over inset fields and cards), *Playful* (leaf buttons, bouncy toggles, dotted meters and mixed corners), *Blocks* (square buttons, squared switches, steps and crisp corners) and *Tonal* (morphing buttons and tiles, grouped rows, mixed icon badges, wavy meters and ripples), each a tile with a strip of its button, switch and meter on a card in its own corners and card style; a click sets every component design at once (corner size, shadows, panel edges, the slider handle and sliders as visualizers stay yours), and the one your designs match is marked *In use*. Then one card per component, each design drawn as the real control. **Sliders** shows the five designs of the thick volume, brightness and mixer sliders side by side, each drawn as a real slider you can drag to try (dragging never changes your setting; click a design's card to use it): *Classic* (the default: the fill, a small gap, an upright handle, then the rest of the track ending in a dot), *Continuous* (one track with a short grip inside the fill's end), *Pill* (a round knob on the fill's end that stretches into a pill while held), *Wavy* (the classic layout with a gentle wave along the fill that flows while you drag, still with reduced motion) and *Segmented* (ten rounded steps). Under them sits **Slider handle**: *Line* for the upright handle between a slider's fill and its track, or *None* for the fill's rounded end alone; it shapes every thin slider and the Classic, Continuous and Wavy designs, and says so while Pill or Segmented is picked. **Sliders as visualizers** (*Off*, *Progress sliders*, *Volume sliders*, *Both*; *Both* by default) makes the slider itself move with the music: the media player's track slider, the output's volume, or both; microphone, brightness and per-app sliders stay plain. A panel showing one leaves out its own visualizer and gives the space back; in silence, paused, muted or with reduced motion it is a plain slider. **Slider visualizer style** draws it as *Spectrum bars* or a *Wave*; **frame rate** (*Every screen refresh*, *60* or *30 frames a second*), **sensitivity** (how far quiet music moves it) and **smoothing** (how gently it falls back) tune it, and a preview under the rows shows your choices on sample movement. Thin sliders (Studio's rows and the shell's settings sliders) always keep the classic look. **Buttons** (the panels', sidebar's and main menu's text buttons, Studio's buttons and the round icon buttons; filled buttons stay the main action): *Classic* pills, *Square* (12 px corners), *Expressive* (round at rest, the corners spring to 8 px while pressed and back), *Cut* (corners cut at 45°), *Elevated* (a soft shadow that lifts on hover and settles while pressed; none while Shadows is off), *Glass* (pills with a soft sheen down the fill and a rim of light along the top) and *Leaf* (the leading top and trailing bottom corners round, the other two small, rounding out while pressed; mirrored right to left). **Toggles** (every switch, tray menus' check boxes and radio buttons, Studio's check boxes; flip the previews to try them): *Classic*, *Material* (an outlined track whose thumb grows and carries a check when on), *Expressive* (the thumb stretches as it slides, check boxes round into circles as they fill, the radio dot springs in), *Round*, *Slim* (a slim rail under a large raised knob that takes the accent when on; soft rounded check boxes) and *Squared* (a rounded-rectangle track and knob, crisp square check boxes). **Text fields** (every text field and the panels' search boxes; the previews are real fields): *Classic*, *Filled* (small top corners and an underline that thickens in the accent colour while focused), *Outlined* (the outline thickens while focused and the hint floats up into it once the field is focused or holds text), *Pill*, *Underline* (no box, only a hairline under the text that turns accent and thicker while focused) and *Inset* (a soft well sunk into its surface, with an accent ring while focused). **Chips and choices** (Studio's choices, the panels' segmented controls and filter chips): *Classic*, *Material* (an outlined group with fine dividers, the chosen option tinted) and *Connected* (separate buttons a hair apart with small inner corners; the chosen one fills and rounds fully) and *Tabs* (plain labels over a hairline, the chosen one in the accent with a bar under it). **Progress** (the panels' meters, progress rings, the OSD level, notification progress and Studio's progress bars): *Classic*, *Material* (a gap after the fill and a stop dot at the end; rings get a gap between fill and track), *Wavy* (the fill as a still wave inside the bar's own height, flat when nearly empty or full) *Segmented* (ten steps, twelve on a ring), *Dots* (a row of dots that light up one after another, sixteen round a ring) and *Thin rail* (the fill at full thickness over a hairline rail, or ring). **Card corners** (*Rounded*, *Asymmetric* with large leading-top and trailing-bottom corners, *Square*, *Squircle* with smooth continuous corners, *Cut*; squircle and cut cards are drawn row by row and clip their contents to the rounded rectangle inside them) and **Card style** (*Tonal*, *Raised* on a soft shadow, *Outlined*, *Inset*: sunk into the panel with a soft shade along the top) shape the cards in panels, the sidebar and Studio; Corner roundness under Fine-tune still sets their size. **Lists** (every list of rows in panels, and the notification history): *Classic* plain rows, *Grouped* (one block, large corners around it and small ones between its rows) and *Separated* (each row on a rounded plate of its own); rows keep their height in all three. **Tiles**: *Classic*, or *Morphing* quick settings tiles that are pills while off and square off as they go on. **Icon badges**, the plate behind icons at the head of panels, in rows and tiles, on notifications and on the filled on-screen display: *Classic*, *Circle*, *Squircle*, *Cookie*, *Flower*, *Sunny*, *Arch*, *Pill* or *Mixed*, which gives every icon a shape and a tone and never changes them. **Press feedback**: *Classic*, or a *Ripple* that spreads from where you press. Below the component cards, **Grain** gives Studio, cards, bars, the launcher and panels each their own fine texture (style, strength, size, contrast, colour; all off by default and bounded so they stay subtle, see [Surface grain](configuration.md#surface-grain)). Springs follow the animation speed and stop with reduced motion, and everything mirrors in right-to-left languages. Below them, under **Fine-tune**: automatic light / dark and its schedule, **Match the desktop** (the shell's light or dark becomes the desktop's preference, and the shell follows when that preference changes elsewhere), palette tuning (accent vividness, hue, lightness, specular rim), theme crossfade, style (corner roundness, shadows, panel edges, backdrop dim), **Ink** (ink outlines, hard shadow, a halftone or hatched shading texture and speech-bubble notifications, `[style.ink]`), icons and **Contrast** (standard, medium, or high for WCAG AAA). The **Boot** tab (`mandara studio themes/boot`; the opt-in *Boot look* plugin — switched off, the tab shows what it does and won't do and a Turn on button) restyles the boot menu and the splash: what this machine boots with, GRUB / rEFInd theme galleries or Limine looks in Mandara's themes, Plymouth splashes, and *Use my image* with a live preview of the boot screen; every apply shows its plan first and can be restored ([Boot look](boot-look.md)). `mandara studio appearance` and `mandara studio looks` still open it. |
| **Wallpaper** | Opens on the **Wallpaper** tab, always: the wallpaper on your desktop shown large at its own shape, with its file name, resolution and aspect, size, folder (click to open it), its colours as the theme engine reads them (*Use for my theme* turns on Match colors) and quick actions (*Change folder*, *Open folder*, *Surprise me*, *Show on the login screen*). Below it, **In this folder**: every image and video in your wallpaper folder as a grid of cached thumbnails, decoded at the size they're drawn and loaded one page at a time (it opens on the page with your wallpaper, which is marked *Current*). Click a wallpaper or move with the arrow keys, Home / End and Page Up / Down and press Enter to switch (with the desktop's transition); filter by name; hover a tile and press **+** to add it to the slideshow playlist. The picker's settings follow, and while the generator or Wallhaven plugins are off, one-line cards offer them. **Slideshow**: an on / off switch with the next change's time (or why it's paused), *Previous* and *Next wallpaper*, interval presets from 5 minutes to a day plus *Custom* (`45`, `90m`, `2h`, `1d`, up to a week) and the order (shuffle without repeats, random, by name, newest first); then folds for the **source** (your wallpaper folder, another folder, all sub-folders, separate light- and dark-theme folders, or the **playlist**, shown as thumbnails with remove buttons), **when to change** (at login, pause during fullscreen / on battery / while locked, only between two times), the **slideshow transition** (the desktop's, or fade / wipe / grow / none with its own length) and **displays** (the same wallpaper everywhere or a different one on each display). A fixed light or dark wallpaper, which would hide the slideshow in that mode, is pointed out with a button to clear it. **Fit & effects**: drawing the wallpaper, crossfade, fill mode and colour, transition, sharing with the login screen, light / dark wallpapers, video wallpapers (codec, VA-API or software decode, pause behind windows / on battery, frame-rate limit, first frame only) and the depth clock: the depth effect, how the subject is found (Hand-tuned or Model), the model's automatic split or Clock depth slider, Download, Regenerate and Place the clock; any new wallpaper setting lands here unless another tab claims it. **Generator** (with the wallpaper generator plugin on): a large live preview of the recipe (re-rendered off the UI thread as you drag, the last picture kept until the next is ready), the seed (shuffle, lock, *Surprise me*), five clickable **variations**, light / dark, the size (1080p to 8K, ultrawide, portrait or *Match display*) and format (WebP, PNG, JPEG, each with its expected file size), **Generate wallpaper** and **Generate loop** (seconds, fps) with progress and cancel, then the result with *Set as wallpaper*, *Show in folder* and *Remix*. Below: a **style gallery** previewing your palette and seed, the **palette** tiles (curated, *Match theme*, *Custom* with 2–8 hex stops), **Fine-tune** sliders built from the engine's parameters (the style's own, then tone, light, texture and layout, each group with a reset), **Recent** generated files (Remix, Set, Delete twice to confirm) and the opt-in **schedule** (interval, what to make, still or loop, keep N, apply, next run). **Online** (with the opt-in **Wallhaven** plugin on): *Browse in the picker*, the default search and sort order; off, the picker has no Wallhaven source. `mandara studio wallpaper --tab slideshow` opens a tab directly. |
| **Desktop** | Three tabs. **Widgets**: **Edit on desktop**, then the widgets (clocks incl. the depth clock, system monitor, decorations, plane visualizer: add from the gallery, one tile per family of look-alike widgets, then pick its **Style** — a new widget starts in front of the wallpaper's subject on a free spot, and a tile already on the desktop is ticked and selects it instead of adding a copy — drag on the live preview, style each one; repeats are numbered, *Remove duplicates* takes exact copies away). **Cards & visualizers**: now playing, calendar, glowing wave, framed bars, mirrored bars: on / off and where each sits (nine anchors; top or bottom edge for the strips); each lives on its own small surface only while it shows. **Context menu**: the desktop's right-click menu drawn live as the shell draws it (point at an item to light it, at Add widget for its shelves and at a shelf for its widgets, **Replay** for the bloom), then its settings — **Style** (*Ring* or *Classic list*), **Labels** (*In the middle*, *Beside the ring*, *Always*), **Open with** (*Click or drag*, *Click*, *Press, drag and release*), **Add widget opens** (*When pointed at*, *When clicked*), **Ring size**, **Item size**, **Glass opacity**, **Animation** (*Follow Motion* or *Its own speed*) and **Animation speed** — and **Items**: switch each on or off, move it up or down (the first sits at the top of the ring), *Default items*, and **Add an item of your own**: a name, an icon and a program with its arguments, run directly, never through a shell. `mandara studio desktop` opens the page, `desktop/widgets`, `desktop/cards` and `desktop/context-menu` a tab, `desktop/widgets/<id>` a widget's settings; the former `desktop-widgets` links still work. |
| **Typography** | Two tabs, *Fonts in use* and *Font library* ([what it does](configuration.md#font-library)). *Fonts in use* opens with a live specimen of the four families (interface, display, Arabic, monospace), each drawn in its own face at the chosen weight and size. Then interface, display, Arabic and monospace fonts, size and weight, a weight and size of their own for large titles and numbers; a font per surface (bar, panels & plugins, desktop widgets, lock screen and its clock, Studio). Every font button opens a floating, searchable list of installed fonts, each in its own face, under the button (or above it near the bottom of the window) without moving anything around it: type to search, Up / Down, Page Up / Page Down, Home / End and Enter to pick, Esc or a click elsewhere to close; any typed name works too (*Use “…”*). Belongs to the Typography plugin (on by default): switched off, the fonts in use keep applying and show under its offer, while the settings and automatic System font sync wait for it (a sync already waiting or under way stops before its next group of targets: Fontconfig with browsers and Flatpak apps, then GTK, Qt and KDE; a group it has started finishes, every Flatpak app's drop-in included; a restore of fonts it set, for sync switched off or a target deselected, runs to its end once it has started and otherwise waits for the next one; `mandara msg fonts sync` still syncs on demand). When Fontconfig's folder in your home is owned by root, the page offers **Grant & apply** (or **Remove drop-in**) whether the plugin is on or off, so a `fonts sync` that needs permission can always finish. The one exception is a drop-in at Mandara's file name that Mandara didn't write: the page says it's kept and asks you to move or rename it, with neither button. |
| **Motion** | [Twelve presets as tiles with a line on how each feels (point at one to preview it), a replayable preview of the spring and choreography, stiffness, damping, mass, animation speed, choreography (entrance, cascade, liquid stretch, parallax), intensity, system reduced-motion preference and per-surface transition speeds](motion.md). Belongs to the Motion plugin (on by default): switched off, the motion in use keeps applying, the page offers the plugin and keeps the accessibility switches, the dock's animations and the window animation style and speed. A shell still running from before Motion was a plugin keeps answering the preset commands; the page says so and offers **Restart shell**. |

### Studio’s own look

Open **Themes → Studio** (`mandara studio themes/studio`) to change the
window, sidebar and controls together. Its nine presets cover different
layouts and materials:

| Look | Character |
|---|---|
| Mandara | Coastal glass and soft cards |
| Cupertino Glass | A quiet inset sidebar and compact traffic-light controls |
| Yaru | Warm surfaces and orange accents |
| GTK | A plain header and restrained, boxed controls |
| Arcade | A cut-corner frame and bright green accents |
| Comic | Bold ink, paper panels and rounded controls |
| Paper | Soft neutral colours, serif headings and mixed corners |
| Telemetry | Cyan accents and navigation on the reading-end side |
| Terminal | Monospace type, square controls and green accents |

The chosen Studio Look keeps its own palette, fonts, component designs,
motion and window measurements across desktop Look changes and restarts.
**Light** and **Dark** affect Studio only. Under **Themes → Components →
Studio design**, refine its frame, sidebar, controls, typography and palette.
A changed preset is marked **Customized**; **Reapply preset** restores its
recipe. **Follow the shell** returns to the shared desktop appearance.
Accessibility preferences still apply. When the compositor supplies native
window decorations, title-bar settings are locked with that explanation.
The window name appears once, in the title bar; the sidebar starts with
search and navigation.
**Window inset** adds space inside the painted frame. The frame reaches the
native window edge, and dialogs share its clipping, so inset and shaped Looks
do not leave an extra translucent rectangle around the window.

### Desktop

| Page | What it covers |
|---|---|
| **Bars** | Eight tabs keep related controls together: **Items** (the bar builder: your bars, the picked one drawn on your screen with its items, and every plugin that can join it; seconds in the clock), **Presets**, **Layout** (position, height, spacing, the screen frame and which displays show the bar), **Appearance** (material, border and shadow, text and icons, capsules, and what is under a single item and how large its icon is), **Behaviour** (auto-hide, what clicks and scrolling do, the shortcuts menu a right-click can open), **Sidebars** (what each side edge holds — nothing, a regular sidebar or the widget sidebar — picked from small previews, a preset's rail shown with a link to its preset; then *Widget sidebar*: its tabs and widgets, or its layout, appearance and motion; and *Regular sidebar*: its plugin groups, or its pinning, shape and material), **Drop-down panels** (main menu, its Home cards and its tiles with programs of your own, panel geometry, material and animation), and **Edges & corners** (hover triggers, hover menus or the sidebar on an edge, hot corners and rounded screen corners). |
| **Dock** | A macOS-style dock. Five tabs, with a live preview above the settings that change how it looks. **Apps** (on / off, a hint and *Show it now* when auto-hide keeps it out of sight, the apps kept in the dock with icons: drag to reorder, × to remove, **Add app…** opens a searchable picker of installed apps with pinned ones checked; running apps, open-app indicators, recent apps and how many, notification badges, progress bars, window count, most apps, only this display's windows, the **launcher button** — listed and dragged with the apps, **Add the launcher** brings it back —, the **now-playing chip** — album art, title and play / pause at the dock's end while music plays), **Layout** (*Placement*: position, alignment, sharing the bar's edge; *Size & spacing*: size, padding, icon spacing, distance from the edge; *Magnification*: its size and spread, spring feel, hover lift), **Behaviour** (*Auto-hide*: off / on / when a window overlaps, reveal and hide delays, slide speed, keep windows clear, above fullscreen; *Launching*: what a click and a middle click do, minimize windows into application icon, animate opening applications, bounce for attention; *Names on hover*: the name label — pill or the dock's material — and its delay; *Window previews*: thumbnails of a running app's windows above its icon, off by default, with their width and how many sit side by side), **Folders** (each stack with View as Automatic / Fan / Grid / List, Sort by date added / modified / name / kind, Display as Stack / Folder, add a folder; *Stacks & Trash*: Trash, files per stack, files in a fan — Automatic always fans the newest that many files, however big the folder — and show file names; *Applications folder*: on / off — a folder on the right of the dock that opens a Launchpad-style grid of your apps, with search, category chips and a right-click menu, and installs apps dropped on it — view as Grid / List, order A–Z / Most used / Categories, icon size) and **Appearance** (*Dock material*: Classic glass or Liquid glass, with gloss and refraction, glass opacity and accent tint; *Border & shadow*: corner radius, border, shadow, specular rim; *Grain*: None / Fine / Film / Paper fibre / Speckle with its strength, size, contrast and colour; *Icons*: separators and their style, not-running opacity, squircle icons; settings that don't apply right now are locked with the reason). Which displays show it is set under Displays. On the dock itself: right-click an icon for its windows, New Window and the app's actions, **Options ▸ Keep in Dock ✓ / Open at Login ✓ / Show in Files** (and Uninstall… for apps Mandara installed), Show All Windows, Hide and Quit (Force Quit once a quit didn't take, or with Alt held); right-click empty dock space for Add app…, Keep the launcher in the Dock, auto-hide and magnification; drag icons to reorder, a running app into the pinned ones to keep it, or away from the dock to remove it; drop files on an app to open them with it, on the Trash to trash them, and installable apps on the dock or the Applications folder to install them. Click a stack for its fan (the newest files on an arc that pops up out of the icon as one piece, names in pills, *Open Downloads · N more* (the folder in your file manager) at the top) or its grid (arrow keys, Enter, type to filter, right-click for Open / Show in Files / Move to Trash); the dock stays out while a stack, the Applications grid or a menu is open. |
| **Launcher** | Six tabs. **Looks**: Classic, Grid and Beacon as three cards of exactly the same size (a miniature, the name, a two-to-three-line description and tags for the layout and placement), a click applies one; **Preview** opens the launcher; the launcher button's icon picker is under them. **Placement**: a small screen diagram with the bar along its edge and seven clickable spots — top left / middle / right, the center of the screen, bottom left / middle / right (the screen's own sides, also in right-to-left languages) — the chosen one highlighted, a line on how it looks with your bar (grows out of the bar like its panels, a floating card under floating pills, or "the bar is on the other edge" when it opens from the bare screen edge; a note when the dock makes it float above the dock, click only), and **Preview** to open it, with **Size & placement** under it (align to the launcher button, search field, width / height when attached and in the center). **Search**: a row per kind of result (emoji, open windows, clipboard, files…) with its prefix, whether plain searches include it and its switch; the skwird file index, ranking, and what the ranking has learnt. **Results**: style, layout, visible results, app icons, the grid and the Beacon bar. **Apps**: pinned and hidden apps, your own names and icons, slash commands and workflows (several actions behind one keyword, built step by step, with ready-made ones to start from). **Behaviour**: on / off, dim, keyboard only, remembering the last search, launch prefix and systemd scopes. |
| **Window Switcher** | Three tabs: **Window switcher** (the shortcut, switch on release, which windows it lists), **Appearance** (style, previews, titles, size) and **Screen time** (its switch, what it records, daily limits per app). *Group by workspace* (next to *This workspace only*, off by default) lists windows in one labelled section per workspace, in order, the one you're on marked and each monitor named when there are several. The Alt+Tab part belongs to the Window switcher plugin (on by default): switched off, its two tabs offer it and Alt+Tab stays bound but opens nothing until it is back on (the offer says so). A shell started before Window switcher was a plugin still opens it on Alt+Tab: then the page says so, with **Restart shell**. Switching it off and straight back on restarts it in the shell, closing an open switcher and letting its previews go. Screen time, its own plugin, keeps its tab. |
| **Notifications** | Four tabs: **Popups** (*Try it* sends a sample of each urgency; whether Mandara handles notifications, the card design — *Classic*, or a *Header strip* with the app and the time, in the alert color for urgent ones —, placement, size, content and how long each urgency stays), **Do not disturb** (what still comes through, screen sharing, fullscreen apps, quiet hours), **Rules** (per app) and **History** (what is kept and for how long). |
| **On-Screen Displays** | Two tabs: **Appearance** (the design — *Classic*, or *Filled*, where the card itself is the level —, position, size, opacity and offset, how long it stays) and **Indicators** (which changes show one), each with *Try it*. Belongs to the On-screen displays plugin (on by default): switched off, no pill shows, your volume and brightness keys work as before and the page offers the plugin. |

### System

Applying a display scale or arrangement replaces the affected shell surfaces
without stopping Mandara, even with the dock off. The shell keeps running if
all displays disconnect and restores its surfaces when a display returns.

| Page | What it covers |
|---|---|
| **Displays** | Four tabs. **Arrangement**: the canvas, a card per display under it with two or more (also one that's off), Apply / Reset with a keep-or-revert countdown, and the selected display's power, resolution, refresh rate, scale, rotation and adaptive sync in aligned rows; **Profiles** as same-size cards (Apply, save the current arrangement in it, Rename, Delete, *Connected*), *Save as profile* (the name is ready to type over; of several for the same monitors the one used last applies by itself), keep after restart and the revert / auto-profile settings; **Shell on each display** (bar, dock, OSDs, launcher & pop-ups, sidebar on hover, notifications, wallpaper); **Brightness** (external monitors over DDC/CI, and software dimming); **Night light**. The arrangement, profiles and monitor brightness belong to the Displays plugin (on by default): switched off, your screens stay as they are, the page offers the plugin in their place, and a change still being tested keeps its **Keep** and **Revert**. How the brightness keys move external monitors, and software dimming, stay on the page. |
| **Audio & Media** | Four tabs: **Volume** (the per-app mixer, volume step and ceiling, mute everything), **Devices** (outputs and inputs: choose, rename, hide; which output each app uses; the equalizer), **Media** (the visualizer with a live preview, lyrics, ignored players) and **Sounds** (which events make one, with a preview each). |
| **Network & Bluetooth** | Four tabs: **Connections** (each device's details, saved networks with static IP / DNS, joining a hidden network, the password dialog), **VPN** (profiles, WireGuard / OpenVPN import), **Hotspot** (with its QR code) and **Bluetooth** (devices, pairing dialog, auto-connect, adapter). |
| **Power & Idle** | Four tabs. **When idle**: status, timeouts (mains / battery), lock behaviour, idle commands; **Battery**: battery alerts (the Power panel's style, Classic or Modern, and the bar battery's pulses: coral while critical, a gentle breath while charging) and power profiles; **Session menu**: its editor (entries, style, and the dock's **Position**: opposite the sidebar, left, right, top center or bottom center — at the top or bottom it hangs from the bar there, one piece with it in the edge-frame styles and a card next to a floating bar, or from the screen edge when the bar is elsewhere, which the preview says; the grid always opens in the middle, and so do the **Cards**, separate floating cards in a **Row** or a **Column** under *Card layout*, which locks the position with that reason); **Hooks**: your commands per event. The hooks belong to the Automations plugin (on by default): switched off, none runs, and its offer takes their place. |
| **Input** | Three tabs: **Keyboard** (layouts and labels, repeat, Num Lock), **Mouse** (with focus follows mouse) and **Touchpad**. The cursor lives on Themes → Cursors (a card here links there). Belongs to the Input devices plugin (on by default): switched off, your devices behave as before and the page offers the plugin. |
| **Keyboard Shortcuts** | Two tabs. **Mandara** holds the shell's shortcuts, chord capture and conflict detection; **Add a shortcut** starts from an action, and **Program** runs your command. **Compositor** detects the running compositor, lists its native bindings and supported includes, and searches by keys, action or source. The virtualized list fills the available height; the value editor sits beside it in wide windows. Narrow windows switch between the list and editor, keeping both at full height. Select a row to edit individual values, then **Save**, **Cancel** or **Undo**. Page Up / Page Down follows the visible row count. Clean selections switch directly; save or cancel a changed draft before switching. Clashes with Mandara's shortcuts are marked. Saves preserve surrounding text and symlinks, take timestamped backups, reject stale sources and use native validation where available. Computed or unsupported bindings explain why they are read-only. Scanning never executes configuration scripts. Open it with `mandara studio shortcuts/compositor`. Belongs to the Keyboard shortcuts plugin (on by default): switched off, every shortcut keeps working and the page offers the plugin instead of the editors. A Compositor **Save** or **Undo** still waiting to write (for another save, the checker or a lock) when the plugin goes off, here or from the terminal, even off and straight back on, stops and writes nothing of its own; one already writing is published completely or rolled back, and its **Undo** works once the plugin is back on. If a file can't be put back, the transaction record is kept and the next **Save** or **Undo** puts it back first (even one the switch-off stops); that error, with the backup, still reaches you as a notification after the plugin went off. A save that applied but couldn't remove the record reports that error and offers no **Undo**. On River a save patches the mapping's line in your `init` (with the same backup, record and **Undo**), then applies it live through `riverctl`. |
| **Date, Time & Location** | Three tabs, **Clock**, **Calendar** and **Weather** (with the location): the system clock (time zone with search, set time automatically, and a one-click fix when it doesn't match your location's time zone), clock and date formats, the calendar's week numbers, weekend days, Hijri dates and Eastern Arabic numerals, the digits and calendar of the desktop clocks and widgets, calendar subscriptions and reminders, the shared location (weather and prayer times follow it unless they have their own), weather. The clock side belongs to the Date, time & location plugin (on by default). Switched off, the clock keeps its formats and time zone; the system clock card, *Leading zero*, the *Formats* rows (bar and lock screen time and date, date language), *Week numbers*, *Weekend*, *Hijri dates in the clock panel* and *Eastern Arabic numerals in the clock panel* wait behind its offer. The *24-hour clock*, *Show seconds*, *Date in the bar*, *Week starts on*, the desktop clocks' *Digits* and *Calendar*, calendar events and reminders, location and weather stay. The Clock plugin's settings (Studio → Plugins → Clock) list the bar clock's rows with its formats and calendar options (all of the above but the lock screen formats); those formats leave it too while Date, time & location is off. |
| **Applications** | Five tabs: installed apps (search, hide, rename, install from files by picker or drag and drop, uninstall with optional leftover cleanup), default apps, apps at login, how apps are launched, and Mandara's own apps. Default apps and apps at login belong to the Default apps & startup plugin (on by default): switched off, both stay as they are and its offer takes their place. |

### Security & accounts

| Page | What it covers |
|---|---|
| **Users** | AccountsService accounts: create, edit, delete, photos, passwords. Belongs to the Users plugin (on by default): switched off, no account changes and the page offers the plugin. |
| **Login & Lock Screens** | **Login:** Mandara Login (greetd greeter) with a live, draggable preview; beside it Apply to login screen, Preview full screen and **Try it** (entrance, typing, wrong password, success, idle clock). Tabs: Looks (six ready-made designs, Mandara, Midnight card, Material You, Ghostline, Chrome Halo and Meridian, three to a row, each with a miniature drawn from its own layout so the sign-in shows on its side), Layout, Background, Clock, Sign-in, Session, Theme, Motion; settings that depend on another one show only once it's on. The **Login manager** tab to switch login screens (Mandara Login, other greetd greeters, SDDM, GDM, …): **Use** for an installed one, **Install & use** for one that isn't (it installs the login manager or greeter with greetd, cage or LightDM's greeter through the system's package manager, after showing the plan). **Lock:** the same six designs, clock style, background, avatar, media, weather, notifications, battery and OLED care. |
| **Privacy** | The page of the **Privacy center** plugin (first-party, on by default): what shows the indicators (the Privacy plugin, switched on or off right here, and a note when its bar chip isn't placed), offline mode, which devices are watched, and the apps never reported. Switched off or removed (Plugins, or `mandara msg plugins disable privacy-center`), the microphone and camera aren't watched, nor the screen unless Presentation mode is set to follow screen sharing (it keeps watching the screen for itself, so sharing still shows its *Screen sharing* notice) or Notifications → *Watch for screen sharing* is switched on (it keeps watching the screen too, without notices, so do not disturb still starts while an app shares it). That switch is off until you turn it on, also after an upgrade or an older profile; *While sharing the screen* alone starts no watch and quiets for Mandara's recorder and for sharing that something watches anyway. The page names whichever of them still watches, and with the plugin off it offers the plugin, with Offline mode still under it: switching the plugin off never changes Offline mode. Screen sharing is seen from the moment the watching runs: a share already running when it starts isn't. When the running shell is older than Privacy center, the page says so (that shell keeps watching by the settings whatever the switches say) and offers **Restart shell**. |

**Login & Lock Screens** brings the login designer and lock appearance into one
page, with **Login** and **Lock** tabs. Open either directly with
`mandara studio greeter/login` or `mandara studio greeter/lock`; older login-screen
and lock-screen links remain valid. Switching to Lock stops the login preview's
clock wake, and the two screens keep independent configurations.

### Extend

**AI Shell Agent** configures offline natural language commands, downloads
and verifies models, and provides a dry-run test bench. See
[Local shell commands](command-agent.md).

| Page | What it covers |
|---|---|
| **Plugins** | A plugin store: Discover (featured hero, curated shelves, search with filter chips), Installed, Updates, Community (the GitHub marketplace) and Develop (the authoring handbook and validator); per-plugin product pages and settings modals, which hold each plugin's own options (clipboard history, screenshot, weather, prayer times…) — including refresh intervals, how many rows a list shows and alert thresholds (Resources, Process hunter, Containers, Services, Drives, Network speed, Network, Clock, To-do, Bluetooth, Authenticator). To-do adds its default list, show completed, sort order and what the bar counts; Notes its default topic, the notes folder (point it at a synced folder or an Obsidian vault), preview by default and the editor font and size. [Configuration](configuration.md) lists every setting by page. Every Mandara plugin can be switched off (it then stops everything it runs: bar item, sidebar card, launcher entries, background polling) or **removed** from the detail modal: off, out of the bar and sidebar, and parked under *Removed Mandara plugins* (their store cards offer *Add back*) until **Restore** puts it back where it was. Core plugins (launcher, session menu, main menu) show *Always on*. While a plugin is off or removed, the settings it gates leave its settings modal (and its count), and the modal offers *Turn on* (or *Restore*) above whatever still shows; its product page says its settings wait for it. The dock, mini stats, screen time and prayer times ship off. |
| **Compositor** | The page of the **Compositor** plugin (first-party, on by default), in up to five tabs; a compositor shows only the ones it can use. **Overview**: the running compositor, whether Mandara writes its drop-in and whether your config includes it, with **Add include line**, **Write now** and **Reload compositor** (River reads no drop-in: Mandara sends it its settings as commands, so instead of an include line you add the startup line the page shows to your River init), and which compositor the page edits, in two rows: the seven Mandara writes a drop-in for and the nine that keep their own settings. Then the **Config doctor** (your compositor's own checker on your config: problems by file and line, explained, with reversible fixes) and the Integration switches. **Look**: one-click looks, gaps, borders, rounding and effects. **Window rules**, with their number on the tab (floating, fullscreen, maximized, focus, opacity and more; what a compositor can't do is greyed out) with one-click common rules and pattern checks as you type. **Layouts**: MangoWM's tags and layouts, Niri's columns and outputs, Hyprland's layout. **Generated file**: what Mandara writes to `~/.config/mandara/generated/`. Links: `compositor/look`, `compositor/rules`, `compositor/layouts`, `compositor/file`. With "Manage compositor drop-in" off, the settings it would write are locked and say why. KWin uses native Plasma protocols; its compositor settings remain in Plasma System Settings. Aqueous is followed over its IPC socket; its settings stay in its own files in `~/.config/aqueous`, which Mandara never writes. labwc and COSMIC are followed over standard Wayland protocols; their settings stay in `~/.config/labwc` and in COSMIC Settings. DriftWM is followed over its IPC socket; its settings stay in `~/.config/driftwm/config.toml`. Jay is followed over standard Wayland protocols and Pinnacle over its own socket; their settings stay in `~/.config/jay/config.toml` (only the opt-in Jay template under App themes changes its colours there, with a backup and undo) and in your Pinnacle config program. dwl's settings are in the `config.h` it is built from, Zoolander's in your own Lua program in `~/.config/zoolander`. For these nine the page says where their settings live instead of showing settings that would write nothing. Switched off in Studio → Plugins, Mandara stops syncing its drop-in automatically and checks nothing (switched back on, it checks your config again); workspaces, windows, the overview and keyboard shortcuts keep working, and native bindings edited in the **Compositor** tab of Keyboard Shortcuts are still saved to your compositor's config (on River, applied to the running River), and such a save can also update a drop-in Mandara already wrote; shortcuts in the **Mandara** tab are kept in Mandara's settings and reach the compositors Mandara writes settings for only while both the plugin and "Manage compositor drop-in" are on. |

### Mandara

| Page | What it covers |
|---|---|
| **General** | Language (a language whose pack is missing downloads it: its card fills with the download, turns green with a check when it's in, or red with the reason and Retry if it fails; see [Languages](languages.md#language-packs)), units, week start, polkit agent, lock routing, keyrings & passwords (GNOME Keyring prompts, KeePassXC dialog, unlock at login), restart after a crash. |
| **Profiles & Backups** | Recent changes with undo, named profiles, export / import, reset a page, support report. Belongs to the Profiles & backups plugin (on by default): switched off, nothing is recorded, the page offers it and Reset a page stays (with no Undo for its resets). |
| **Performance** | CPU, memory and threads of all Mandara's processes, Studio's separately, frame-time diagnostics, restart / quit. |
| **Maintenance** | Health checks with repair, downloads, cache cleanup, backups, factory reset. Belongs to the Maintenance plugin (on by default): switched off, no new check or storage scan starts (one already running finishes in the background and its results are dropped), the page offers it with Back up now and Factory reset below, and shows the last job's result (a backup's folder, or an error). A repair, download, removal or cache clean-up still running finishes its current step, then stops and says so (a Hadith library download is handed to the Hadith plugin as it starts, and goes on in its panel); a backup, restore or factory reset always finishes. |
| **About** | Mandara updates (binary patch first, full download as the fallback; marketplace plugin updates), version, compositor, theme, config path. |

## In depth

### Desktop and bar designers

- **Desktop → Widgets**: a scaled preview of the display — the
  wallpaper's thumbnail with every widget drawn by the shell's own
  software painters — above a gallery that adds a clock (live
  thumbnails), the system monitor, a visualizer shape or a decoration
  preset (*Alexandria line*, *Vertical poem* with placeholder text to
  replace, *Geometric set*). Look-alike widgets share one tile: the clocks
  are *Stacked* (superscript, stacked card, framed HUD), *Headline*, *Day
  block*, *Analog* (classic, cookie, orbit, hands over numerals),
  *Digital* (clock, ring, time in a shape, dot matrix, pixel, digit boxes,
  slanted HUD), *Progress* (day ring, wavy week, month bar, year in
  dots), *Greeting* and *Text* (text lines, divided text, day numeral),
  plus the depth clock; the monitors are *System monitor* (column,
  gauges, meters, bars, wavy gauges) and *Thermals*. A tile adds the
  family's first style, and the widget's **Style** row (a small picture
  of each) switches it to another one in place: it keeps its spot, size
  and displays and the colours, font and digits you chose, unless the
  style sets them itself. A widget you changed since shows its closest
  style marked *changed*. Drag a widget on the preview to move it; on
  release it re-anchors to the nearest of nine anchors and keeps its
  place. Select a widget (preview or list) to edit its depth (behind the
  subject or in front), anchor, offsets, size, opacity and displays, and
  its own settings: clock style, seconds, numerals, weather; monitor
  readings (CPU, CPU graph, GPU, VRAM, shared GPU memory, memory, swap, GPU power, CPU and GPU
  temperature, fan, battery, disk, download, upload and the network graph,
  each switched on or off; a GPU reading the machine can't show is locked
  with the reason), refresh and width; decoration text, size, weight, letter spacing, shape
  and rotation; visualizer shape, bars, length, height, angle, gap, frame
  rate and silence stop; font, colours (automatic, text, accent or a
  custom `#rrggbb` / `oklch(L C H)`) and shadow / glow. The switch on each
  chip turns a widget off without losing it. Every edit reaches the shell
  at once. Nothing runs while the list is empty.
- **Bar builder** (Bars → Items): the picked bar is drawn on its edge in its
  own style over your wallpaper, your other bars as slim strips that a click
  picks. Under the drawing, the bar's **Left / Center / Right** zones
  (*Top / Middle / Bottom* when the bar stands on a side edge) are columns
  with their plugins stacked in order, side by side on a wide window and
  one under the other on a narrow one. On the drawing or in the lists, drag an item to
  reorder it or move it to another zone, the eye hides it for now (it keeps
  its place, and the eye brings it back), × takes it off, and a click opens
  a menu: *Move up*, *Move down*, *Move to …*, *Hide*, *Remove from bar*,
  *Settings* (for plugins that have any) and *Details*; the last two open
  over the page, so closing them leaves you at the same item. The cards
  and widgets of a sidebar tab (Bars → Sidebars) have the same menu. Under the zones, **All plugins** lists every plugin that can
  sit on the bar in an aligned grid. Desktop-only widgets belong in the
  **Desktop → Widgets** gallery. The bar items are grouped by category (a category list
  beside the grid on wide windows, chips above it on narrow ones; faith
  plugins have their own *Faith* category), with a search field that
  filters as you type (names and ids that hold what you typed first,
  name starts ahead of the rest; a fuzzy match for typos when nothing
  does; then the category and description). Plugins on the bar show their zone, plugins that are off
  say so. Click one for *Add to Left / Center / Right* (and the regular sidebars
  while they're on) or *Details*, or drag it onto a zone; placing a plugin
  turns it on, and dropping a bar item on the list takes it off the bar.
  The chosen bar preset stays highlighted when you keep your own items.
  Manual item, layout or position changes clear that selection.
  Bar presets (Bars → Presets: System monitor, Classic, Notch, Glass pills, Dynamic island,
  Minimal, Productive, Hairline, Micro pill, Side bar, Dock, and the style
  presets Expressive, Tile dock, Rail, Segmented, Stanley Bridge, Pharos
  Beam, Raml Tram, Taskbar and Montaza Pier) apply the style in one click and keep your items;
  each card draws its bar in miniature. System monitor is a style of its
  own: a slim bottom status line of stat blocks in the monospace font.
  Productive is a work desk along the bottom edge: the focus timer and the
  window you're in sit in the middle, to-dos and notes on the left, system
  load and the clock on the right, each zone on a soft capsule of its own. Turn on **Use the preset's items** to use
  the preset's arrangement too. **Profiles & backup → Bar** saves only
  the bar and side-bar configuration, leaving the theme and desktop widgets alone.
- **Radii, per bar style.** *Bar radius* rounds the glass pills and the
  island; on the edge frame it rounds the hover chips (and the frame's ends
  when *Float the edge frame* is on). *Flare radius* is the concave curve
  where the edge frame meets the screen sides, panels and the sidebar.
  *Panel radius* rounds drop-down panels; *Corner radius* (Bars → Sidebars → Widget sidebar → Settings) rounds
  floating or non-edge-frame side panels and the power dock. Themes →
  *Corner roundness* multiplies every one of them and every card, chip,
  button and row radius in the shell (0 = square, 2 = extra round); nested
  corners stay concentric (inner radius = outer − padding, never below 0).
- **Controls that don't apply** to the current setup (flares without the
  edge frame, rims and shadows on the flush edge frame, a margin while side
  panels are flush, spring values while *Custom spring* is off) show why in
  place of their control.
- **Reset** next to a group's title restores that group's defaults; it
  appears once something in the group differs from them.
- **Everything is live**: the bar, open panels, the sidebar, the launcher,
  OSDs and the dock redraw in place on every edit, without reopening.

### Compositor

- **Compositor control** for MangoWM, Niri, Hyprland, Umbriel, Sway, scroll and River: gaps, borders,
  rounding, blur, shadows, opacity, window rules and keybinds, one-click
  window-look presets and common window rules, gaps that follow the bar,
  and Hyprland's layout (dwindle / master), border resizing and group tabs.
  Changes go to `~/.config/mandara/generated/*`, and your own config only
  gets one include line (with a backup), appended at the end so Mandara's
  values win:

  | | Include line | Autostart (drop-in) |
  |---|---|---|
  | MangoWM | `source_optional=~/.config/mandara/generated/mango.conf` | `exec_once=/abs/path/mandara` |
  | Niri | `include optional=true "/home/you/.config/mandara/generated/niri.kdl"` (plain `include` before 26.04) | `spawn-at-startup "/abs/path/mandara"` |
  | Hyprland ≤ 0.56 | `source = ~/.config/mandara/generated/hyprland.conf` | `exec-once = /abs/path/mandara` |
  | Hyprland 0.57+ (Lua only) | `pcall(dofile, "/home/you/.config/mandara/generated/hyprland.lua")` in `hyprland.lua` | `hl.on("hyprland.start", …)` |
  | Umbriel | `"/home/you/.config/mandara/generated/umbriel.toml"` in `[include.optional] files` (added to your list if you have one) | `general.autostart = ["/abs/path/mandara"]` |
  | Sway | `include /home/you/.config/mandara/generated/sway.conf` | `exec /abs/path/mandara` |
  | scroll | `include /home/you/.config/mandara/generated/scroll.conf` | `exec /abs/path/mandara` |
  | River | none (Mandara never edits `init`; its settings go over `river-control`) | `riverctl spawn /abs/path/mandara`, a line you add to `init` |

  The dialect follows the installed version (`niri --version`,
  `Hyprland --version`); each compositor's own checker (`mango -p`,
  `niri validate`, `Hyprland --verify-config`, `umbriel config validate`,
  `sway --validate`, `scroll --validate`) must accept the result or the include is rolled back.
  Sway has no rounded corners, blur, shadows or animations, and no opacity
  rules that Mandara supports (its `opacity` command isn't a rule): while
  it runs those rows are locked with that reason, and its tab says what
  its drop-in carries (gaps, pixel borders, `client.*` colours, `for_window`
  floating / sticky rules for both Wayland `app_id`s and X11 classes,
  `input` / `seat` settings, `output` lines and `bindsym` keys). scroll's
  drop-in carries the same plus rounded corners, shadows, window animations
  and, where the installed scroll has it, blur; only opacity is locked. River's
  tab says how its settings travel and shows the line to add to `init`;
  gaps (including *Gaps follow the bar*), rounded corners, opacity, blur,
  shadows and animations are locked there. Umbriel is the
  exception to "Mandara's values win": it applies your `config.toml`
  after its includes, so what you set there wins (rules from both files
  are kept), and the Umbriel tab says so. On Niri the drop-in also makes workspace
  backgrounds transparent: Mandara's wallpaper lives in Niri's Overview
  backdrop and would otherwise only show there. On Hyprland 0.57 Mandara's
  workspace clicks and other dispatches are sent as Lua
  (`hl.dsp.focus({ workspace = 3 })`); `mandara msg compositor dispatch`
  translates the common hyprlang dispatchers and passes `hl.…` text through.
- **Config doctor** (under the overview on the Compositor page): the compositor's own
  checker (`mango -p`, `niri validate`, `Hyprland --verify-config`,
  `umbriel config validate`, `sway --validate --verbose`, whose verbose
  output is what reports a key bound twice) run read-only on your
  config and every file it includes, with its verdict in one line ("All good — checked 2 min ago
  with MangoWM 0.18.4"). Problems are grouped by file, your files apart
  from Mandara's drop-in, each with its kind (unknown, removed in this
  update, deprecated, syntax error, invalid value, duplicate keybind,
  missing file, not supported by this version), the line itself, a
  plain-language explanation and the compositor's own message. Fixes:
  **Open in editor** at that line, **Comment out** or **Remove line** (backup
  first, checked again, undone automatically if it made things worse) and
  **Regenerate** for the drop-in (an option this version rejects is left out
  for it from then on). **Check again** re-runs it; **Remind me later**
  quiets the start-up notification until the config or the compositor
  changes. The same is `mandara msg compositor check` / `fix`, and
  `mandara setup --check` / `--fix` without a running shell (see
  [install](install.md#config-doctor)).

### Notifications, sound and displays

- **Notifications, On-screen displays, Privacy**: popup placement (or joined
  to the bar) and timeouts per urgency, a rules editor with one-click rules
  for recent apps, quiet modes, history limits; every OSD kind; indicator
  ignore lists.
- **Audio & Media**, in four tabs (*Volume*, *Devices*, *Media*, *Sounds*):
  per-app mixer (the row of the player the media panel
  follows sets that player's own volume when it allows it, as in the shell),
  default devices you can rename and hide, per-app outputs (calls to the
  headset, music to speakers), volume step and 100 % / 150 % ceiling
  (on Plasma also Plasma's own, see [Plasma](install.md#plasma--kwin)),
  ignored media players, shell sounds with previews, and the equalizer
  when its plugin is on (presets, a preset per output, your presets with
  import and export).
- **Displays**, in four tabs (*Arrangement*, *Shell*, *Brightness*, *Night
  light*): drag monitors on an arrangement canvas (edges snap), pick
  resolution, refresh rate, scale, rotation, adaptive sync and on / off over
  `wlr-output-management` (MangoWM, Niri, Hyprland). Every change applies
  with a 15-second "Keep or revert" countdown, which ends early when the
  monitor you're testing stays unplugged and always leaves a connected
  display on. If the old arrangement can't be restored right away, **Revert**
  (or `mandara msg display revert`) stays until it is, also after Studio
  closes or Mandara restarts; **Dismiss** (`mandara msg display dismiss`)
  settles for what is on the screens. MangoWM, Niri, Hyprland, Umbriel, Sway,
  Scroll, KDE Plasma and COSMIC give a monitor that comes back its settings
  themselves; on the other compositors Mandara puts your saved arrangement back,
  also after a suspend. Closing Studio, quitting or restarting
  Mandara undoes a change nobody kept, and a monitor unplugged during its own
  test gets its old settings when it is back. Saved profiles switch automatically when the
  same monitors are plugged in (matched by EDID make / model / serial), after a countdown if
  one is running, and *Keep after restart* writes monitor lines to
  the compositor drop-in. Neither that nor *Save as profile* saves a change
  that is still being tested. **Shell on each display** chooses where the bar,
  dock, OSDs, notifications and wallpaper appear (all, the main display, or
  a list); the Bar and Dock pages link there. **Launcher & pop-ups** (the
  launcher, Alt+Tab, the app installer and password prompts) open on the
  display you're on when it is allowed, else on the main display; until
  set, the row follows **On-Screen Displays**. **Sidebar on hover** picks the
  displays whose edge opens the sidebar when the pointer rests on it; its
  button and shortcut open it on every display. External monitor brightness
  works over DDC/CI (pure Rust, `/dev/i2c-*`, needs the `i2c` group). On
  Plasma it goes through Plasma's own brightness service instead, which also
  works with HDR on and needs no group; two identical monitors, which that
  service can't tell apart, stay on DDC/CI.
- **Night light** (Displays → Night light): warm screens from sunset to sunrise (your location),
  fixed times or always, with eased transitions, gamma and night dimming,
  and pauses for fullscreen windows or chosen apps. Pure-Rust
  `wlr-gamma-control` (MangoWM, Hyprland, Sway, scroll, dwl, and Niri on a real tty
  session — a nested Niri has no gamma, and the tile says so),
  also a quick-settings tile and `mandara msg nightlight toggle`. When a
  screen refuses the warmer colours (another night-light app such as
  wlsunset holds them, or the driver won't), a notification says so and
  names the app it finds.

### Plugin store

- **Plugins**: a plugin store with five places and one search. **Discover**
  is the store front: a featured hero that rotates through the plugins'
  cover art (paused under the pointer, stopped whenever Studio or the tab
  isn't on screen), filter chips, and curated shelves built from the
  categories — *Essentials*, *For your desk*, *Productivity*, *Media &
  capture*, *System tools* — plus *New & updated* and *Community picks*
  when there are any, each with *See all*. Every card has its cover art,
  name, one-line pitch, a Mandara / third-party badge and a one-click
  **Get / On** button that shows its state (off, on, removed → *Add back*,
  update available → *Update*, core → *Always on*). **Installed** is the
  library: on / off / third-party / updates counts, filter chips, grouped
  cards with switches and Settings, and the removed built-ins with
  **Restore**. **Updates** checks and applies marketplace plugin updates,
  one by one or all at once. **Community** is the GitHub marketplace as
  store cards with names and full descriptions from each released `plugin.toml`.
  Installing keeps the same card with **Remove**, plus **Update** only when a
  newer release is available.
  Plugin cards show one compact **Update** button. Actions wrap inside the card;
  there is no separate update badge. Updates recheck the selected release before
  downloading, so replaced assets use their current URLs. If a repository or
  release is unavailable, the installed plugin stays intact and the stale offer
  is retired. Use **Check now** on **Updates** to look again.
  Missing permissions open in a dialog after installation or an update; each stays off until you grant it. You can revisit
  **Permissions** on the installed plugin’s product page.
  Under its folder permission, **Find Steam Workshop folders** searches registered
  Steam libraries, including other drives and Flatpak Steam. Each suggestion
  needs **Allow**; nothing is granted by discovery. **Add a folder** remains
  available for other locations. Reading general files is a separate permission
  from browsing pictures and projects. Plugin tabs can start, stop and inspect
  live wallpapers through the running shell; the shell owns the renderer and
  checks its own current permissions. Searches, manifest
  reads and folder scans run in the background. Repository text remains visible
  while released metadata arrives; bounded metadata requests leave API capacity
  for installations. Cached cards keep their order
  during refreshes, and new entries are appended; unavailable or moderated
  entries leave the list after validation. While Community is empty or out of reach it
  suggests Mandara plugins you haven't switched on. **Develop** is the
  authoring handbook, built from your system: your real plugin folders (state,
  counts, precedence), the folder and `plugin.toml` format, the sandbox
  architecture with its real time budgets, the WIT contract, copyable
  quick-start commands, and a validator that lists every local plugin with
  its load status and actual error, and can test-load one. Click a plugin
  for its **product page**: a hero over its blurred cover with the icon,
  name, maker, Get / On and Settings; an info strip (category, version,
  access, where it fits); the cover art with *More like this*; the full
  description; *What's new* when an update waits; what it may access
  (network, D-Bus services, files, compositor, …); its settings; the bar
  zones it fits with add to bar or sidebar; and remove / restore /
  uninstall. Cover art is decoded off the UI thread at the size it is
  drawn, only for cards on screen. Its **settings modal** gathers every setting it
  owns, from its own options to the shell sections it drives (Weather:
  place, units, animation; Prayer times: location, method, Asr school,
  Hijri adjustment; Screenshot: copy, save, timer, countdown, text
  recognition, toolbar position and size, and the screen recorder: which
  recorder (with the installed ones and what each supports), source,
  display, countdown, resolution, frame rate, codec, quality, format,
  sound and devices, folder and file name; choices the recorder in use
  can't do are greyed out with the reason),
  including the `[[settings]]` a third-party plugin declares.

### Accounts and network

- **Users**: create, edit and delete accounts through AccountsService:
  full name, e-mail, language, administrator or standard, automatic login,
  locking, and passwords (strength meter, hashed with SHA-512 crypt in pure
  Rust, or "choose at first login"). Profile photos are cropped from any
  image (zoom, drag to position) or picked from procedural Mandara presets;
  the lock screen and Mandara Login show the same photo. You can't delete
  yourself or the last administrator, and polkit asks for a password when
  it's needed. Try it safely with fictional accounts:
  `mandara studio users --demo`.
- **Network & Bluetooth**, in four tabs (*Connections*, *VPN*, *Hotspot*,
  *Bluetooth*): connection details (addresses, gateway, DNS,
  MAC, speed); VPNs with a connect switch, plus importing WireGuard `.conf`
  / OpenVPN `.ovpn` files into NetworkManager (`.ovpn` needs
  NetworkManager's OpenVPN plugin, which the installer offers); a Wi-Fi
  hotspot with a QR code phones scan to join; saved networks (auto-join,
  priority, forget, static IP / DNS, hidden networks); Mandara's own
  network password dialog (a NetworkManager secret agent: Wi-Fi, 802.1X,
  VPN and mobile passwords, agent-owned secrets kept in the keyring);
  Bluetooth devices
  with battery, trust, rename, forget and pairing through Mandara's own
  pairing dialog (`org.bluez.Agent1`: passkey compare, PIN, authorize),
  trusted devices reconnecting on power-on, adapter choice and connection
  notifications.

### Sound, cursor and icon themes

- **Sound themes** (Themes → Sounds, `mandara studio themes/sounds`; the
  opt-in `sound-themes` plugin — switched off, the tab shows the plugin's
  cover, what it touches and *Enable*, and nothing is read or written):
  - **Your sound theme**: the theme playing now with a level outline that
    plays along with every preview, the shell-sound settings (*Shell
    sounds*, *Volume*, *Quiet in do not disturb*, *Quiet while media
    plays*, *Apply to apps*), and every event with its switch, the file the
    theme plays for it and a test button.
  - **The gallery**: eight open themes (freedesktop, Ocean, Oxygen, Ubuntu,
    elementary, COSMIC, Deepin, Materia) and the ones already installed, as
    cards with three sounds to try, origin, author and licence, and Get →
    Installing (progress, cancel) → Apply → Active, Remove for what
    Mandara installed. Search and the *All / Installed / To get* chips
    narrow it; Tab moves between cards, Enter runs the action, Space plays a
    sound, Delete removes (twice, to confirm).
  - **Your own**: an archive or a folder through the file picker, or an
    `https://` link, which Studio asks about first because it isn't pinned.
- **Cursor themes** (Themes → Cursors, `mandara studio themes/cursors`; the
  older `themes/cursor` and `cursor` still lead there; the opt-in `cursors`
  plugin — switched off, the tab shows what the plugin does and leaves alone
  with one button to switch it on, and Mandara writes no cursor setting
  anywhere, applies none live and leaves `~/.icons/default` alone):
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-cursors-light.webp"/><img src="screenshots/studio-cursors.webp" alt="Cursor themes"/></picture>
  - **Your cursor** draws the applied theme from its own XCursor files —
    pointer, link, text, busy, precision, the three resizes and move — at
    the chosen size, with 24 / 32 / 48 / 64 px chips beside the size
    slider. The rows next to it: *Hide while typing*, *Hide when idle*
    (MangoWM, Niri, Hyprland, Umbriel, Sway, River, scroll), *Software cursor* (Hyprland and
    Umbriel) and *Hide on touch* (Hyprland only); where a compositor lacks
    one, the row says so in place of the control.
  - **The gallery**: Bibata Modern, macOS, Qogir, Phinger, Catppuccin,
    BreezeX, Vimix, Banana, Nordzy and Rosé Pine — the ten most-starred
    themes that publish ready-built cursors on GitHub, with a search field
    and All / Dark / Light chips. Each glass card lifts a little under the
    pointer and shows a preview strip whose busy cursor plays its animation
    while hovered (or a swatch and "Preview after download"), author,
    licence, GitHub stars, its variants as dots and one action that follows
    its state: **Get · size** → **Installing n % · Cancel** (a progress
    bar) → **Apply** → **Active**, plus **Remove** (press twice) for what
    Mandara installed. A failed download shows its error on the card with
    **Retry**. Tab moves between cards, Enter / Space runs the action,
    ← / → pick a variant (mirrored right-to-left) and Delete removes.
  - **Installing** downloads the pinned release file from the theme's own
    GitHub repository, checks its size and SHA-256, unpacks it with
    pure-Rust readers (gzip, xz, bzip2, zip; paths leaving the folder are
    refused, links pointing outside it dropped) and moves only the theme
    folder (`index.theme` + `cursors/`) to `~/.local/share/icons/<Theme>`.
    Nothing from the archive is run. `~/.local/share/mandara/cursor-themes.json`
    records what Mandara installed: a theme folder you or a package put
    there is never replaced or removed. Nothing is bundled in the binary.
  - **Applying** writes the drop-in (`cursor_theme` / `cursor_size` +
    `env=XCURSOR_*` for MangoWM, `cursor { xcursor-theme … }` for Niri,
    `env = XCURSOR_* / HYPRCURSOR_*` + `cursor {}` and a live `setcursor`
    for Hyprland, `[input.cursor]` for Umbriel, `seat * xcursor_theme` and a
    live `seat` command for Sway and scroll, `xcursor-theme` for River) and reloads the compositor, so the cursor changes at
    once. X11 and older toolkit apps follow through
    `~/.icons/default/index.theme`, created only when you have none and
    removed again when you go back to "Your config".
  - **Your own cursors** installs a theme from an archive or a folder you
    pick (the desktop's file chooser), or from an `https://` link you paste
    (`mandara msg cursor import <path|url>`). Every cursor theme found in
    it gets the same checks (an `index.theme` and readable XCursor files,
    links leaving it dropped, nothing run) and installs under its folder's
    name; a name a theme of yours already has is left alone. A link has no
    known checksum, so it is marked *unverified* and Studio asks before
    downloading it.
  - **Also installed** shows the other cursor themes on the system as cards
    with their own previews, marked *From a package or your folders*,
    *Installed by Mandara* or *Imported · unverified*; Apply makes one the
    cursor and Remove takes back an import.
- **Icon themes** (Themes → Icons, `mandara studio themes/icons`; the
  opt-in `icon-themes` plugin — switched off, the tab shows what the
  plugin does and leaves alone with one button to switch it on, and
  Mandara changes no icon setting of your other apps):
  - **Your icons** draws the icon theme in use from its own files
    (folder, home, files, terminal, browser, settings, text editor,
    music) and says where it applies; *Follow your desktop* goes back to
    the desktop's own and puts back what Mandara changed.
  - **The gallery**: the fifty most-starred open-source icon themes that
    install from one pinned archive without a build script (Papirus,
    WhiteSur, La Capitaine, Tela, Flat Remix, Paper, Candy, Colloid,
    MoreWaita, Arc, Kora, Qogir, Gruvbox Plus, Numix, Zafiro, Obsidian,
    Pop, Mint-Y and more), with a search field, style chips (Flat, Round,
    Colorful) and All / Light / Dark chips. Each card shows a strip of the
    theme's own icons once installed (or its folder colour and "Preview
    after download"), author, licence, stars, style and tones, its
    variants (a dark dot marks those for dark panels) and the same
    Get → Installing → Apply → Active action and Remove as the cursor
    gallery.
  - **Installing** downloads the pinned archive over HTTPS (size cap,
    progress, Cancel), keeps it only when its SHA-256 matches, unpacks only
    the folders the variant needs (pure-Rust readers; absolute paths, `..`,
    devices and links leaving the theme refused or dropped; size and file
    count capped), checks every `index.theme`, removes executable bits,
    scripts and repository files and moves the theme to
    `~/.local/share/icons`, with any sibling folder it links into.
    `gtk-update-icon-cache` runs when it is installed. No script from an
    archive is ever run.
  - **Applying** sets Mandara's launcher, dock and tray icons
    (`appearance.icon_theme`) and the desktop's: `gsettings`
    (`org.gnome.desktop.interface icon-theme`), `gtk-3.0` / `gtk-4.0`
    `settings.ini`, `kdeglobals` `[Icons]` and qt5ct / qt6ct when their
    config exists, one key each; the earlier values are recorded in
    `~/.config/mandara/generated/icon-theme.json` and *Follow your desktop*
    restores each one that still holds Mandara's value.
  - **Your own icon sets** and **Also installed** work like the cursor
    ones (`mandara msg icons import <path|url>`).

### Input and applications

- **Input**, in three tabs (*Keyboard*, *Mouse*, *Touchpad*): keyboard layouts (search, variants, order, switch shortcut,
  short bar labels like EN / ع), repeat delay / rate, Num Lock, mouse and
  touchpad (acceleration, speed, natural scrolling, tap-to-click, drag
  lock, disable while typing, scroll and click method, left-handed),
  focus follows the pointer.
  Written to the compositor drop-in (`mango.conf`, `niri.kdl` `input {}`,
  Hyprland `input {}` / `hl.config({ input = … })`, Umbriel `[input.*]`,
  Sway and scroll `input type:keyboard|pointer|touchpad …` and `seat * …`, River
  `keyboard-layout`, `set-repeat` and `input pointer-*|*Touchpad* …`
  commands); "Your config" keeps
  your own value. On Niri a touchpad or mouse setting replaces your whole
  `touchpad {}` / `mouse {}` block (Niri merges those blocks as a unit),
  and "focus follows the pointer: off" can't be set from an include —
  remove `focus-follows-mouse` from your `config.kdl` instead.
  The layout list is xkeyboard-config's main list plus its extras
  (`evdev.extras.xml`), so rarer layouts and variants such as Arabic
  (ErgoArabic) or APL are there too, marked *Extra*; the search also finds
  a layout by one of its variants (“ergoarabic” finds Arabic). It is read
  once, the first time the page opens.
- **Applications**, in five tabs (the last one is remembered):
  - **Installed**: every app with a launcher entry as a searchable card
    grid with its icon and where it came from (Pacman, APT, DNF, Zypper,
    XBPS, APK, Portage, eopkg, Nix, Flatpak, Snap, AppImage, Local), with
    source filters. Each card opens the app, hides it from the launcher,
    renames it there (`[launcher] hidden` / `overrides`) or uninstalls it.
    **Uninstall** asks the app's own package manager who owns it (detected
    at runtime, no distro assumed) and shows a confirmation with the exact
    command (system packages run through `pkexec`, never `sudo` or a
    shell), what else the package manager would remove (from its own dry
    run), refusals (the shell, compositor, portals, core system packages,
    NixOS-declared apps) and an extra confirmation for your default
    terminal / browser / file manager. Optional cleanup lists leftovers in
    your home folder (`~/.config`, `~/.local/share`, `~/.local/state`,
    `~/.cache`, `~/.var/app/<id>`, `~/snap/<name>`) matched by the app's
    exact id, program, window class or package name, each with its size
    and unchecked; ticked ones move to the Trash (freedesktop spec, with
    `.trashinfo`), nothing is ever deleted. AppImages and local entries go
    to the Trash too. `MANDARA_UNINSTALL_DRY_RUN=1` turns every uninstall
    into a dry run.
    The tab opens on a **drop card** ("Drop an app here, or choose a
    file", with the supported formats); **Choose a file…** / **Install
    app…** open the desktop portal's file picker (filtered to AppImage,
    Flatpak, `.tar`/`.tar.gz`/`.tar.xz`/`.tar.zst`/`.tar.bz2`/`.zip`,
    `.deb`, `.rpm`, `.pkg.tar.zst`, `.apk`, `.xbps`), and files dragged onto the tab from
    any file manager glow "Drop to install"; either hands them to the
    shell's **App installer** (the list refreshes when the job finishes).
    Its on-screen **sheet** shows the app's icon large, name, version and
    developer, summary, chips (the format — hover it for what that means
    in plain words — size as file / installed, categories), up to three
    screenshots shipped inside the file (never downloaded), the
    description, where it installs, the PATH command switch, a Flatpak
    bundle's **permissions** as friendly rows (network, files, devices,
    sound, system services — broad ones in amber), a native package's
    dependencies (collapsible) with a clear *Needs your password* row,
    warnings (wrong architecture, an older version than installed,
    package-manager conflicts) and, when the app is already there,
    **Update / Reinstall / Keep both** with installed vs new version.
    Several files dropped at once open a **queue sheet** (each file's
    status; *Install all*, *Review each*, or *Review* one). Installing
    shows a pill with a smooth progress ring, the steps (Inspecting →
    Installing → Adding to apps → Done) and elapsed time; it ends with the
    icon's bounce and a check, **Open**, a **Keep in Dock** switch (on when
    installed from the dock) and **Show in Applications** — or a failure
    card with a plain explanation, a fix where one exists (*Try again*,
    *Open settings*, *Find it on Flathub*), *Show file* and the technical
    detail behind a disclosure. Enter runs the highlighted action, Tab
    moves between actions, Escape cancels or closes. The **Installed by
    Mandara** chip lists what the installer put in place, newest first,
    with the source file, date and size, and Show in Files / Uninstall….
    Apps it installed carry a
    **Mandara** source badge and uninstall exactly the files it recorded
    (`~/.local/share/mandara/apps/registry.toml`), to the Trash. Its
    settings — install location, Add to PATH by default, confirm before
    rootless installs, Flatpak for you or everyone, allow native packages,
    offer to trash, keep or trash the original file, notify when done — are under
    **Plugins → App installer**.
  - **Mandara apps**: skwir (files), Playhead (music) and con (a terminal you
    can add), Mandara's own copies, with Open, Install, Update and Remove, and
    **Use as my terminal** for con. **Check for updates** asks for these
    apps only; until you press it, no newer version is offered here. An app
    that is switched off has **Turn on**.
  - **Defaults**: default apps per kind of file or link (edits only those
    keys of `~/.config/mimeapps.list`) and the terminal / file manager /
    browser Mandara opens.
  - **Startup**: apps and commands at login (XDG autostart; disabling only
    sets `Hidden=`) and Mandara's own autostart runner.
  - **Launching**: launch prefix (`uwsm app --`), a systemd scope per app,
    the terminal for terminal apps (the same settings as Launcher → Starting
    apps; it falls back to the preferred terminal), a live example, and
    window → app matches for icons.

### Passwords, backups and maintenance

- **Security / Keyrings & passwords (General)**: *Authentication dialogs* is Mandara's polkit
  agent; *GNOME Keyring prompts* makes Mandara gnome-keyring's system
  prompter (`org.gnome.keyring.SystemPrompter`), so unlocking a keyring,
  choosing a new keyring's password or confirming unencrypted storage opens
  a Mandara dialog instead of `gcr-prompter`'s GTK window. The password
  reaches gnome-keyring through gcr's encrypted secret exchange (DH +
  AES), never in clear text on the bus. Both follow the switch live, and
  both step aside when another agent or prompter (GNOME Shell) is already
  running. Preview with `mandara msg keyring-prompt demo` (`create`,
  `confirm`). *KeePassXC unlock dialog* (on by default; the quick-settings
  tile and launcher entry appear only when KeePassXC is installed) types a
  KeePassXC database password in Mandara's style; its help text says the
  password reaches KeePassXC in clear text on the session bus (readable only
  by your own programs). *Ask for KeePassXC at login* opens it once per login
  when KeePassXC runs with a locked database. KWallet's own dialog can't be
  replaced (its D-Bus API takes no password), so the **Unlock at login** card
  below shows whether GNOME Keyring and KWallet open with your login
  password through Mandara Login's PAM stack, with *Set up* / *Remove*
  (the `greeter keyring-unlock` plan first, then `pkexec … --apply` through
  the root-owned admin helper, never your own copy;
  `MANDARA_GREETER_DRY_RUN=1` keeps it plan-only), and KeePassXC's state with
  *Unlock now*.
- **Profiles & Backups**: recent changes with undo, named profiles (look
  only, or everything), export (only what changed, personal values
  redacted) and import, reset any page to defaults, and a redacted support
  report.
- **Maintenance**: health checks with one-click repair, model and font
  downloads, cache cleanup, backups and factory reset. Its app-theme check
  follows the **App templates** plugin, active app selections, and exported
  ledger and cache files, leaving a damaged ownership ledger for manual
  recovery rather than retrying a refused re-export. Its icon-theme check
  flags a missing selected theme; **Themes** opens **Themes → Icons** so
  you can choose another. **Repair all** leaves that choice alone, and only
  fetches the OCR models for your Screenshot text recognition setting (or
  none while the Screenshot plugin is off).
- **Performance**: the CPU, memory (fair share) and threads of Mandara's processes, and a supervisor
  you can turn off.

### Widgets on the login and lock screens

**Login & Lock Screens → Login → Layout → Widgets** and **Lock → Widgets**
share the passive widget editor: a gallery, **Copy from desktop**, anchor,
offsets, scale, opacity and a separate public-weather location choice.
Copies stay independent of the desktop; login changes still need **Apply
to login screen**. KWin shows a reason because Plasma owns its secure
locker. [Details](lock-and-login.md#widgets-on-login-and-lock-screens).

### App templates

**Templates** opens on a
searchable catalog with every match in one list; its page tabs (the same
underlined bar as Themes, Desktop and Login & Lock) move between
**Mandara apps**, the catalog, **Your templates** and **Template sources**, with
the selected editor directly below them. Native app switches live under **Mandara
apps**, led by **Desktop colors** (on by default), the palette file every app
that draws its own controls can read ([details](app-themes.md#desktop-colors-for-every-app));
install or update individual templates and write your own TOML there.
Setup commands are a separate opt-in. Results and errors
appear on the page; [App themes](app-themes.md) explains setup and restoration.
The page belongs to the App templates plugin (on by default): switched off,
Mandara stops writing app themes (an Apply already under way stops before its
next app or template), apps keep the colours they already have, and the page
offers the plugin.

### Display changes

**Displays** shares its Keep/Revert countdown with shell commands. Applying a
draft keeps unrelated changes made while the page was open. Kept arrangements
survive theme and Look changes, restarts and updates. Widget settings explain
when a layout fixes text positions or needs a header, rather than presenting
controls that appear to do nothing.

### Backups and app permissions

The opt-in [Backups](backups.md) and [App permissions](app-permissions.md)
plugins are available in **Plugins**. Backups' Settings contains the repository,
password-file path, source folders, local snapshot locations and cache age.
Their panels handle the everyday actions and review each destructive storage
operation before it runs.

### Font library (Typography)

The list narrows as you type a family or designer, and by kind (sans serif,
serif, headlines, handwriting, monospace), by script, to variable fonts or
to the ones you installed; the previews then spell the script you chose.
The Scripts menu has the scripts in everyday use; a font for a rarer or
ancient one is found by its name. Tick families to pick them (Shift picks a
range, Ctrl+A or **Select all** everything listed) and install or remove
them together from the bar under the list. The bar shows how many are done
and how much is downloaded, stops them all with **Cancel all**, and names
the ones that failed, with **Retry**. Installs go on when you leave the
page. Click a family for its styles, license, scripts and size. **Remove**
asks for a second click; it deletes only what Mandara installed and says
where the font was in use. **From files** installs `.ttf`, `.otf`, `.ttc`
and `.otc` files and `.zip` archives, and **Sources** (the globe in a narrow
window) has the online switch, the lists and your own font indexes.

### Mandara updates (About)

The update card at the top of About is how Mandara updates itself. It shows
your version and either "Up to date" or "Version X available" with a link
to the release notes, and how much the update downloads: **"Smart update:
7.2 MB instead of 42 MB"**, and how the new version's size compares with
yours ("The new version is 9.2 MB smaller"). Binary patches are the main
method:

- **Update now** downloads the patch for your version, checks the installed
  binary and the result byte for byte (SHA-256), and replaces the binary
  atomically. If anything doesn't match, it falls back to the full download
  automatically and says why. The card itself fills with the download as
  it comes in, stays full while the update is applied and checked, then
  turns green with a check (or red with the reason if it didn't install);
  the method used is shown, and a moment later the running shell restarts
  on the new version (reopen Studio to use it there too). The previous binary is kept for `mandara update rollback`.
- **Download full update** skips the patch.
- **What's in it:** when a release is available, the card lists its notes
  (new, improved, fixed) before you install it.
- **Check now** asks GitHub right away. Opening About, Plugins or any other
  page never does: it shows the last answer and says when that was. The shell
  checks quietly in the background (**Check for updates automatically**, every
  **12 h** by default) and announces each new version once with a notification
  (quiet modes apply). When GitHub can't be reached, it waits longer before
  each new try.
- Installed with a package manager? The card says so ("Installed with
  pacman — update through your package manager") and never touches the
  file.

Mandara's own plugins are built into the shell and update with it.
Marketplace plugins with a newer release are listed on the card, on
**Plugins → Updates** and on Installed ("2 plugin updates · Update all"),
their store cards turn **Get / On** into **Update**, and the product page offers **Update to v1.2 · 48 KB patch**. They use the same method:
a patch for `plugin.wasm` when the plugin's release publishes one, the full
archive otherwise; the plugin hot-reloads and stays enabled.

### GPUI Universe

**GPUI Universe** (Extend) lists the apps and libraries collected by
[awesome-gpui](https://github.com/zed-industries/awesome-gpui). Search by
name or description, or pick a category. **With a picture** starts on and
shows the projects that have a screenshot or an icon; turn it off to see
the rest. Every card is the same height: the name and category stay on one
line, and a longer description ends in an ellipsis after three lines. A
card opens the project's repository, its website when it has one, or a new
issue. Those buttons stay at the bottom of the card, each on its own row,
so a card with two buttons and a card with three both fit, and a long
label shortens instead of spilling out. The list and its pictures load in the background: only the
rows of cards on screen are built, pictures download a few at a time for
the cards you can see, and the ones you scrolled past longest ago make
room for new ones, so every card shows its picture however far you
scroll. A screenshot that can't be loaded falls back to the project's
icon, and a download that fails is tried again later. The launcher finds
the same projects (type `&` first to search only them), and each result
shows the link it opens.

The page belongs to the **GPUI Universe** plugin (`gpui-universe`), which
is on by default. Switched off or removed (Plugins, or `mandara msg
plugins disable gpui-universe`), Mandara downloads nothing from the list,
the launcher leaves Universe out, `universe search|open` answer that the
plugin is off, and this page offers to turn it back on.

### What's new (About)

**Contributors** shows the people who have contributed to Mandara as a grid
of round pictures, most contributions first and at most 100 at once. Rest
the pointer on a picture and it grows into a card with their name and
contribution count; a click opens their GitHub profile. The search above
looks through everyone. With the keyboard, Tab reaches the grid, the arrow
keys move from person to person and Enter opens the profile. Automated
accounts are left out. The list loads in the background.

Right under the update card, **What's new** lists every release with its
date and a one-line summary. The version you're running starts open; click
any release to read its notes, grouped as **New**, **Improved**, **Fixed**
and **Under the hood**. The notes come from the `CHANGELOG.md` built into
your binary, so they work offline; `mandara changelog` prints the same in a
terminal.

## Opening a page directly

`mandara studio <page>` opens Studio on a page (or switches a running Studio
to it; Studio is single-instance). The page is its slug below, its English
title in any case (`login-screen`, `"Login screen"`), its translated title or
a title prefix (`sidebar`). The launcher has an entry for every page.

| Group | Slugs |
|---|---|
| — | `home` |
| Look & feel | `appearance` `themes` `wallpaper` `typography` `motion` |
| Desktop | `bars` `dock` `launcher` `window-switcher` `notifications` `on-screen-displays` |
| System | `displays` `audio` `network` `power` `input` `keyboard-shortcuts` `date` `applications` |
| Security & accounts | `users` `login-screen` `lock-appearance` `privacy` |
| Extend | `plugins` `compositor` |
| Mandara | `general` `profiles` `performance` `maintenance` `about` |

`bar` and `sidebar` remain aliases for the corresponding tabs in Bars.
Use `bars/bar`, `bars/sidebars`, `bars/panels` or `bars/edges` to select a
tab directly, and `bars/sidebars/side-bar` or `bars/sidebars/sidebar` for a
section of Sidebars (the older `bars/side-bars` and `bars/sidebar` lead
there too).

Deeper links:

```bash
mandara studio typography/library                # Typography → Font library
mandara studio power/hooks                       # tabs: idle, battery, session-menu, hooks; also idle's parts: timeouts, commands
mandara studio themes/cursors                    # Themes → Cursors (also `themes/cursor`, `cursor`)
mandara studio themes/icons                      # Themes → Icons (also `icons`, `icon-themes`)
mandara studio plugins --plugin weather          # a plugin's detail modal (plugins/weather)
mandara studio plugins --plugin weather --settings   # its settings (plugins/weather/settings)
mandara studio plugins --tab develop --scroll validate # plugins/develop/validate; tabs: discover, installed, updates, community, develop (also marketplace, local)
mandara studio applications --tab startup        # applications/startup; tabs: installed, defaults, startup, launching
mandara studio wallpaper --tab slideshow         # wallpaper/slideshow; tabs: wallpaper (where it always opens), slideshow, effects, generator, online
mandara studio users --demo                      # fictional accounts, nothing is changed
mandara msg studio displays                      # the same from the running shell (IPC)
```

For screenshots and layout tests, `MANDARA_STUDIO_SIZE=WxH` sets the window
size and `MANDARA_STUDIO_SCROLL=<px>` opens the page scrolled down.
`MANDARA_FRAME_STATS=1` logs Studio's frame pacing every few seconds (frame
interval p50 / p95 / p99 / max, late frames, and the CPU time per frame), plus
the login-screen preview's own pacing on Studio → Login & Lock Screens → Login.

Performance's frame-timing card measures shell and dock view builds on the
CPU and the intervals between redraws on each surface. It keeps recent
history, but shows no current redraw interval while the shell is idle.
These samples do not measure GPU presentation or the monitor's refresh rate.
Dock → Behaviour also offers **Bounce only while music plays**; launch and
attention bounces then stop during paused or stopped playback. Under
Bars → Edges & corners → Screen corners, each rounded corner has its own switch,
with an option to hide corners between adjacent displays.

## Sidebar tabs, to-do lists and notes in the shell

- **Sidebar tabs**: the strip shows your tabs, then Notifications, then
  **+** (makes "New tab" with its name field open), which stays pinned
  after the tabs however many there are. When every label doesn't fit the
  sidebar's width, idle tabs show just their icon; past that the tabs
  scroll sideways — mouse wheel, touchpad swipe or click-drag — with soft
  edge fades where more tabs hide (mirrored in Arabic), and the tab you
  switch to scrolls into view (instantly with reduced motion). The default
  sidebar width is 392 px (a saved width is kept). Right-click a
  tab for Rename, Change icon, Edit (opens it here), Move left / right and
  Delete (asks first).
  Ctrl+Tab / Ctrl+Shift+Tab and Ctrl+1…9 switch tabs while the sidebar has
  focus. Switching slides the cards in from the new tab's side (instant
  with reduced motion; mirrored in Arabic). The last tab and each tab's
  scroll position are remembered; an empty tab offers *Add widgets*.
- **To-do**: chips switch between All and each list (with open counts);
  right-click a chip to rename, recolour, move or delete it (delete asks
  whether its tasks go to the Inbox or are deleted); **+** makes a list.
  Drag a task onto a chip, or right-click it (or its folder button), to
  move it. All groups tasks under their lists; each list's completed
  tasks fold away under *Completed (n)*. Typing `#List text` files a task.
- **Notes**: Markdown notes in topics, the same chips (All, each topic, +),
  and a search button for fuzzy search over every note. A note opens
  rendered (headings, bold / italic / strikethrough, code, lists, quotes,
  links, rules, tables; task boxes are clickable and rewrite the text);
  the pencil switches to the editor: Enter continues lists, Ctrl+B / Ctrl+I
  / Ctrl+K add bold / italic / a link, Ctrl+Shift+8 toggles a bullet,
  Tab / Shift+Tab nest list items. Arabic paragraphs align right; code
  stays left to right.
