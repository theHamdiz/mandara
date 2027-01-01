# Performance

Mandara's resource use depends on the display size, graphics driver, widgets
and open panels. Settled memory and startup peaks are different measurements.
The goal is at most 100 MiB, counted as below, from start through every
ordinary operation. An idle shell meets it; the start, and anything that
handles a full 4K picture, does not yet.

## Memory: the fair share

Mandara's memory is counted as its *fair share* (PSS in the kernel's words):
a page only Mandara uses counts whole, and a page it shares with other
programs counts by its part. The figures add up every Mandara process:
the shell, the lock screen, Studio, and helpers such as a video's decoder.

They were measured on 2026-12-26 with release builds, before and after the
work on memory in this version. The setup was a headless MangoWM session at
3840 × 2160, scale 1.5, with a Vulkan compositor on an RX 9070 XT and the
demo configuration. All processes were read every 2 to 4 ms from the first
moment on. "Highest" is the largest sum seen, and "settled" is what remains a
few seconds after the thing was closed again. Each operation ran on a shell
started just before it. When other programs need memory, the system can push
parts of an idle program out, which makes it look smaller than it is: a run in
which that happened to Mandara was thrown away and repeated. All figures are
MiB.

| What | Highest before | Highest now | Settled before | Settled now |
|---|---|---|---|---|
| First start ever | 148 | 107 | 97 | 94 |
| Every start after that | 156 | 102 | 94 | 94 |
| Main menu | 105 | 97 | 96 | 98 |
| Copying three 4K pictures | 133 | 92 | 92 | 92 |
| Wallpaper picker, first time | 144 | 138 | 97 | 97 |
| Wallpaper picker, again | 158 | 136 | 97 | 98 |
| Lock screen (its own process included) | 191 | 164 | 92 | 92 |
| Screenshot of the screen | 151 | 127 | 98 | 96 |
| Wallpaper change, 4K JPEG | 202 | 144 | 97 | 99 |
| Wallpaper change, 4K PNG | 207 | 145 | 99 | 101 |
| Wallpaper change, 24-megapixel photo | 209 | 142 | 98 | 99 |
| Wallpaper change, 8K progressive JPEG | 282 | 280 | 97 | 99 |
| Wallpaper change with a shader effect | 208 | 149 | 106 | 105 |
| Four quick wallpaper changes | 236 | 173 | 97 | 100 |
| Qur'an panel | 114 | 113 | 113 | 112 |
| Hadith panel | 138 | 115 | 133 | 111 |
| Searching all hadith | 152 | 154 | 152 | 154 |
| Jannah panel | 119 | 116 | 118 | 116 |
| 4K video wallpaper (its decoder included) | 692 | 332 | 105 | 107 |
| Studio (its own process included) | 157 | 138 | 102 | 104 |

The steps were measured again that evening on the same work merged with 0.66,
with the whole program already in the system's cache. Then more of its code
counts, and the sums read higher: 105 to 112 MiB for a start, 97 to 100
settled, 108 for the main menu, 103 for the three copied pictures, 125 to 130
for the wallpaper picker, 174 for the lock screen, 135 for a screenshot, 150
to 158 for a wallpaper change, 125 to 129 for the Qur'an, Hadith and Jannah
panels, 345 for a 4K video wallpaper and 150 with Studio open. What Mandara
allocates itself was the same as in the table.

About 70 MiB of the settled figures above is code and read-only data, most of
it needed only to start or to open one panel. Since 2026-12-28 Mandara lets go
of it eight seconds and a minute after the start, and then every ten minutes. It stays in the system's cache, and comes back without a read from
disk for as long as it is there; when other programs need that room, the
system may take it, as with any program's code. Three starts each, old and new
taking turns, at 1920 × 1200 with the demo configuration, 65 seconds in, MiB:

| | Before | Now |
|---|---|---|
| Fair share | 94, 95, 94 | 54, 55, 55 |
| Resident memory (RSS), shared parts counted whole | 126, 127, 126 | 67, 68, 68 |

How much of it comes back depends on the file system the program is installed
on, not on Mandara alone. Linux maps the code around the piece a program runs
as well: 64 KiB at a time on tmpfs, 256 KiB on a compressed Btrfs drive with
Linux 7.4. A shell in daily use there went from 109 to 41 MiB of shared memory
when its code was let go, and was at 107 MiB again 15 seconds later after 330
small page faults, none of them a read from disk. That code is the system's
file cache: it is counted for Mandara, and the system can take it back whenever
another program needs the room.

