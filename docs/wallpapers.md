# Wallpapers

The wallpaper picker and engine, and Mandara's own wallpaper generator.

## Wallpaper picker and engine

<table>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallpaper-picker-slices-light.webp"/><img src="screenshots/wallpaper-picker-slices.webp" alt="The wallpaper picker as slices: slanted strips of wallpapers around one large slanted preview" width="100%"/></picture><br/><sub><b>Slices</b>: slanted strips around a large preview</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallpaper-picker-carousel-light.webp"/><img src="screenshots/wallpaper-picker-carousel.webp" alt="The wallpaper picker as a carousel: floating cards with the chosen wallpaper large in the middle" width="100%"/></picture><br/><sub><b>Carousel</b>: floating cards, the chosen one large in the middle</sub></td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallpaper-picker-rays-light.webp"/><img src="screenshots/wallpaper-picker-rays.webp" alt="The wallpaper picker as rays: wallpapers in long wedges fanning out from a counter at the top centre" width="100%"/></picture><br/><sub><b>Rays</b>: wedges fanning out from the top, the chosen one pointing straight down</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallpaper-picker-arc-light.webp"/><img src="screenshots/wallpaper-picker-arc.webp" alt="The wallpaper picker as an arc: tilted cards along a curve under a large preview, over the wallpaper blurred" width="100%"/></picture><br/><sub><b>Arc</b>: tilted cards along a curve under a large preview</sub></td>
</tr>
</table>

- **Picker** (Ctrl+Shift+W): four layouts (*Studio → Wallpaper → Picker →
  Layout*): **Slices**, slanted strips around a big preview; **Carousel**,
  floating cards; **Rays**, long wedges fanning out from a hub at the top
  that counts your wallpapers, the focused one widest and pointing straight
  down, with a slim control bar at the bottom; and **Arc**, tilted cards
  along a curve at the bottom under a large preview, over the focused
  wallpaper blurred (a click on the preview applies what it shows; on a
  very small screen Arc leaves the preview out). Arrow keys, the scroll
  wheel or a click move the focus (a second click or Enter applies; in
  right-to-left languages Rays and Arc fan the next wallpapers out to the
  left), type to
  filter, **Match colors** to theme the whole desktop from the wallpaper, and
  **Wallhaven** browsing (the opt-in `wallhaven` plugin: switched off, the
  picker has no Wallhaven source and Mandara makes no request to it).
