# Motion

Open **Studio → Motion** to choose a preset. Each one is a tile with its name
and a line on how it feels; point at a tile to preview it without changing
anything, click it to use it.

| Preset | How it feels | What it sets |
| --- | --- | --- |
| **Default** | Mandara's balanced spring with a soft landing | The shipped spring, played 1.2× |
| **Snappy** | Quick and firm, settling almost at once | Stiff, well damped, played 1.3× faster |
| **Smooth** | Soft and silky, with no bounce | Fully damped |
| **Bouncy** | Playful springs that swing past and back | Lightly damped |
| **Subtle** | Brisk and calm, barely any overshoot | Well damped, played 1.4× faster |
| **Corniche tide** | Everything rises like a swell, lists rolling in wave after wave | A rolling swell (a little extra mass); content rises from below, a strong cascade, some parallax |
| **Lighthouse sweep** | A quick beam sweeps across, lighting each row in turn | A fast, firm spring; content sweeps in from the side where reading starts, with the longest cascade |
| **Felucca drift** | Heavy and gentle: surfaces glide in on a slant, content trailing like a sail | The heaviest spring, played at 0.9×; content drifts in on a slant from the side where reading ends, with deep parallax |
| **Magnetic** | Pulled into place with one crisp tick past and back | A very stiff, lightly damped spring: a fast pull and one short overshoot, with a little stretch |
| **Mercury** | Liquid metal: shapes stretch as they travel and round off at rest | A lively spring with strong liquid stretch, a light cascade and parallax |
| **Raindrop** | Drops in from above and lands with an elastic bounce | The bounciest spring; content drops in from above and lands past its rest, with a cascade and some stretch |
| **Expressive** | Lively but sure: a small overshoot, rows arriving one after another | A stiff spring with a small overshoot; rows follow in a cascade |

A preset writes its values (stiffness, damping, mass, animation speed and the
choreography below) and nothing else: reduce motion, follow system
preference, motion intensity and the per-surface speeds stay yours. Editing
any of its values afterwards shows **Custom**, and your existing tuning is
preserved on upgrade.