Since 2026-12-29 the functions a running shell calls also lie side by side in
the program ([how](releasing.md)), so the neighbourhood the kernel maps is
mostly code that is needed. The same code linked both ways, installed on a
compressed Btrfs drive, at 3840 × 2160, scale 1.5, four runs each, MiB:

| | Before | Now |
|---|---|---|
| Fair share, a minute after the start | 61 to 70 | 48 to 53 |
| Fair share after opening nine panels | 86 to 89 | 62 to 64 |
| Resident memory (RSS), a minute after the start | 84 to 94 | 71 to 77 |
| Resident memory after opening nine panels | 110 to 113 | 86 to 88 |
| Mandara's own code in memory after that | 39 to 41 | 15 to 16 |

Speed did not change: 0.48 s to a running shell, frames built in 0.03 ms
(95 % within 0.1 ms) and shown every 16.1 ms while panels opened, the same
processor time, and a few thousand fewer page faults. A desktop with more on it
adds what its settings, pictures and widgets need. This holds for the x86-64
downloads with glibc; the others keep their linker's order.

The first launcher, sidebar and media panel opened right afterwards at 4K were
as quick as before, over six rounds each: 95 % of frames within 16.6 ms on the
60 Hz display (16.8 before) and built within 0.24 ms (0.26 before).

What still goes past 100 MiB, and why:

- **Using a lot of Mandara at once.** Every panel brings in its own code, up
  to 85 MiB with one that shows a lot of Arabic text. That part goes again
  within ten minutes.
- **A start.** The first full-screen picture is 32 MiB at 4K. It counts for
  Mandara until the compositor holds it too.
- **Changing the wallpaper.** The new picture is on screen beside the old one
  while they fade.
- **A photo stored as one large progressive JPEG.** The format has to be
  decoded as a whole: an 8K one takes about 200 MiB for a moment.
- **The wallpaper picker** keeps the pictures it shows until it is closed.
- **The lock screen** is a process of its own, so that it can't be taken down
  by the shell. **Studio** is one too.
- **A screenshot** is held once as a picture while it is written.
- **The Qur'an, Hadith and Jannah panels** read in the Arabic fonts and their
  texts.
- **Searching all hadith** needs every collection in memory. They are let go
  soon after the last search.
- **A 4K video wallpaper.** Its decoder alone needs about 150 MiB, and a
  few decoded pictures wait ready so that none is missed.

What a person waits for, in milliseconds from the command, on the same builds
(the median of 3 to 6 tries, none while something was being compiled). A panel
appears with one screen refresh or the next, so a few milliseconds either way,
and 10 or 27 for the main menu, are the same speed:

| What | Before | Now |
|---|---|---|
| 4K JPEG wallpaper: the change begins | 186 | 138 |
| 24-megapixel wallpaper, first time: the change begins | 511 | 315 |
| 4K wallpaper with a shader effect: the change begins | 266 | 122 |
| 4K JPEG wallpaper: the fade is over | 867 | 816 |
| Wallpaper picker, first time: every preview is made | 359 | 271 |
| 1080p H.264 video wallpaper: it moves | 1510 | 1230 |
| Launcher opens | 26 | 28 |
| Notifications open | 12 | 12 |
| Main menu opens | 11 | 19 |
| Hadith panel opens, first time | 44 | 43 |
| Qur'an panel opens, first time | 29 | 29 |
| Jannah panel opens, first time | 61 | 61 |
| First search through all hadith | 1231 | 1250 |
| Screenshot of the screen is on the clipboard | 32 | 35 |

### What the compositor holds

Every program's windows also cost something in the compositor: it keeps the
pictures it is handed and puts them on the screen. Mandara's figures, in Studio
and in `mandara msg diagnostics memory`, are Mandara's own processes, so this
part is not in them. It was measured on Plasma 6.8 on 2027-01-01 with release
0.84.0, at 2880 × 1800, scale 1.5, on a small integrated GPU (Radeon, two
compute units), without a physical screen, a minute after the start, twice. The
GPU times are those of a release build that reports which parts of a frame
changed, which releases after 0.86 do, taken three times:

| | Plasma alone | With Mandara |
|---|---|---|
| Fair share of everything | under 440 MiB | under 500 MiB |
| of that, Mandara's processes | | under 65 MiB |
| Memory the GPU uses in all | under 310 MiB | under 410 MiB |
| GPU busy, of each second | 0 ms | under 4 ms |
| of that, KWin | 0 ms | under 2 ms |

KWin and Plasma's own shell took no more memory than before. Adding up the
video memory of every process shows more than there is: about 92 of the 100 MiB
listed for Mandara are the same pictures KWin lists as its own. The GPU works
when something on the bar changes, such as a clock with seconds or a moving
ring; with a bar that stays still it does nothing. Without that report
(`GPUI_WHOLE_FRAMES=1`, or a graphics driver that lacks
`VK_KHR_incremental_present`) every such change has the compositor put the whole
screen together again, and the GPU is busy for under 12 ms of each second.

To repeat the idle and start figures, run `cargo xtask resource-check`
([how](development.md)); it prints the fair share settled and at its highest.

## Historical release-profile measurements

These measurements include the removed process-wide page advice and
executable-cache discard. They do not establish a ceiling for current builds;
current RSS can differ. Both were removed because mappings can change during a
procfs scan and forced cache discard caused disk faults; what replaced them
releases program code only, and leaves it in the system's cache.
The tuned glibc allocator and post-eviction trim hook remain active.

Measured on 2026-11-06 with source `4b60bd5e4541` (the code merged for
v0.19.0), the normal optimized release profile, fat LTO and the tuned system
allocator. Each run used a fresh private home and the same warm shader cache.
The headless output was 3840 × 2160 at scale 1.5, with 23 active plugins out
of 77 registered. The fixture exercised the bar, sidebar, selected panels,
twenty notification-history entries and theme edits. The private session ran
offline with its system bus disabled, so real network, power and Bluetooth
services were not exercised. Integrations had no configured accounts or feeds;
this does not measure every plugin or an active video wallpaper.

| Measurement | Result |
|---|---|
| Startup peak RSS, three runs | Under 175 MiB |
| Settled bar RSS | Under 50 MiB |
| RSS after the panel and theme workload | Under 100 MiB |
| Video memory after that workload | Under 210 MiB |
| Threads after that workload | 27 |
| Typical sampled frame-build time | About 0.1 ms |

These figures include program code and shared libraries resident in the shell
process. Studio runs separately. The headless output was configured for
144 Hz; this is not verification on a physical 144 Hz display. Frame-build
timing measures CPU work and does not establish a display refresh-rate limit.
The stricter resource-check limits for RSS and anonymous memory still fail
after this workload; thread and idle-CPU checks pass.

## Earlier desktop measurement

The 2026-10-29 optimized build measured under 80 MiB RSS and under 190 MiB
video memory, about 0.1% idle CPU and 31 threads on a 4K MangoWM desktop at scale
1.5 with wallpaper, depth clock, bar, sidebar and notifications. Its sampled
frame builds were typically 0.10 ms and 0.22 ms at the 95th percentile.
That is a historical result from a different build and setup, not evidence
of an improvement or a current upper bound.

Studio → Performance shows the CPU, memory and video memory of all
Mandara's processes and the shell's frame times live, so you can check these
numbers on your machine (Studio itself is measured separately). Memory there is
the fair share too; on FreeBSD, which can't tell it, the resident memory:

<p align="center">
  <picture><source media="(prefers-color-scheme: light)" srcset="screenshots/studio-performance-light.webp"/><img src="screenshots/studio-performance.webp" alt="Studio Performance: the shell's CPU, memory, video memory and frame times" width="100%"/></picture>
  <br/>
  <sub>Studio → Performance in the demo session the screenshots are taken in.</sub>
</p>

The bar, dock, launcher, sidebar, notifications, wallpaper and widgets share
resources through these controls:

- **Hand-tuned glibc malloc.** We benchmarked mimalloc v2 and v3, jemalloc
  and glibc on the real shell. Tuned glibc won: at most 2 malloc arenas
  (`M_ARENA_MAX`) instead of one per thread, and a `malloc_trim(0)` every 30
  seconds that hands freed pages back to the kernel. It needs no other
  allocator in the build ([numbers](releasing.md#memory-allocator)).
- **A patched GPUI renderer.** `vendor/gpui_wgpu` is GPUI's wgpu renderer
  with six Mandara patches ([details and measurements](../vendor/gpui_wgpu/MANDARA-PATCHES.md)):
  path and anti-aliasing textures allocated lazily and sized to what is
  actually drawn (stock GPUI reserves ~166 MiB for a 4K surface that may
  never draw a path), configurable MSAA, small initial glyph/icon atlases
  that grow on demand, GPU suballocation blocks capped at 16 MiB instead
  of 64 MiB kept forever, and shaders and render pipelines built once and
  shared by every window instead of once per window. A full-screen shell
  surface needs about half the video memory of stock GPUI.
- **A wallpaper that costs no video memory.** The desktop background is
  painted in software on a separate thread into shared-memory buffers.
  Crossfades run inside the compositor (`wp_alpha_modifier_v1`). A still
  wallpaper's buffer is dropped once the compositor releases it. Only two
  surfaces keep a full-size copy: Niri's Overview backdrop (the only one with
  *Keep the wallpaper still*), and on Umbriel,
  whose overview mirrors only the root surface, that root. That removed a GPU
  window per display, about 130 MiB of swapchain at 4K.
- **A lean start.** Fallback fonts
  for other scripts load one face each until text in that script appears
  (2 font files at start instead of 52 for an English desktop), and a
  wallpaper is placed on screen without full-size copies of itself
  ([numbers](releasing.md#start-up-memory)). A wallpaper or depth mask
  smaller than the screen is scaled up one row at a time, not through a
  full-size float copy: a wallpaper switch on a 4K display peaks 80 MiB
  lower ([numbers](releasing.md#settled-memory-video-memory-and-residue)).
- **Few threads.** D-Bus, network and audio services share one service
  runtime with two workers, and GPUI's worker pool is capped at four.
- **Nothing ticks off screen.** Spectrum, graphs, timers and network
  sampling run only while you can see them.
- **Optimized releases.** Fat LTO, one codegen unit, stripped symbols, and
  `cargo native` for your exact CPU.

## Wallpaper depth model

The depth clock's *Model* mode ([details](plugins.md#wallpaper-depth)) runs
Depth Anything V2 Small once per wallpaper, in a helper process the shell
starts and forgets, so none of its memory is ever the shell's. Measured on a
Ryzen 9 9950X while the machine was busy compiling (load around 50), with
the optimized development build in the demo sandbox; the release build's
in-process model run took about 2.2 s per 4K wallpaper:

| | 4K JPEG | 8K PNG |
|---|---|---|
| Helper CPU time (one core, decode + model + write) | under 6 s | under 7 s |
| Helper wall time at idle priority | 4–17 s | 35 s |
| Helper peak memory | under 220 MiB | under 360 MiB |
| Shell after the run | no new threads, no helper left, resident memory back under its level before the run | same |

The wall time is mostly waiting: at `SCHED_IDLE` the helper only gets CPU
time nothing else wants. The download is 27 MB, once. A cached mask makes
every later start and wallpaper switch free; changing the clock depth
re-cuts the cached depth map without running the model.

Clipboard snapshots share immutable history between the service, panels and
launcher. Editing history creates a private copy; simply opening a panel does
not duplicate its text. Window previews transfer their pixel buffers to the
renderer and release closed-window images on the existing window-list events.

Palette copies and color transitions share the theme name. The displayed text
and saved palette format stay the same; custom names remain as written.

Input-region updates reuse their rectangle and pixel-bound buffers between
frames; unchanged regions do not reach the compositor. Process sampling keeps
small file buffers between updates and releases unusually large command-line
buffers after each sample. CPU tables are read through a fixed-size window
until EOF, so the number of CPUs is not limited by that window. These changes
do not establish a new memory ceiling; the release measurements above remain
the reference until the complete workload is measured again.

Snipping and eyedropper overlays reuse the captured frame instead of retaining
both RGBA and BGRA copies. Public login widgets similarly keep one painted CPU
buffer. GPUI uploads borrow those pixels directly until wgpu copies them into
its own staging storage. Native renderer features select Vulkan and GLES;
browser shader translation is excluded from Linux builds. These changes keep
the existing image resolution and rendering quality.

## Plugin view allocations

Clipboard rendering uses one layout for row previews and keyboard selection. Its search cache compares
borrowed keys and reuses index storage tied to the immutable history snapshot;
row event handlers clone their target and shared UI handle.
Media seek controls retain their geometry with the gesture state, separately for
panel and sidebar views. Network charts borrow the sampler's history rather
than copying its samples when labels change. Prayer times keep six time
labels in an array and resolve settings once per config, language or UTC-offset
change; selecting the surrounding prayers traverses the existing schedules.
Album art, sharing thumbnails and dock previews consume resized image buffers;
their dimensions, filters and pixel output stay the same. Temperature rows
borrow paired reading and label slices, including the partial last row.
Workspace labels, active-window titles, network units, world clocks and break
styles parse borrowed setting text. Feed, home-control and translator settings
keep owned text only for values that outlive the config read. Feed and faith
plugin settings share a small config/language cache. Home controls also share
non-secret settings with queued requests, avoiding copied favourite lists. The weak key lets the old
config fields drop with their last strong owner, but its inline Arc allocation
remains until the key is replaced or cleared; cache tests print those type sizes.
Daily progress snapshots use the saved-state generation, date and week start,
so hover and animation frames do not reformat the same date keys. Keyboard
badges compare reported/custom labels before copying, and Phone Connect
filters borrowed devices without an intermediate row list.

`cargo test -p mandara-ui --test plugin_allocations -- --nocapture` compares
the former temporary expressions with warm state reuse on the test thread.
It reports allocation calls and requested bytes, not process RSS. Frame and
interaction speed still need matched release measurements before describing a
performance improvement.

Bar corner geometry uses inline storage for its two joins, and capsule bounds
are computed directly from visible slots. Allocation and release timing checks
cover these paths; process-wide resource figures above retain their recorded
build and workload scope.

Font defaults share an immutable empty OpenType feature list. Clocks and
counters share their tabular-number features as well; custom edits use copy
on write. Their allocation tests keep the former allocating expressions as
positive controls and check wire values and independent edits. These controls
measure specific operations, with release frame and resource acceptance kept
separate from the allocation counts.

Plugin lifecycle watches retain only their enabled, disabled and removed
lists. Other preferences compare borrowed lists and leave plugin lifetimes
alone, without copying or retaining the full settings table.

Presentation mode watches only its enabled and automatic-sharing choices.
Soundscapes and progress text caches include their resolved language, while
progress colours resolve from the live palette. Progress grouping traverses
borrowed tasks without allocating an ordering list.

## Rules for plugin code

Every file that registers a plugin starts with these rules, written for AI
agents and for people alike, and the other files under
`crates/mandara-ui/src/plugins/` point here. Each rule is a mistake that was
made in a plugin and fixed. The test `plugin_rules` checks that the text is
there. For a new plugin, let it add the text:

```bash
MANDARA_PLUGIN_RULES_WRITE=1 cargo test -p mandara-ui --test plugin_rules
```

1. **Redraw only for what is shown.** `model_view` redraws for the theme, the
   settings and the shell's own state. `domain_view(Domains::…)` adds the parts
   of the hub you name, so name exactly those the view reads. Follow any other
   entity with `follow`, or with `follow_with` when only some of its changes
   show. Don't add a view that redraws for every change in the shell, such as a
   window title or a volume step. Before narrowing a view, list everything it
   reads, helpers included. An update that no longer arrives is a bug.
2. **Tell one view, not all of them.** `cx.refresh_windows()` and
   `window.refresh()` draw everything again. Notify the view that changed, and
   only if something visible changed. The test names the few places that may.
3. **No repeated work per frame.** Borrow settings, state and lists. Parsing,
   sorting and formatting happen when their input changes, and the result is
   kept by that input.
4. **Move small things on their own.** `Window::paint_live` repaints a pulse, a
   countdown or a chart without the view around it. `panel_fx::redraw_in` wakes
   a view at its next visible step. A timer started in every frame piles up.
5. **Nothing goes on unseen.** Timers, polls, threads, sound taps and decoded
   pictures end when the panel closes or the plugin is switched off, and rest
   while the screen is locked or dark.
6. **The UI thread only draws.** Files, processes, the network and parsing run
   in the background, and read no more than is shown.
7. **Measure.** Compare release builds of before and after: time on the
   processor, allocations and memory. Memory is never saved by making something
   slower, and Mandara keeps its tuned glibc allocator.