- **Engine**: fill / fit / stretch / center / tile; fade, wipe, grow,
  ripple, tide, tear, glitch, shatter, dissolve and sketch transitions,
  drawn per pixel on the GPU (see [Motion](motion.md#wallpaper-change) for
  how each looks), optional **random transition each change**, separate
  **light and dark wallpapers** and **per-display wallpapers**.
- **In Studio** (*Studio → Wallpaper*): the page opens on the wallpaper on
  your desktop, large, with its size, folder and colours, then every
  wallpaper in your folder as a fast, paged grid of thumbnails: click (or
  use the arrow keys and Enter) to switch, filter by name, add to the
  slideshow playlist. Tabs hold the slideshow, *Fit & effects*, and the
  generator and Wallhaven when those plugins are on.

<table>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-wallpaper-light.webp"/><img src="screenshots/studio-wallpaper.webp" alt="Studio → Wallpaper: the wallpaper on the desktop shown large with its resolution, size, folder, colours and quick actions, above a grid of every wallpaper in the folder" width="100%"/></picture><br/><sub><b>Studio</b>: your wallpaper and its folder</sub></td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-slideshow-light.webp"/><img src="screenshots/studio-slideshow.webp" alt="Studio → Wallpaper → Slideshow: on / off with the next change, previous and next, interval presets, order, and folds for the source, when to change, the transition and displays" width="100%"/></picture><br/><sub><b>Studio</b>: the slideshow</sub></td>
</tr>
</table>

### Sketch transition

Pick **Sketch** as the transition (*Studio → Wallpaper → Fit & effects*, or
*Studio → Motion → Wallpaper change*) and line art of the new wallpaper draws
itself first, its subject's contour first when Mandara has a depth mask for
it, then the image fills in: fading, bleeding outward from the lines like
watercolour, or wiping along the strokes. Line colour (theme accent, ink
black, white or the wallpaper's own colour), thickness, glow, drawing order,
how long drawing takes against filling, and a faint outline left behind
afterwards are its options; [Motion](motion.md#sketch-wallpaper-transition)
lists them. Like every transition but fade and wipe it plays on the GPU, on
the default software wallpaper too (through a surface that exists only
while it plays); reduced motion makes it a fade.

### A still wallpaper on Niri

By default each Niri workspace carries its own copy of the wallpaper, and the
Overview shows them all over one more. Turn on **Keep the wallpaper still**
(Studio → Wallpaper → Fit & effects → Desktop, `wallpaper.still_on_niri`) and there is one
wallpaper per monitor, in place behind see-through workspaces: the desktop
clock, widgets and windows move and scale with their workspace, the picture
doesn't. The right-click menu, transitions and video wallpapers work as before.
The depth effect rests meanwhile, since its subject would move away from the
picture it belongs to. It needs Mandara's Niri drop-in in your config
(`mandara msg compositor install-include`).

### Live wallpapers from plugins

A third-party plugin can play live wallpapers, such as Wallpaper Engine
scenes and videos from your Steam Workshop folder, when
[`linux-wallpaperengine`](https://github.com/Almamu/linux-wallpaperengine)
(a build with `--layer`) is installed. Give the plugin the folder once
(*Studio → Plugins → the plugin → Permissions*, *See the pictures and
projects in folders you choose for it*), and it can show every project
inside it with its title and preview. Playing them is a second permission
(*Play live wallpapers…*), and a scene starts only when you click in the
plugin. Mandara runs the renderer itself: on one display or all of them,
silent, without the mouse, at your video wallpaper frame-rate limit, and
paused by the video wallpaper rules (*Fit & effects*: behind windows, on
battery, while locked or with the screens off). Your desktop widgets and
clock stay above the scene and below your windows. The scene ends when you
pick another wallpaper anywhere, switch off either permission or the
plugin, unplug the display or quit; your wallpaper comes back as it was.
Web projects don't run (they run scripts).

## Slideshow

Turn it on in *Studio → Wallpaper → Slideshow* or with
`mandara msg wallpaper slideshow on`. Nothing runs while it is off; while it
is on, one timer sleeps until the next change.

- **How often**: one-click intervals from 5 minutes to a day, or your own
  (`45`, `90m`, `2h`, `1d`, up to a week). *Previous* and *Next* step
  through it by hand.
- **Order**: shuffle (every wallpaper once before any repeats, the default
  for new setups), random, by name or newest first.
- **Which wallpapers**: your wallpaper folder, another folder (optionally
  with all its sub-folders), separate folders for the light and the dark
  theme (it switches when the theme does), or a playlist you pick on the
  Wallpaper tab.
- **When**: optionally a new wallpaper at every login, only between two
  times of day (the window may cross midnight), and paused while a
  fullscreen app is open, on battery or while the screen is locked.
- **How it looks**: the desktop's transition, or the slideshow's own (fade,
  wipe, grow or none) with its own length.
- **Displays**: the same wallpaper on every display, or a different one on
  each.
- **From the terminal**: `mandara msg wallpaper slideshow status` (JSON with
  the next change and any pause), `next`, `previous`, `interval`, `order`,
  `source`, `folder`, `playlist`, `hours`, `transition` and `option`; see
  [the commands guide](commands.md).
- **Video wallpapers**: clips loop seamlessly behind the clock and widgets.
  Auto plays a codec this GPU can decode in hardware and converts only
  when it must. They pause and drop the decoder behind windows, while
  locked, with the screens off and on battery; the picker marks them with
  a badge, and Match colors themes the desktop from a frame of the clip.
- **Depth desktop clock**: a big clock in Alexandria, a date pill (with
  the Hijri date in Arabic, Persian and Urdu, or when you choose it) and a
  ring that moves with your music, drawn *behind* the
  wallpaper's subject. Mandara finds the subject itself, either with its
  hand-tuned finder (no download, skipped when unsure) or with a small depth
  model downloaded on demand and run once per wallpaper at idle priority,
  or uses your own mask ([details](plugins.md#wallpaper-depth)).
  **Place the clock** moves it to where the subject rises into its digits,
  and the date pill comes to the front whenever anything covers it.

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallpaper-depth-light.webp"/><img src="screenshots/wallpaper-depth.webp" alt="The depth clock behind a mountain ridge: the lower digits tuck behind the ridge while the date and weather pill stays in front" width="100%"/></picture>
  <br/>
  <sub>The depth clock: the ridge passes in front of the digits, the date stays readable.</sub>
</p>

## Wallpaper generator

<table>
<tr>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/corniche-light.webp"/><img src="screenshots/wallgen/corniche.webp" alt="Generated wallpaper: Corniche · Mandara Corniche" width="100%"/></picture><br/><sub><b>Corniche · Mandara Corniche</b></sub></td>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/dunes-light.webp"/><img src="screenshots/wallgen/dunes.webp" alt="Generated wallpaper: Dunes · Sunset" width="100%"/></picture><br/><sub><b>Dunes · Sunset</b></sub></td>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/liquid-light.webp"/><img src="screenshots/wallgen/liquid.webp" alt="Generated wallpaper: Liquid · Montaza Twilight" width="100%"/></picture><br/><sub><b>Liquid · Montaza Twilight</b></sub></td>
</tr>
<tr>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/aurora-light.webp"/><img src="screenshots/wallgen/aurora.webp" alt="Generated wallpaper: Aurora · Mandara Corniche" width="100%"/></picture><br/><sub><b>Aurora · Mandara Corniche</b></sub></td>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/glass-light.webp"/><img src="screenshots/wallgen/glass.webp" alt="Generated wallpaper: Glass · Rosé Pine" width="100%"/></picture><br/><sub><b>Glass · Rosé Pine</b></sub></td>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/waves-light.webp"/><img src="screenshots/wallgen/waves.webp" alt="Generated wallpaper: Waves · Sunset" width="100%"/></picture><br/><sub><b>Waves · Sunset</b></sub></td>
</tr>
<tr>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/landscape-light.webp"/><img src="screenshots/wallgen/landscape.webp" alt="Generated wallpaper: Landscape · Kanagawa" width="100%"/></picture><br/><sub><b>Landscape · Kanagawa</b></sub></td>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/contours-light.webp"/><img src="screenshots/wallgen/contours.webp" alt="Generated wallpaper: Contours · Mandara Obsidian" width="100%"/></picture><br/><sub><b>Contours · Mandara Obsidian</b></sub></td>
<td width="33%"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen/bokeh-light.webp"/><img src="screenshots/wallgen/bokeh.webp" alt="Generated wallpaper: Bokeh · Montaza Twilight" width="100%"/></picture><br/><sub><b>Bokeh · Montaza Twilight</b></sub></td>
</tr>
</table>

<sub>Every image above came out of the generator as is, at default settings with a palette and seed picked; shown here at 960 × 540.</sub>

Make your own wallpapers on your machine, in pure Rust: thirteen styles (mesh
gradients, landscapes, the Corniche, aurora, dunes, silk flow, contours,
bokeh, low poly, liquid, waves, glass and comic), the curated palettes, your theme's
colors or your own, and every variable on a slider. An opt-in plugin
(*Studio → Plugins*). Pictures and video loops are made by its
[companion](command-agent.md#companions), `mandara-wallgen`, a separate
program beside `mandara` that is always the same version: install it in
*Studio → Wallpaper → Generator* or with `mandara companion install wallgen`
(packages ship it already).

- **Designed in Studio**: a live preview that follows your sliders, a style
  gallery in your palette, clickable variations, a seed you can shuffle or
  lock, light or dark to follow the theme.
- **Any size, small files**: 1080p, 2K, 4K, 5K, 8K, ultrawide, portrait or
  your display's exact shape, saved lossless in the smallest file (WebP or
  PNG, whichever comes out smaller for the picture; or pick WebP, PNG or
  JPEG) with the expected size shown before you generate.
- **Video loops**: seamless AV1 loops that play as video wallpapers.
- **Remix anything**: each file remembers its recipe, so you can reopen it,
  vary it or re-render it bigger.
- **In the picker**: a Generate button, a marker on generated wallpapers
  and Remix.
- **On a schedule, if you want**: off until you turn it on; a fresh
  wallpaper every few hours, old ones cleaned up, missed runs never piling up.
- **Agent-ready**: `mandara msg wallgen generate aurora --size 8k`, and the
  rest of `wallgen …` in [the commands guide](commands.md#wallpaper-generator).

<table>
<tr>
<td width="58%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-wallgen-light.webp"/><img src="screenshots/studio-wallgen.webp" alt="Studio → Wallpaper → Generator: a live preview, variations, video loop, size, format with expected file sizes and the Generate button" width="100%"/></picture><br/><sub><b>Studio</b>: preview, variations, size and format</sub></td>
<td width="42%" valign="top"><picture><source media="(prefers-color-scheme: light)" srcset="screenshots/wallgen-picker-light.webp"/><img src="screenshots/wallgen-picker.webp" alt="The wallpaper picker with Generate and Remix in its toolbar and a generated wallpaper in focus" width="100%"/></picture><br/><sub><b>Picker</b>: Generate and Remix</sub></td>
</tr>
</table>