Every preset settles in about 0.3 s (Felucca drift, the heaviest, in about
0.35 s), and the last item of a cascade lands within 0.4 s. In earlier releases the
Default, Smooth, Bouncy, Corniche tide, Felucca drift, Mercury and Raindrop
springs took up to half a second; a `[motion]` table (or Studio's own) written
by an earlier release on one of those presets exactly moves to its quicker
values, once: the next save records `presets_version = 1`.
Anything you tuned yourself stays as it is, and so do those earlier values if
you set them again in Studio. Editing the file by hand back to one of them
before Mandara has saved it once moves it again; add `presets_version = 1`
under `[motion]` with your edit to keep it. Your own Looks keep the spring
they were saved with: a Look that changes any of its spring now saves all of
it.

The six choreographed presets reach further when you let them. Under
**Presets**, *Presets style the dock and wallpaper* (on by default) also sets
each one's [dock animations](#dock) and wallpaper transition: Corniche tide →
Tide, Lighthouse sweep → Wipe, Felucca drift → Dissolve, Magnetic → Glitch,
Mercury → Shatter, Raindrop → Ripple. *Presets style windows too* (off by
default) also sets the matching [window animations](#windows). The other
six presets change only `[motion]`. The two switches are
`[motion] preset_desktop` and `preset_windows`. From the command line, `mandara msg motion presets`
lists them (with the one in use) and `mandara msg motion preset tide` applies
one by its id: `default`, `snappy`, `smooth`, `bouncy`, `subtle`, `tide`,
`lighthouse`, `felucca`, `magnetic`, `mercury`, `raindrop` or `expressive`.
The presets and these commands belong to the Motion plugin (on by
default). Switched off, the motion you chose keeps applying, the preset
commands are refused, and Studio → Motion shows the plugin's offer above
the rows Motion doesn't own: the accessibility switches (follow the system,
intensity, reduce motion), the [dock's animations](#dock) and the [window
animation](#windows) style and speed. A shell still running from before
Motion was a plugin (Studio updated, the shell not yet restarted) keeps
answering the preset commands; Studio → Motion says so and offers
**Restart shell**. It restarts only that shell: if another shell has
taken its place meanwhile, Studio asks that one instead.

The live preview slides a dot and brings in a row of tiles with your current
spring and choreography, or with the preset under the pointer. **Replay**
starts it again; **Reset preview** returns it to its starting point. Changing
the controls replays it automatically. The preview stops when hidden and is
released when you leave the page.

## Choreography

Under **Choreography**, four controls shape how content enters on top of the
spring. They are worked out from each surface's own spring as it moves, so
they add no timers, and every surface still comes to rest exactly where it
would without them.

- **Entrance**: where entering content comes from. *From its button or
  edge* (the default) keeps each surface's own path; *Rise from below*,
  *Drop from above* (it lands on the spring's overshoot, so a loose spring
  bounces), *Sweep from the reading side* and *Drift in on a slant* move the
  content of drop-down panels, the launcher, notification popups and
  on-screen displays from that direction instead. Sideways entrances mirror
  in right-to-left languages.
- **Cascade**: lists, tiles and cards arrive one after another instead of all
  at once: the blocks of every panel, sidebar cards, launcher rows and grid
  tiles, and notifications arriving together. The last one still lands as
  its surface finishes opening.
- **Liquid stretch**: moving shapes stretch along their travel and round off
  at rest: drop-down panels lead the way they pour, and the launcher's
  selection stretches and thins as it hops between rows.
- **Parallax**: content trails its surface and settles a beat later, inside
  drop-down panels, the launcher and notification popups.

All three amounts run from `0` (off, the default) to `1`. Motion intensity
scales them too, and with reduced motion they are off entirely: transitions
are instant.

## Changing the arrangement

Pick another Look, move a bar to another edge, change its layout or reorder
its items, and the desktop rearranges itself in front of you. Nothing about
it is a fixed animation: each way is worked out from where everything is on
your screen at that moment.

- **Bar items fly to their new places.** Those that stay side by side travel
  on one plate; those that part go on their own. The nearest sets out first. A
  long way takes longer than a short one and bows gently through the middle of
  the screen. What turns from a row into a column folds up on the way and
  unfolds again. Items that leave go off over their edge, and new ones come in
  once the others are mostly there.
- **The old bar gives way to the new one**: pills turn into the plates that
  carry their items, and a strip or a frame slides off its edge.
- **Desktop widgets glide** to where they are going and grow or shrink on the
  way. A clock that becomes another clock fades into it as it travels, the
  wallpaper's own clock too. Widgets and cards that go sink out of sight, and
  new ones rise in. (The wave, the mirrored bars and the now-playing card only
  fade. A compositor without `wp_alpha_modifier_v1` shows widgets at once
  instead of fading them.)

Change your mind halfway and everything goes on from where it is, as fast as
it was going. Your
spring sets the feel; on a long way a bouncy one is damped so that nothing
flies past its place by more than a few pixels. The bar's speed under
**Surface transitions** applies to its items, and with reduced motion the new
arrangement is simply there. While you drag a slider or edit the desktop,
widgets follow at once.

## Accessibility and surfaces

**Reduce motion** applies transitions instantly. **Follow system preference**
also honours the desktop portal's reduced-motion setting, including changes
made while Mandara is running. If the portal is unavailable or has no
preference, your own choices still apply. **Motion intensity** softens
overshoot and choreography as it approaches zero; at zero transitions are
instant.

Under **Surface transitions**, adjust playback speed separately for the bar,
panels, sidebar, launcher, dock, notifications and on-screen displays. Zero
makes that surface's transitions instant; 1 keeps the global speed; 2 doubles
it. These controls cover surface opening, closing and movement. Plugin content
keeps its own animation settings and still respects global reduced motion.
The dock's own animations have their styles under **Dock** below, and
**Studio → Dock → Behaviour** still switches the launch and attention feedback off;
wallpaper depth is controlled by the **Wallpaper depth** plugin.

Mandara's springs can change target halfway through a transition while keeping
their velocity. Damping controls overshoot and Animation speed controls timing;
fixed durations, easing curves and artificial delays are not applied to springs.
Drop-down panels and the sidebar bounce only as they open: closing, they move
at the same pace but stop as soon as they reach the bar or screen edge, so they
never swing back into view.

The config lives under `[motion]`, with `follow_system = false` and
`intensity = 1.0` by default. The seven `[motion.surfaces]` speeds default to
`1.0` and accept `0.0` through `3.0`. `[motion.choreography]` holds
`entrance` (`anchor`, `rise`, `drop`, `sweep` or `drift`; default `anchor`)
and `stagger`, `stretch` and `parallax` (`0.0` to `1.0`; default `0.0`).
Files without it load as before. For example:

```toml
[motion]
follow_system = true
intensity = 0.5

[motion.surfaces]
dock = 0.0
launcher = 1.5

[motion.choreography]
entrance = "rise"
stagger = 0.55
parallax = 0.4
```

## Windows

**Window animations** (the *Windows* group) sets how windows open, close,
move and switch workspaces: *Your compositor's own* (the default: Mandara
writes nothing), *Fade*, *Swell* (rise from below), *Beam* (a quick sideways
sweep), *Drift* (a soft, eased glide), *Snap* (zoom past and back),
*Liquid* (a springy zoom) or *Drop* (fall in and bounce). **Window animation
speed** plays the style faster or slower (0.25× to 3×).

These lines go only into Mandara's generated drop-in, never into your own
config, and only for compositors whose own checker accepted them:

| Compositor | What Mandara writes | Checked with |
| --- | --- | --- |
| MangoWM | `animation_type_open/close` (slide, zoom or fade), fades, durations, Bézier curves, zoom ratios, tag direction | `mango -p` |
| Niri | `window-open` / `window-close` (duration and curve), springs for `window-movement` and `workspace-switch` | `niri validate` (26.04) |
| Hyprland 0.55+ (Lua config) | `hl.curve` Bézier curves and `hl.animation` for windowsIn/Out/Move, fadeIn/Out and workspaces | `Hyprland --verify-config` (0.57) |

Older Hyprland setups (hyprlang) get none, since no Hyprland that reads that
format was available to check them; Studio says so. Sway, River, labwc,
Pinnacle and dwl have no window animations, COSMIC, Plasma, DriftWM, Jay and Zoolander set their
own, and Mandara can't set them on Umbriel, Aqueous or scroll yet: on those the
controls stay visible with the reason instead. With *Compositor → Effects →
Animations* off, nothing is written. MangoWM picks the edge a window slides from itself, and Niri has no
slide or zoom of its own, so it gets each style's timing and springs.

The config is `[compositor.look.windows]` with `style` (`compositor`, `fade`,
`swell`, `beam`, `drift`, `snap`, `liquid`, `drop`) and `speed`.

## Wallpaper change

The **Wallpaper change** card shows the same settings as *Studio →
Wallpaper*: random transition each change, the fixed transition, where it
starts and its length (`wallpaper.random_transition`, `transition`,
`transition_origin`, `crossfade_ms`). With **Random transition each change**
on, every wallpaper switch picks a different effect (never the same one
twice in a row when another choice exists); your chosen transition is kept
for when the toggle is off. A slideshow that uses its own transition still
uses that style.

| Transition | How it looks | Drawn by |
| --- | --- | --- |
| Fade | The new wallpaper fades in | Compositor |
| Wipe | The new wallpaper sweeps in from the reading side | Compositor |
| Grow | A rounded window opens from the centre while the new image settles from a slight zoom | GPU |
| Ripple | A wave spreads from the pointer or the centre, refracting both images, with a bright ring on its crest | GPU |
| Tide | A noise-edged wave rises from the bottom with foam on its crest | GPU |
| Tear | A jagged rip runs down the old image; both halves bend apart, then slide away and fall, with a paper-white torn edge and a drop shadow | GPU |
| Glitch | Scan bands shear sideways with a brief red and cyan split, then settle on the new image | GPU |
| Shatter | The old image cracks into 40 to 120 Voronoi shards (more on bigger screens and at a higher motion intensity) that burst from the origin, spin, catch the light on their edges and fall | GPU |
| Dissolve | The old image burns away along a noise edge that glows in the theme's accent | GPU |
| Sketch | See [below](#sketch-wallpaper-transition) | GPU |

The GPU transitions are one fragment shader that samples the old and new
desktops and computes each pixel, so there are no pieces and no seams
between them. The GPU wallpaper (`MANDARA_WALLPAPER_RENDERER=gpui`) draws
them itself. The default software wallpaper opens a temporary GPU surface
(`mandara-wallpaper-transition`, on the background layer just above the
wallpaper, with no input and no exclusive zone) only while one plays: its
first frame is exactly the desktop you had (wallpaper, clock, subject and
widgets) and its last exactly the new one, after which the planes take the
new desktop in one commit and the surface closes with its textures.
Nothing of it stays in memory or on the GPU. If that surface can't open,
the planes draw a cheaper equivalent instead: Ripple, Tide and Tear as a
crop of the new image, the others as a fade. After three failures in a row
the shell stops trying until it restarts; `MANDARA_WALLPAPER_OVERLAY=0`
turns the surface off. On MangoWM the generated config keeps compositor
animations, shadows and blur off this surface too.

Glitch never flashes: brightness pulses at most three times a second and
by at most 6 %, and every band switches from the old image to the new one
once. **Motion intensity** scales how far pieces move and how many shards
a Shatter makes. With reduced motion every change is a plain fade (None
still cuts). `transition_origin` is `center` or `pointer` (the pointer's
place on the desktop, else the centre).

## Dock

When the dock is on, the **Dock** group on the Motion page picks a style for
each of its animations. They play at the dock's speed under **Surface
transitions** (zero makes them instant), stop while the dock is hidden, and
with reduced motion every one of them is off: changes apply at once. At rest
the dock always sits exactly where and how it would without them.

| Setting | Styles (default first) | What moves |
| --- | --- | --- |
| **Opening apps** | *Bounce*, *Pulse*, *Ripple*, *Off* | A launching app's icon hops, swells and settles, or sends rings out from under it, until its first window appears |
| **Apps asking for attention** | *Bounce*, *Pulse*, *Wiggle*, *Off* | An app with an urgent window or a critical notification calls you in short bursts with a rest between them |
| **Running indicators** | *Grow*, *Fade*, *Instant* | The dots (or bar) under an app grow in as it opens windows and shrink away as it closes them |
| **Minimizing** | *Dip*, *Pulse*, *Off* | The app's icon squashes into the dock and springs back, or swells once, when one of its windows minimizes (the window's own animation is the compositor's) |
| **Adding and removing** | *Grow*, *Fade*, *Instant* | New icons grow in, removed ones shrink out, and the others slide over, also after you drag one to a new place |
| **Showing and hiding** | *Slide*, *Fade*, *Zoom* | The dock slides in from its edge, fades in place, or grows out of its edge while fading in, for auto-hide too |
| **Hover** | *Off*, *Lift*, *Highlight* | The icon under the pointer rises a little (`dock.hover_lift`, 0–16 px, 6 by default) or gets a soft plate behind it, on a spring, on top of magnification |

**Animate opening applications** and **Bounce for attention** in **Studio →
Dock** still turn the first two off, whatever their style. The icons the dock
shows when it opens appear at once; only icons that come and go afterwards
are animated.

The six presets from **Corniche tide** on each carry a matching set of dock
animations: Tide pulses and rolls icons in on springs, Lighthouse sends
ripples and fades, Felucca fades and sways for attention, Magnetic bounces,
wiggles and dips, Mercury pulses and zooms the dock out of its edge, and
Raindrop bounces, dips and zooms. The classic presets leave the dock as it is,
and no preset changes your **Hover** choice.

They live under `[dock.motion]`: `launch` (`bounce`, `pulse`, `ripple`,
`none`), `attention` (`bounce`, `pulse`, `wiggle`, `none`), `indicator`
(`spring`, `fade`, `none`), `minimize` (`dip`, `pulse`, `none`), `items`
(`spring`, `fade`, `none`), `reveal` (`slide`, `fade`, `scale`) and `hover`
(`none`, `lift`, `highlight`). Docks from before keep their bounces and
slide, gain the indicator, minimize and icon animations, and have no hover
feedback until you pick one:

```toml
[dock.motion]
launch = "ripple"
attention = "wiggle"
reveal = "scale"
```

## Sketch wallpaper transition

**Sketch** (the *Transition* choice in the **Wallpaper change** card, and in
**Studio → Wallpaper → Fit & effects**) draws line art of the new
wallpaper first, over the old one washed in paper or night, then fills the
image in. The lines are the picture's edges, found per pixel on the GPU.
When Mandara already has a mask of the wallpaper's subject (one you made, or
one the depth effect found the last time the wallpaper was shown), the
subject's contour is drawn first and stronger, and the rest of the lines
follow outward from it. A small helper image (the subject mask, the distance
from it and the distance from the nearest line, at half the screen's
resolution) is made once per change on the job that loads the wallpaper,
uploaded with the images and dropped.

| Setting | Choices (default first) | What it does |
| --- | --- | --- |
| **Line colour** | *Theme accent*, *Ink black*, *White*, *The wallpaper's own colour* | Dark lines draw over a paper-light wash, light ones over a dark wash |
| **Line thickness** | 2 px (0.5 to 6) | How thick the strokes are |
| **Glow** | on | A soft halo under the lines |
| **Drawing order** | *Subject first, then the background*, *Top to bottom*, *From the centre*, *From the pointer* | Which lines are drawn first |
| **Drawing vs filling** | 0.55 (0.2 to 0.85) | The share of **Transition length** spent drawing; the rest fills the image in |
| **Fill style** | *Watercolour bleed from the lines*, *Fade in*, *Wipe along the strokes* | How the image arrives once its lines are drawn |
| **Keep the outline** | off | Leaves a faint copy of the lines over the wallpaper afterwards (it does not animate) |

Sketch reads best with a longer **Transition length** (1.5 to 2 s). With
reduced motion it is a plain fade. The subject is drawn first only for
filled or stretched wallpapers (the mask doesn't line up with a centred,
fitted or tiled one); those draw their edges top to bottom instead. The
options live under `[wallpaper.sketch]`:

```toml
[wallpaper]
transition = "sketch"
crossfade_ms = 1800

[wallpaper.sketch]
ink = "wallpaper"        # accent, ink, white, wallpaper
line_width = 2.5
glow = true
draw_order = "subject"   # subject, top-down, center, pointer
draw_share = 0.55
fill_style = "bleed"     # fade, bleed, wipe
keep_outline = false
```
