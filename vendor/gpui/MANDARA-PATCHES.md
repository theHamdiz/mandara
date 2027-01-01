# Mandara patches to `gpui`

Vendored from [zed-industries/zed](https://github.com/zed-industries/zed) at
`ec86047d67acd6fddd81392f44ed6ebcc6e7f531` (`crates/gpui`, Apache-2.0, see
`LICENSE-APACHE`) and wired in through the workspace's
`[patch."https://github.com/zed-industries/zed"]`, next to the vendored
renderer (`vendor/gpui_wgpu`, whose patch 9 is the GPU half of patch 1 here). Every
source change is marked `Mandara patch` in a comment. Only `crates/gpui` is
vendored; every other Zed crate (`gpui_platform`, `gpui_linux`, `gpui_macros`,
`refineable`, `collections`, …) still comes from the same git revision and is
built against this copy through the patch.

## 1. Rounded content masks (`window.rs`, `style.rs`)

Upstream `ContentMask` is only a rectangle, so a `.rounded_*()`
`.overflow_hidden()` card clipped its children to its *bounding box*: a cover
image, a colour band or a hover fill that reached the card's edge was drawn as
a square over the card's rounded corners.

* `ContentMask<P>` gains `corner_radii: Corners<P>` (`#[repr(C)]`, after
  `bounds`; all zero by default, which is exactly upstream's rectangle).
  `ContentMask::rect(bounds)` builds a rectangular mask, `is_rounded()` tells
  them apart, `scale()` scales the radii with the bounds.
* `Style::overflow_mask` returns the element's own radii when overflow is not
  visible on **both** axes, resolved and clamped exactly as `Style::paint`
  resolves them for the background (`rounded_full` becomes half the shorter
  side). When a visible border insets the mask, each radius shrinks by the
  wider of its two adjacent border widths (the circular arc inside the
  border's inner edge). One hidden axis keeps upstream's square clip.
* `ContentMask::intersect` (nesting in `with_content_mask`) intersects the
  bounds and gives each corner of the result the rounding of the mask(s) whose
  corner it is: the larger radius when both masks share it (within
  `CONTENT_MASK_CORNER_EPSILON`, 0.5 logical px), that mask's radius when only
  one does, and zero when neither does (one mask's straight edge cuts across
  the other). The SDF stays exact for a corner taken from one mask even when
  its radius exceeds half the intersected size, because the corner's circle
  keeps its centre. Approximation: a rounded corner that the other mask's edge
  crosses *near*, not at, the corner is treated as square there.
  `ContentMask<ScaledPixels>::intersect(other, scale_factor)` does the same in
  device pixels.
* `snapped_content_mask` snaps a rounded mask with `snap_bounds` (rounding,
  as `paint_quad` snaps the container's own background) instead of
  `cover_bounds` (floor / ceil), so the clip coincides with the painted edge
  rather than leaving up to a device pixel of child content outside it.
  Rectangular masks are unchanged.
* `paint_quad` does not split a border-only quad into edge strips when its
  mask is rounded (a strip-sized mask cannot carry the parent's arcs); the
  underline exclusion spans intersect with the mask instead of replacing it.
* The 13 `ContentMask { bounds }` literals (window, list, uniform list, debug
  overlay, style, tests) use `ContentMask::rect`.

The scene's primitive structs embed `ContentMask<ScaledPixels>`, so every one
grows by 16 bytes (`Quad` 160 → 176, `Shadow` / `MonochromeSprite` /
`SubpixelSprite` 112 → 128, `Underline` 64 → 80, `PolychromeSprite`
96 → 112). The vendored `gpui_wgpu` mirrors that layout; upstream's Metal
renderer (`gpui_apple`, macOS only, never built for Mandara) does not.

## 2. Hover styles without an id (`elements/div.rs`)

At this revision `Interactivity::paint` only notifies the view when an
element's `.hover()` state flips if the element has element state, that is an
`.id()`: the listener compares the hit test against `hover_state`, which lives
in the element state, and without it does nothing. The hover style itself is
still resolved at paint from the hitbox, so an id-less hoverable element (every
setting row in Mandara Studio, many shell list rows) showed its hover only when
something else re-rendered its view: a scroll, a timer, the pointer entering
the window. Moving the pointer from one row to the next left the highlight on
the first one (theHamdiz/mandara#2). `group_hover` without an id was already
covered (`paint_hover_group_handler`), and `.on_hover` listeners have their own
path.

* For an element with a hover style and no `hover_state`, the paint step records
  whether the hitbox is hovered in the frame being painted (the hit test is
  taken before paint, the same value the style was resolved from), and the
  mouse-move listener notifies the current view when that flips, exactly like
  upstream's text-element hover listener and group-hover handler. Elements with
  an id keep the `hover_state` path; cursor-only elements (no hover style)
  still never notify.
* Cost: one comparison per hoverable element per mouse move, as before, and a
  re-render of the containing view only on an enter or leave, never while the
  pointer moves within an element. A cached view (`.cached(..)`) re-renders on
  its own, without its parent's cache key changing.

## 3. Image decoders for GPUI's own formats only (`Cargo.toml`)

Upstream enables nearly every decoder of the `image` crate (Zed's image viewer
opens all of them). `Image` and `ImageFormat` here name PNG, JPEG, WebP, GIF,
SVG, BMP, TIFF, ICO and PNM, and Mandara itself only loads PNG, JPEG, WebP,
GIF, BMP and SVG (wallpapers, avatars, album art, icons, thumbnails), so the
DDS, EXR, farbfeld, HDR, QOI and TGA decoders are dropped. `img()` still
decodes every format `ImageFormat` names, so a clipboard or notification image
in one of them keeps its preview; a file in a dropped format fails to load like
any other unsupported file. The `rayon` feature is off too: nothing here uses
`image`'s parallel iterators. Together with `vendor/pure-onnx-ocr`'s patch 1
(which stops the OCR engine turning on all of the `image` crate's default
formats) this takes `exr`, `qoi`, `pulp`, `zune-inflate`, `lebe`, `bit_field`
and their helpers out of the build.

## 4. Fractional bounds for SDF curves (`window.rs`, `window/subpixel.rs`)

`paint_quad` aligns layout rectangles to device pixels. Applying that rule
separately to every dot in the Power charge arc moves neighbouring centers
by different amounts and leaves an uneven contour, especially at 1× scale.

`Window::paint_subpixel_quad` keeps those bounds at their fractional device
coordinates. It shares insertion with `paint_quad`: opacity, content masks,
stroke widths and border handling use the same code. Ordinary layout quads
still use their existing pixel alignment. No primitive format or shader
changes are needed; SDF quads already accept floating-point bounds.

The Power painter uses this method for its round marks. It keeps the same
geometry, number of quads and colour interpolation.

## 5. Current atomic update API (`profiler.rs`, `profiler/journal.rs`)

The profiler's three atomic updates use `try_update`, the current stable
name for the deprecated `fetch_update` alias. Ordering and retry behavior
are unchanged. This keeps standalone renderer and GPUI tests free of
Rust 1.99 deprecation warnings without suppressing the lint.

## 6. Stop a frame when its window closes (`window.rs`)

A view can remove its window while drawing its final fade frame. The frame
callback now returns after that draw, before updating or waking the removed
window again. This avoids a spurious `window not found` error when leaving
the screenshot overlay. The same goes for every other step: a window closed
by a next-frame callback, directly or through an observer (a panel whose fade
ended), or one whose last frame request was still on its way, ends the frame
without an error. The regression tests close a view during a real platform
frame callback and from a next-frame callback, and check that nothing is
logged and no further frame wake is sent.

## 7. Transition primitive (`scene.rs`, `window.rs`)

A wallpaper change used to be drawn as dozens to hundreds of image quads,
each the same full-screen image through its own clip: seams between the
pieces, axis-aligned "shards", block-shaped dissolves. The scene now has a
primitive for a per-pixel transition between two full-size images, and the
vendored renderer (`gpui_wgpu` patch 16) draws it with one fragment shader.

* `TransitionSprite { order, pad, bounds, content_mask, from, to, aux,
  params }`: three atlas tiles (outgoing image, incoming image, an optional
  helper image, `to` again without one) and `TransitionParams`, plain data:
  kind (`TRANSITION_KIND_*`, fade to sketch), `TRANSITION_FLAG_*` bits
  (helper bound, subject mask, RTL, glow), linear progress, seconds since
  the start, origin and focus points (fractions of the bounds), seed, motion
  intensity, device scale, line width, line / glow / wash colours, Sketch's
  drawing share, fill style and order, and Shatter's grid
  (`TRANSITION_MAX_SHARDS` = 128 cells at most).
* `Scene::transitions`, `Primitive::Transition`, `PrimitiveKind::Transition`
  and `PrimitiveBatch::Transitions`: one batch per sprite (each binds its
  own textures). Cleared, shrunk and sorted with the other lists.
* `Window::paint_transition(bounds, from, to, aux, params) -> Result<bool>`
  takes each image as a `TransitionImage { id, size, bytes }`: the atlas
  gets it the first time (`get_or_insert_with`, which since `gpui_wgpu`
  patch 13 copies to wgpu's staging memory before returning), so the
  caller frees its pixels after that frame. An image the atlas no longer
  has and whose bytes are gone (the atlas was cleared after a device loss)
  returns `Ok(false)` and paints nothing: the caller ends its transition.
  `Window::drop_transition_image(id)` removes one; a full-size image owns
  its atlas texture, which goes with it.
* Other renderers: only the vendored `gpui_wgpu` consumes `PrimitiveBatch`
  in Mandara's build; upstream's Metal and DirectX renderers are not built.

## 14. Boxed transition primitive (`scene.rs`)

Patch 7 stored `TransitionSprite` (about 270 bytes: three atlas tiles, the
parameters, bounds and mask) inline in `Primitive`, which grew every primitive
by about half (`Quad`, the largest before, is 176 bytes). Each primitive is
kept twice per frame (in its typed list and in `paint_operations`) and copied
on every insert and on every replay of a cached view. `Primitive::Transition`
now holds a `Box<TransitionSprite>`; the typed `Scene::transitions` list keeps
the plain sprites, and a transition is a few seconds of a wallpaper change.

## 15. Invalidate line layout cache when default fallbacks change (`platform.rs`, `text_system/line_layout.rs`)

`LineLayoutCache::clear_if_font_generation_changed` previously tracked only
`TextSystem::font_generation` (from `add_fonts`), so updating the platform's
default font fallback chain (e.g., changing the configured Arabic font live in
Mandara Studio) left stale shaped `LineLayout` entries cached across frames.
`PlatformTextSystem::font_fallbacks_generation` defaults to `0`, is overridden
by `gpui_wgpu::CosmicTextSystem` (`DEFAULT_FALLBACKS_GENERATION`), and is
checked alongside `font_generation` so changing fallbacks immediately drops old
cached line layouts.

## 16. Turned and cut sprites (`scene.rs`, `window.rs`)

Upstream can turn a monochrome sprite (an SVG icon) but draws images only
upright and clipped to rectangles. Mandara's wallpaper picker shows pictures
as wedges fanning out from a hub (cut along two lines) and as cards turned
along an arc; shaping copies on the CPU would mean a cached file per picture,
size and angle, re-made every frame the fan turns. The GPU does it instead
(`gpui_wgpu` patch 22).

* `PolychromeSprite` gains `transformation: TransformationMatrix` (like
  `MonochromeSprite`'s, in device pixels; the unit matrix leaves it in
  place) and `clip_planes: [ClipPlane; 2]`. `ClipPlane { normal, offset,
  pad }` keeps a pixel `p` where `normal · p + offset ≥ 0`, fading over one
  pixel across the line; the default keeps everything, and
  `ClipPlane::through(point, normal)` builds one. The sprite grows from 112
  to 168 bytes; `Primitive`, sized by `Quad` (176), does not.
* `Window::with_sprite_geometry(SpriteGeometry, f)` (paint phase) sets what
  the images, glyphs and icons painted inside `f` get: `rotation` (clockwise)
  around `origin`, and up to two cuts (`HalfPlane { point, normal }`, window
  coordinates, applied to images only). The innermost call wins. Quads,
  shadows, borders, underlines and paths are untouched. `paint_image` and
  `paint_emoji` fill both new fields from it; `paint_glyph` turns monochrome
  and subpixel glyphs, and turned text is drawn in grayscale (subpixel
  colour fringes do not survive a turn); `paint_svg` composes its own
  transformation after it. Outside the scope every sprite carries the unit
  matrix and default cuts, exactly upstream's output.
* `Scene::insert_primitive` culls a turned image and gives it its draw
  order by `PolychromeSprite::drawn_bounds`: the axis-aligned hull of its
  turned corners, widened by `TURNED_SPRITE_MARGIN` (1 device pixel, the
  margin `gpui_wgpu` draws past its edges). An upright sprite's is exactly
  its bounds, so everything else is ordered as before. Without it a turned
  card was culled when only its upright box left the mask, and a quad
  painted later over a corner that only the turn reached was drawn under
  it. Hit testing and layout still use the untransformed bounds.
* Monochrome and subpixel sprites (glyphs and icons, which the scope turns
  too, as does an SVG's own transformation) are culled and ordered the same
  way, by the hull of their transformed corners with no margin (the
  renderer draws them exactly to their edges). Under the unit matrix it is
  exactly their bounds, so upright text and icons are unchanged. Before, a
  turned label or icon was culled when only its upright box left the mask.

* A layer (`Window::paint_layer`, which every line of text paints in) is
  ordered by its upright bounds, and everything in it shares that order.
  A sprite turned past those bounds (a turned label's glyphs) left the
  part outside them uncovered: a primitive painted later over only that
  part was ordered under the line, and one painted before it over only
  that part (ordered above the line's upright box) was drawn over the
  glyph, as was an image painted before it that shared the layer's order
  (their bounds apart): within one order, images draw after glyphs.
  `Scene` now keeps each active layer's bounds with its order. A turned
  sprite whose footprint reaches past its layer's bounds is ordered one
  above whatever lies under its footprint, the layer's own coverage
  included (`BoundsTree::max_order_under`), and the layer goes on at that
  order: what it paints afterwards, upright or turned, keeps its place
  over the sprite (painted earlier, at the layer's first order, it stays
  under). The footprint joins the order tree at that order
  (`BoundsTree::insert_with_order`), and the layer's bounds do once, at the
  order the layer ends at, when it is popped, so later primitives over
  either the line or the turned glyph are ordered over them. A layer that
  no sprite turns out of is untouched: its primitives keep its order and
  coverage, as upstream. A turned glyph that leaves its line costs one
  tree query and one insert, what upstream spends on every primitive
  painted outside a layer; it takes a new order only when something at or
  above the layer's current order lies under it (an earlier glyph's
  footprint, or other content).
* Text culls each glyph against the content mask before painting it
  (`text_system/line.rs`, the guard shared by glyphs and emoji). It tested
  the glyph's upright box at the line's top, so text turned into the mask
  from outside it was skipped. Upright, it still does (`Window::turns_sprites`
  is false: no work added). Under a turn it tests
  `Window::sprite_footprint` of a box around the point the glyph is painted
  at (on its baseline, so tall lines are right too), reaching as far as the
  font's largest glyph each way: wherever the glyph's ink lies, the box
  holds it, whatever the text system's bounding-box convention. A glyph it
  keeps that is still off the mask is culled exactly in
  `Scene::insert_primitive`. The other paint paths need no change:
  quads, shadows, borders, paths, underlines and strikethroughs are never
  turned, so their upright culls are where they are drawn, and images, SVG
  icons and emoji are culled only in `Scene::insert_primitive`, by their
  turned footprint.

Tests: `scene::tests::clip_planes_and_sprite_turns` (a cut's side and
distance, the default keeping everything, a quarter turn at 2× landing on
the right device pixel) and
`scene::tests::turned_sprites_are_ordered_and_culled_by_their_turned_footprint`
(the hull of a quarter-turned bar; a later quad over its turned end is
ordered over it while the upright bar shares its order; a bar outside the
mask upright but turned into it is kept) and
`scene::tests::turned_glyphs_and_icons_are_culled_and_ordered_by_their_turned_footprint`
(the same for monochrome and subpixel sprites: a bar outside the mask
upright but turned into it is kept, a later quad over its turned end is
ordered over it, upright ones keep their bounds and order) and
`scene::tests::a_layer_covers_its_turned_sprites` (a quad painted after a
line over only its turned glyph's footprint is ordered over it, a card
painted before it there is ordered under it, and upright the layer's order
and coverage are unchanged),
`scene::tests::a_turned_sprite_goes_over_earlier_content_sharing_its_order`
(an image and a line apart share an order; the glyph turned onto the image
draws over it, the glyph painted before the turn keeps the layer's order,
the glyph and image the line paints afterwards draw over the turned one,
and a glyph painted after the line over its upright part draws over all of
it, checked down to the batches),
`text_system::line::tests::turned_text_is_culled_around_its_baseline` (a
40 px line turned into a mask its turned top misses: drawn),
`text_system::line::tests::turned_glyphs_are_culled_where_they_are_drawn`
(at five scales: a glyph box above the mask is skipped upright and kept
turned into it, and an unturned scope returns its bounds exactly) and
`text_system::line::tests::painted_text_turned_into_the_mask_is_drawn`
(`paint_line` itself, through a test text system whose glyphs rasterize to
boxes: a line above its mask makes no sprites upright or under a zero turn,
and both glyphs turned half around into it; it fails with the upright
guard); the drawing itself is tested
headless in `gpui_wgpu` (patch 22). The scene test module's `TransitionSprite` fixture
now fills `ContentMask::corner_radii` too, so the module compiles again.

## Tests

`elements::div::tests::hover_without_an_id_updates_its_cached_view` (patch 2,
`TestAppContext`): a cached child view with one id-less `.hover(bg)` element
re-renders once on enter and once on leave, not on motion within it, and the
painted frame carries the hover background exactly while hovered. It fails
without the patch.

`window::mandara_rounded_mask_tests` (unit and `TestAppContext`):

* intersection: rectangles stay rectangles; a child filling a rounded parent
  keeps the parent's corners; shared corners take the larger radius and the
  operation is symmetric; a card scrolled half out of a rectangular viewport
  keeps its top corners and gets square bottom ones; corners within the
  epsilon count as shared and 2 px away do not; disjoint masks are empty and
  unrounded; device-pixel intersection scales the epsilon;
* `scale` scales bounds and radii;
* a real `div().rounded(..).overflow_hidden()` gives its child a rounded mask,
  `rounded_full` clamps, a visible border insets the mask and shrinks the
  radii, at 1.5× the child's quad carries a device-pixel mask snapped onto the
  card's own background quad, and without overflow (or with one hidden axis)
  nothing is rounded.

`scene::tests` (patch 14): `Primitive` is no bigger than its largest variant
other than the transition, and transitions keep their draw order through a
replay.

`window::subpixel::tests::fractional_sdf_bounds_keep_the_legacy_clip_and_opacity`
checks actual painted scene quads at 1×, 1.25×, 1.5× and 2×: precise bounds,
unchanged legacy snapping, rounded clipping, opacity, radii and border widths.

The library suite passes 540 tests with two existing ignores. Like `gpui_wgpu`, some tests `include_bytes!` Zed's
`assets/`, so run them from a copy laid out like Zed's tree (the vendored
renderer's `[patch]` points at `../gpui`, so copy both):

```sh
mkdir -p /tmp/zt/crates && ln -s ~/.cargo/git/checkouts/zed-*/ec86047/assets /tmp/zt/assets
cp -r vendor/gpui vendor/gpui_wgpu /tmp/zt/crates/
CARGO_TARGET_DIR=/tmp/zt/target cargo test --manifest-path /tmp/zt/crates/gpui/Cargo.toml --features test-support --lib
CARGO_TARGET_DIR=/tmp/zt/target cargo test --manifest-path /tmp/zt/crates/gpui_wgpu/Cargo.toml --features test-support
```

## 22. Shared empty font features (`text_system/font_features.rs`)

`font()` and `TextStyle::default()` previously allocated a new `Arc<Vec<_>>`
for every empty feature list. Their defaults now share one immutable list;
deserializing an empty list uses it too. The stored type, hashing, equality
and serialized values stay the same. In-tree readers never depend on unique
Arc ownership. Code editing a returned list must use `Arc::make_mut`, which
preserves the defaults and other fonts. Mandara also shares its immutable
tabular-number feature list instead of rebuilding its vector and tag string.

Mandara's `framework_allocations` tests exercise default construction with a
live allocating control, empty and configured wire values, hash equality,
and independent edits. Release frame and memory measurements remain a separate
acceptance step; operation allocation counts are not whole-frame counts.

## 8. Releasing decoded images (`app.rs`, `elements/img.rs`, `platform.rs`)

Upstream can drop an image's texture only through a `&mut Window` that is
being updated, and `remove_asset` alone leaves the texture in every atlas.
Views that release a page's pictures when it closes (Studio) run inside a
window update, so their own atlas kept every texture.

* `App::loaded_asset::<A>(source)` returns a finished asset's result without
  starting a load (`fetch_asset` starts one for an uncached source).
* `ImageSource::evict(cx)` drops the decoded image from every window's atlas
  that is not leased at the moment, then removes the asset. It never starts a
  decode; a pending load is forgotten, so its result is never uploaded. Call
  it from `App::defer` to reach the window that is updating.
* `decode_static_image_from_decoder` moves its one frame into the frame list.
  `SmallVec::from_elem(frame, 1)` cloned it, so every static decode (PNG,
  JPEG, WebP, BMP, TIFF, ICO) briefly held two full-size BGRA copies.

`elements::img` tests cover eviction of loaded and uncached images and the
single moved frame.

## 9. Painting a clipping container's own outline (`window.rs`)

A card that clips its children to rounded corners (patch 1) and draws its
own cut or squircle outline as a child canvas had that outline clipped by its
own rounded mask too, so the cut corners and squircles came out rounded.

* `ContentMask::<Pixels>::outline_within(outer)` is `outer` intersected with
  the rectangle of `self`: the clip of the ancestors within the container,
  without the container's own corner radii.
* `Window::with_outer_content_mask(f)` runs `f` under `outline_within` of the
  innermost content mask and the one before it, then restores the stack. Only
  a child painting its clipping container's own outline calls it, so the
  innermost mask is that container's.

Mandara's `components::surfaces` tests cover the mask (a card flush with a
rounded panel's corner keeps that corner and loses only its own rounding).

## 10. FreeBSD uses the Linux platform's layer shell and queue (`gpui.rs`, `platform.rs`, `window.rs`)

Upstream's Linux platform (`gpui_linux`, chosen by `gpui_platform` for
`any(target_os = "linux", target_os = "freebsd")`) also serves FreeBSD, but a
few items it needs from this crate were gated on `target_os = "linux"` alone,
so a FreeBSD build of `gpui_linux` failed: the priority queue its dispatcher
uses, and the Wayland layer-shell types its Wayland client creates layer
surfaces with. Each cfg now reads `any(target_os = "linux", target_os =
"freebsd")`:

* `mod queue` and `pub use queue::{PriorityQueueReceiver, PriorityQueueSender}`
  (`gpui.rs`);
* `pub mod layer_shell`, `PlatformWindow::set_exclusive_edge` and
  `WindowKind::LayerShell` (`platform.rs`), still behind `feature = "wayland"`;
* `Window::set_exclusive_edge` (`window.rs`);
* `PlatformScreenCaptureFrame` with `screen-capture` (`platform.rs`), whose
  `scap_screen_capture` module upstream already builds on FreeBSD.

Linux is unchanged: every item keeps its Linux cfg. Nothing in `gpui_linux`
or `gpui_wgpu` needed changing; both already treat FreeBSD like Linux
(Wayland client, `wl_touch`, fonts, input, the wgpu renderer). The FreeBSD
check in CI (`cargo clippy --workspace --all-targets --target
x86_64-unknown-freebsd`) covers this patch.

## 11. Forgetting dropped views (`app.rs`, `app/entity_map.rs`)

Mandara builds its sidebar cards when the sidebar opens and drops them when
it closes, so views come and go all session. Two things kept a trace of each
dropped view:

* `App::notify(id)` takes the entity's window invalidators and always put
  the entry back, so notifying an entity after it was released (a redraw
  timer that fires late, a model telling the views it remembers) left one
  empty `window_invalidators_by_entity` entry per dead id for good. An empty
  list is now removed instead; a live entity's list is put back as before.
* Hosts that remember views by `EntityId` to notify them later had no way to
  tell a dropped one. `App::entity_alive(id)` (through
  `EntityMap::is_alive`) says whether the entity still has a strong handle,
  so they can forget it.

Behaviour is otherwise unchanged: an empty entry and a missing one mean the
same to every reader of the map. `app::test::notifying_a_dropped_entity_leaves_no_trace`
covers both.

## 12. Giving back a large frame's room (`window.rs`, `arena.rs`, `taffy.rs`, `scene.rs`, `key_dispatch.rs`, `bounds_tree.rs`)

A window keeps the capacity its largest frame needed: the element arena's
1 MiB chunks, the layout tree's node storage, the dispatch tree, the scene's
primitive lists and the frame's listener and hitbox lists are cleared every
frame but never shrink. That is right while a surface shows (no allocation per
frame), but after Mandara's sidebar closes the room its cards needed (a Sudoku
board is thousands of elements) stayed for good, about 1.2 MiB for one card.

`Window::shrink_frame_buffers(cx)` frees that spare room once, at a lifecycle
boundary the host chooses: both frames shrink to their contents
(`Frame::shrink_to_fit`, with `DispatchTree`, `Scene` and `BoundsTree`
helpers), the layout engine starts from a fresh tree (which the next frame
fills again, see patch 32) and the arena keeps only its first chunk
(`Arena::shrink`, which does nothing while a draw holds it or anything is
allocated in it). It does nothing during a draw. Frames are unchanged
otherwise, and a surface that shows again grows the room back on its first
frame.

The shell calls it at two boundaries: when the sidebar's cards are released,
and `RELEASE_AFTER` after a bar panel finished closing with the sidebar shut
(`ShellView::release_panel_frames`). Opening the Clock, Language and
Resources panels in turn left about 2 MiB of layout nodes, scene lists and
dispatch-tree nodes behind in the output's window (a live-allocation
diff by call site, from a malloc-interposing profiler, on a headless Umbriel
session, 3840 × 2160 at 1.5).

## 13. Data drops, typed drags and moving layer surfaces (`interactive.rs`, `window.rs`, `platform.rs`, `platform/test/window.rs`)

Upstream takes only local files from other programs (`text/uri-list` as
`ExternalPaths`) and can hand only files to them (`ExternalDragPayload::Files`);
a layer surface can't move once mapped. Mandara's Stash shelves take anything
dragged in, give anything back out, and follow the pointer around the screen.

* **Data in.** `ExternalData` is the value of a drag of anything that is not
  a list of local files (text, HTML, links, pictures, any MIME type), over a
  window that opted in with `Window::set_accepts_data_drops(true)` (default
  off, so every other window still refuses such drags). It lists the offered
  MIME types and `receive(mime)` returns a stream to read off the UI thread;
  the platform's transfer (`ExternalDataSource`) stays open until the last
  clone is dropped. `FileDropEvent::DataEntered` becomes an internal drag of
  `ExternalData` exactly as `Entered` becomes one of `ExternalPaths`, so
  `.on_drop::<ExternalData>()`, `.drag_over::<ExternalData>()` and
  `.on_drag_move::<ExternalData>()` work. File drags are unchanged.
* **Data out.** `ExternalDragPayload::Data(DragData)` offers several MIME types
  at once (`DragOffer`, the first of a type wins), each from shared bytes or a
  file streamed when the receiver asks (`DragContent::File`), so a large
  picture is never held in memory. `FileDropEvent::Delivered` reaches the
  source window just before `Ended` when the receiver took the drop and
  moved the data (the shelf removes items moved out; a copy leaves them).
* **Moving layer surfaces.** `Window::set_layer_margin((top, right, bottom,
  left))` sets a layer surface's margins and commits at once
  (`PlatformWindow::set_layer_margin`, a no-op elsewhere).

The test window ignores data drags; the platform side is in
`vendor/gpui_linux` (its patch 2), with tests.

## 23. Where the focused element is (`window.rs`, `elements/div.rs`)

Upstream moves keyboard focus with `focus_next` / `focus_prev` but never says
where the newly focused element is, so a scrolling page can't bring a control
reached with Tab into view.

* While an element that tracks a focus handle is prepainted, the focused one
  records its bounds and the content mask its parents set (the viewport of
  the scroller it sits in) in the frame (`Frame::focused_bounds`, cleared
  with the frame).
* `Window::focused_bounds()` returns both from the last drawn frame, only
  when that frame was drawn with the current focus (`None` right after focus
  moves, until the next frame, and when the focused element sits in a
  reused, cached subtree).

Mandara Studio uses it to scroll its settings page after Tab.

## 17. Font files that come and go (`platform.rs`, `text_system.rs`)

`TextSystem::sync_font_files(dir, files)` makes the fonts read from files
below `dir` exactly `files`, through a `PlatformTextSystem` method of the same
name (by default nothing happens and it says so). When something changed, the
font resolution, metrics and line layout caches are invalidated as
`add_fonts` does. Glyph bounds go too, or a removed font's would stay for
good, and so do pooled line wrappers, which remember letter widths that may
have come from a font that is gone. The call may come from any thread, so a
wrapper can be in use while the pool is emptied: its handle knows the font
generation it was handed out under and, on its way back, is dropped when that
is no longer the current one. The pool is emptied and the generation raised
under the pool's lock (`fonts_changed`, `add_fonts` included), where both the
hand-out and the return read it. Font metrics and glyph bounds are worked out
and stored under one hold of their lock, and line layouts belong to the
generation their cache was last checked against, so none of them outlives a
change. `gpui_wgpu` patch 25 implements it.

## 18. Glyph offsets (`text_system/line_layout.rs`, `text_system/line.rs`)

`ShapedGlyph::offset` is how far from its place in the line a glyph is drawn
(a mark on its letter, a kerned pair in right-to-left text). Only painting
uses it: carets, hit tests, selections, wrapping and forced cell widths go by
`position`, which stays the pen position. `gpui_wgpu` patch 26 fills it in.

It makes a cached glyph 32 bytes instead of 24, and is worth that. Added to
`position` instead, it would move carets, selections and row breaks with every
mark; kept in a side list for the glyphs that have one, each paint of each run
would look it up to save a few kilobytes. What one window's line cache holds
at rest (the frame last drawn: allocated glyphs × their size, and in brackets
the whole cache with its keys and lines), counted on 2026-12-24 in the demo
sandbox at 2560×1440, scale 1.5, with a 1200×860 Studio window:

| Window | Glyphs | 24 bytes | 32 bytes |
|---|---|---|---|
| Bar, English | 49 | 1.1 KiB (6.6) | 1.5 KiB (7.0) |
| Bar, Arabic | 46 | 1.1 KiB (6.5) | 1.4 KiB (6.9) |
| Studio → Displays, English | 4,029 | 94 KiB (181) | 126 KiB (212) |
| Studio → Displays, Arabic | 20,213 | 474 KiB (1,392) | 632 KiB (1,550) |

The glyph counts don't depend on the field, so the 24-byte column is the same
count at the old size. The Arabic page holds more because its rows are measured
and drawn in pieces (2,819 lines). Studio's cache goes with its window.

## 19. Reversed rows end where they run to (`styled.rs`)

`justify_start` and `justify_end` set `FlexStart` and `FlexEnd` instead of
`Start` and `End` (Tailwind's classes mean the former, and `items_start`
already did). Nothing changes in a plain row or column. In a reversed row,
which is how Mandara lays out right-to-left languages, taffy keeps `End` at
the right edge, where the row starts: a switch that is on kept its knob on the
"off" side in Arabic, and dialog buttons stayed at the reading start.

## 20. Clamped text that fits (`elements/text.rs`, `text_system.rs`, `text_system/line_layout.rs`)

Text with `line_clamp` and `text_ellipsis` decided what to cut from the summed
advances of single characters. Letters that join (Hindi, Bengali) or are
kerned take less room once shaped, so text that fits its lines got a `…` and
lost its last words. Now, when that would cut something,
`WindowTextSystem::fits_wrapped` asks the shaped, cached lines whether all of
it fits; a text far too long for the room, by a generous count of characters
to an em, isn't shaped at all, and a line wider than all its rows together
doesn't fit whichever way it runs. Wrapping counts on glyphs that follow each
other from the left, so a line with right-to-left text that needs more than one
row is never said to fit: the summed advances decide, as upstream. `layout_line` copies a text only when it
isn't cached. A layout measured again with the very widths it was laid out for is
reused, truncated or not: upstream shaped every truncated text again on each
measure pass. Covered by
`a_clamped_text_that_fits_once_shaped_is_shown_whole`,
`a_text_far_too_long_is_not_shaped_as_a_whole`,
`a_line_wider_than_all_its_rows_does_not_fit_whichever_way_it_runs` and
`a_text_cut_off_is_laid_out_again_only_for_other_widths`.

## 21. Shortened text keeps its lowest dots (`style.rs`, `elements/div.rs`)

`truncate` and `line_clamp` hide what overflows, so an element's mask cut
letters at the top and bottom of its line box. Latin letters fit in it; in
Alexandria the dots of a final yeh stand 0.53 em under the baseline, and "ي"
read as "ى" in every shortened title and in the last row of every clamped
text. `Style::content_mask` lets such text (with `text_overflow` or
`line_clamp`) reach 0.35 em further up and down. Sideways nothing changes,
and an element with a border or round corners keeps its shape.

## 24. When fonts last changed (`text_system.rs`)

`TextSystem::fonts_generation` is the number the line layout cache already
clears itself by: fonts added plus the platform's fallback changes. Mandara
keeps the wrapped rows of a long text between frames and drops them when it
changes, so a new font for Arabic shows at once. Two atomic loads; nothing else
is different. Test: `bidi::paragraph::tests::kept_rows_are_reused_only_for_the_very_same_text_and_look`
in `mandara-ui`, and `text_system::tests::added_fonts_change_the_generation`
here.

## 25. Shapes that move between two draws (`window/live.rs`, `window.rs`, `scene.rs`)

A meter that follows the sound needs a frame for every refresh of the screen.
Upstream the only way there is to notify its view, which lays out and paints
every view above it again: 2 to 4 ms for a dozen rounded bars.
`Window::paint_live(bounds, every, paint)` paints quads, drop shadows, tinted
icons and pictures in a layer of their own and keeps the closure. On the next frames,
while the window isn't dirty, only that closure runs, and its shapes replace the
last ones in the finished scene:
in the sorted list the renderer draws, and in the paint operations a cached
view is replayed from. The scene is then presented like any other.

* They share one draw order (`push_layer`), so the sort in `Scene::finish`
  keeps them together; `Frame::place_live` finds where before it runs. A
  closure that opens layers of its own (`paint_layer`) gets one run of shapes
  for each kind and layer, and paints the same runs again every time.
* A picture must stay in the atlas between two draws: its image is held by the
  view, and the scene keeps the textures it used.
* `reuse_paint` copies them with the view they belong to (`replay_live`).
* Content mask, opacity and text guard are the ones of the last draw. The closure may
  paint these four kinds only, and no more of each than then; fewer leave empty
  ones behind.
* They are painted on every refresh, or every second, third and so on,
  whichever comes closest to `every` at the screen's measured rate. So the
  motion is even on any screen: at 60 a second, 144 Hz gives 72 and 100 Hz
  gives 50. On the refreshes in between, `PlatformWindow::wait_for_refresh`
  (patch 10 of `gpui_linux`) keeps the compositor's pace.
* They are painted before a window that changed is drawn, so a view that is
  reused moves on while something beside it is drawn again and again.
* Quads clipped away keep their places (`Scene::keep_clipped`), so a meter half
  out of view moves on; one wholly out of view asks for no frames.
* When the closure returns false (or paints more) its view is notified, and
  no more frames are asked for.

Tests: `window::live::tests`.

## 26. Pictures from other programs stay bounded (`svg_renderer.rs`, `elements/img.rs`, `elements/svg.rs`, `Cargo.toml`)

`usvg`'s default options resolve an `<image>` whose `href` is a path by
reading that file, whole, before looking at what it is. Mandara draws SVGs
other programs choose (a notification's `image-path`, tray items, app icons),
so a small SVG could make the shell read any file, or a device that never
ends. The renderer's options now resolve only `data:` images. A compressed
SVG unpacks to at most 32 MiB (`parse_bounded`, with `flate2`, which `usvg`
already brings), and one inside `data:` is skipped. `mandara-ui`'s
`icon_raster::tests::icons_never_read_other_files` and
`compressed_svgs_stay_bounded` cover it.

The path itself can also name anything, so `img()` and `svg()` read it with
`read_image_file`: only a regular file, opened without waiting, of at most
256 MiB.

## 27. A finger that rolls still taps (`gestures.rs`, `window.rs`, `elements/div.rs`, `elements/list.rs`)

A touch that moved more than `touch_slop` (8 px) became a pan, also where
nothing can scroll: on a bar item or a dock icon the movement went nowhere and
the tap was lost without a trace (theHamdiz/mandara#470). When a touch lands,
the window now asks the scroll containers under it whether they can scroll
(`touch_can_scroll`: an empty scroll event their own listeners answer, so
nothing is kept or allocated per frame). If none can, the touch may wander
`still_touch_slop` (20 px) and still tap, on the spot where the finger landed;
past that it is a pan with all its movement, as before. A long press keeps
`touch_slop`. Over a container or list that can scroll nothing changes. An
element that only listens with `on_scroll` does not count as one (the whole bar
listens for the wheel), so a swipe reaches it after 20 px instead of 8, unless
it says `scrolls_by_touch(true)`: the launcher's lists, the wallpaper picker,
the clipboard's pages, the screen picker's zoom and the picture puzzle move
their own content. Bar items that listen for the wheel (volume, brightness, the
tray) don't say so on purpose: a tap there must not get lost.
Tests: `gestures::tests::a_wandering_finger_still_taps_where_nothing_scrolls`,
`window::tests::rolling_finger_taps_unless_something_scrolls` and
`window::tests::a_list_with_rows_below_scrolls`.

## Fixes brought over from newer GPUI

GPUI has moved to [zed-industries/gpui](https://github.com/zed-industries/gpui).
This copy stays at the revision above; patches 28 to 31 are eight of its later
changes and patch 32 is what else GPUI 0.3.0 has that Mandara can use, ported by
hand because the code around them had moved on. The numbers are Zed's pull
requests. Drop them when this copy moves past them.

## 28. Tooltips, menus, actions and web pictures (`elements/div.rs`, `elements/anchored.rs`, `elements/img.rs`, `app.rs`, `window.rs`)

* **#66681**: scrolling forgets a tooltip that was about to show, which would
  otherwise appear over whatever moved under the pointer. Patch 27's scroll
  probe still answers first.
* **#67866**: an `anchored()` element placed relative to its parent keeps its
  place when it opens to the other side for want of room; it jumped to the
  window's corner. Upstream's tests for `attach()` are left out with the
  method, which this copy does not have.
* **#67831**: `Window::is_action_available(_in)` also counts handlers the app
  itself registered. `is_action_available_in` now takes `cx`.
* **#68008**: a picture from the web is read up to 32 MiB, within a minute.
  Upstream's limit for local files is left out: patch 26 already bounds them.

## 29. A draw order tree that stays balanced (`bounds_tree.rs`, `scene.rs`, `geometry.rs`)

**#67446**: the tree that decides what is drawn over what is a balanced, paged
one whose bounds are compared eight at a time; overlapping and nested layouts
took quadratic time before. Orderings are the same as before.

* Upstream's tree also orders the kinds of primitives within one ordering, for
  the batching of #66810, which is not taken here. This one keeps plain
  orderings, so upstream's search for the bounds that decided one is gone too.
* Patch 12's `shrink_to_fit` and patch 16's `insert_with_order` and
  `max_order_under` are kept. Upstream's comparison with a brute-force oracle
  runs with those in place of its primitive kinds.

## 30. Textures of images that are gone (`app.rs`, `window.rs`, `platform.rs`, `assets.rs`)

**#67659**, with patch 29 of `vendor/gpui_wgpu`:

* A window notes the images each frame paints. One whose `RenderImage` is
  gone leaves the atlas by itself; at most 64 MiB of images that are not on
  screen stay, the longest unseen going first; the frames of an animation too
  large for that go as soon as the next one shows.
* `App::drop_image(image, None)` also reaches the window that is being
  updated, once its update ends. An image still on screen goes with the frame
  that no longer paints it, so nothing reuses its place too early.
* A new scale factor drops the glyphs and icons made for the old one.
* Choosing what to drop reuses its map and list from frame to frame instead
  of upstream's new ones, so drawing allocates nothing for it.
  `Window::shrink_frame_buffers` (patch 12) gives that room back.
* Images a transition uploads (patch 7) are not tracked: they have ids of
  their own and `drop_transition_image`.

## 31. Glyphs found without locks (`window.rs`, `text_system.rs`, `text_system/line.rs`, `platform.rs`)

**#67917**: each window remembers its glyphs' places in the atlas, its
resolved fonts and their metrics, so painting text takes neither the text
system's nor the atlas's lock once a glyph is known.

* Both caches are emptied when the fonts change (`font_generation`), metrics
  included: patch 17 can remove a font while running, and its glyphs are then
  drawn by the one that stands in for it.
* At most 7,168 glyphs are kept, which stays under a megabyte, not 16,384;
  `shrink_frame_buffers` (patch 12) frees them.

## 32. What else GPUI 0.3.0 brought

Taken as they are unless noted:

* **Layouts that stay.** #67222 keeps layout nodes between frames and #67223 a
  measured size while what it was measured from is unchanged, so text that did
  not change is neither measured nor wrapped again. Patch 12's
  `LayoutEngine::shrink` starts from a fresh tree; a frame builds it again.
  Patch 20's check for clamped text and patch 24's `fonts_generation` (which
  also counts a changed fallback font) are part of the new `TextMeasure`.
  `randomized_element_tree.rs` is 0.3.0's: it draws random trees with kept
  layouts and with fresh ones and compares the two.
* **Less work and fewer copies.** #66898 sorts a scene through small keys (one
  list, kept in `Scene` and given back by patch 12, instead of a new one per
  sort), #66721 (tab order only when focus moves), #66719 (`Interactivity` out
  of line), #66728, #66682, #66720 and #66722 (text shaping), #66634 (keys
  before contexts), #67667 (glyph places). #66722's shared empty features are
  patch 22, which stays.
* **Memory that came to nobody.** #66206: pooled line wrappers kept the whole
  text system alive (patch 17's early return stays). #67824: a load still
  running when its asset is removed no longer stays. #66293: elements hold on
  to the arena they live in, which was undefined behaviour.
* **Text.** #64624 breaks lines by Unicode's rules (UAX #14; needs
  `icu_segmenter` and `unicode-segmentation`), #66282 never shortens a text
  inside a character made of several.
* **Animations.** #66896 moves an icon without drawing its view again
  (`Svg::with_timed_transformation`). An animated sprite is placed by where it
  rests, as its pose may have no size, and turns with the window's
  `SpriteGeometry` (patch 16). Our frame throttle has no low-power limit, so
  only the animation's own cap joined it. #66317, #67261 (`with_steps`), #67371
  and #67377 (chains), #66459 (animated WebP).
* **Views and input.** #65951 and #65952 (cached views follow opacity and what
  they read while painting), #67390 and #67130 (clipping of deferred and empty
  parts), #66540 (the pointer's shape when a drag starts), #55800 (a modifier
  pressed alone), #64056 (padding of `list()`), #66181 (closing a window while
  the app is busy), #67361, #67346, #66614.
* An inset shadow whose spread leaves no hole is placed by its element, not by
  the empty hole, and so is drawn (#67130's test, which upstream's reworked
  `Shadow` passes by itself).

Left out, with why:

* `std::mem::DropGuard` in `GpuiBorrow` (`app.rs`): stable only since Rust
  1.100, and source builds start at 1.97. The `Drop` implementation it replaced
  does the same.
* **#66810** (batching): changes the draw order patches 16, 25 and 29 build on,
  for 2.5 to 4.5% of the GPU's time.
* The depth buffer and the reworked quad and sprite shaders: more memory for
  each surface, and they clash with rounded masks (patch 1).
* The low-power frame limits, windows that open asynchronously, `resvg` 0.49
  and `wgpu` 31 (Mandara would carry two of each), the GL fallback
  (`gpui_wgpu` patch 18 does it), and what is only for macOS, Windows, the web
  or Zed itself.
* **#53746** (blur through `ext-background-effect`): it blurs a whole window or
  nothing. Patch 33 blurs a region, so that a bar's pills, a panel and Studio's
  sidebar can each have it or not.

## 33. Blur behind part of a window (`window.rs`, `platform.rs`)

`Window::set_blur_region(Option<&[Bounds<Pixels>]>)` names the rectangles the
compositor should blur what is behind; `Window::supports_background_blur` says
whether it can. Rounded and cut shapes are given as strips. The platform does
the work (`gpui_linux` patch 12); others ignore the call. `mandara-core`'s
`BlurRegistry` collects the shapes a frame paints and calls it only when they
changed.

## 34. Text readable on a see-through surface (`text_guard.rs`, `window.rs`, `view.rs`, `text_system/line.rs`)

A surface's opacity decides how much of what is behind it mixes with its fill,
and text chosen for the solid fill can vanish. `TextGuard::new(fill, behind)`
holds a surface's fill (its alpha is the opacity) and what can be behind it
(the worst case unless it is known); a solid fill gives none.
`Window::with_text_guard(guard, f)` applies it to the glyphs and icons painted
inside `f`:

* a color meant for the fill is moved toward white or black until it has the
  contrast it has on the solid fill, at most 4.5:1 for text and 3:1 for icons;
* where the fill lets too much through, the text also gets a soft edge in the
  fill's color, four faint copies three quarters of a pixel out, painted on a
  layer under the line so that it never covers a neighbour;
* a color on the other side of the fill (the label of an accent button) and
  emoji are left alone.

The last few colors are remembered, so a line costs one lookup. Without a guard
the only cost is one check per line and icon. `ViewElementCacheKey` holds the
guard: a cached view is painted again when the opacity changes. Tests:
`text_guard::tests` (five).

## 35. Fading one picture (`window.rs`)

`Window::with_element_opacity` is public, so an element that paints several
pictures (the weather's sky) can fade each.

## 36. Keyboard focus on a mapped layer surface (`window.rs`, `platform.rs`)

`Window::set_layer_keyboard_interactivity` lets the shell temporarily request
the keyboard for a panel opened by a shortcut. The platform hook defaults to
a no-op. See patch 13 in `gpui_linux` for the Wayland implementation.

## 37. Scroll edge fades (`color.rs`, `scene.rs`, `view.rs`, `window.rs`, `window/live.rs`, `elements/div.rs`, `elements/list.rs`, `elements/uniform_list.rs`)

Painting a scrollable list's fade-out cue as a gradient quad in the panel's
background colour breaks on translucent glass surfaces: the opaque fill draws
a solid strip over the blurred backdrop. Instead, the renderer attenuates each
clipped primitive's own alpha along scrolled viewport edges through a
per-frame, parent-linked fade table (`gpui_wgpu` patch 31 is the GPU half).

* **Zero bytes added per primitive.** `ContentMask<P>` stays 32 bytes
  (`bounds`, `corner_radii`), and every scene primitive keeps its exact size
  (`Quad` 176 B, `Shadow` / `MonochromeSprite` / `SubpixelSprite` 128 B,
  `Underline` 80 B, `PolychromeSprite` 168 B, `PathRasterizationVertex`
  136 B). Instead of widening primitives, `EdgeFadeId` (`u32`,
  `EdgeFadeId::NONE = 0`) is packed into each primitive's existing alignment
  padding slot: `Quad.background.pad` (`Background::set_edge_fade_id` /
  `edge_fade_id`, ignored by `Background`'s `PartialEq`), `Path.edge_fade_id`
  (CPU-only, stamped into `PathRasterizationVertex.color.pad` on upload),
  `Underline.pad`, `Shadow.pad`, `MonochromeSprite.tile.padding`,
  `SubpixelSprite.tile.padding` (matching `MonochromeSprite` so the fallback to
  the monochrome pipeline reads the same slot) and `PolychromeSprite.pad`.
* **Per-frame parent-linked table.** `Scene::edge_fades` stores deduplicated
  `EdgeFadeEntry` nodes (`#[repr(C)]`, 32 bytes: `[start_pos, start_len,
  end_pos, end_len]` in device pixels with positive lengths for vertical / `y`
  fades and negative lengths for horizontal / `x` fades, plus `meta[0]`
  holding the parent `EdgeFadeId`). Capacity is `MAX_EDGE_FADES = 64` (slot 0
  reserved for `NONE`, leaving 63 entries), and nothing is allocated when a
  frame has no active fades. `Scene::intern_edge_fade_entry` /
  `intern_edge_fade_chain` deduplicate `(band, parent)` pairs and saturate
  gracefully at capacity; `Scene::replay` remaps fade chains into the new
  scene's table (`remap_edge_fade_id`), and `clear` / `shrink_to_fit` reset
  and release it.
* **Window stack, pruning, caching and deferred draws.** `Window` tracks
  `edge_fade_stack` (`EdgeFadeChain<Pixels>`, inline storage for up to 2
  absolute-coordinate `EdgeFadeBand`s) with a lazily cached
  `current_scene_edge_fade: Option<EdgeFadeId>`. `with_content_mask` prunes
  bands that do not overlap tighter child clips (`prune_to_bounds`), dropping
  unaffected primitives in the clear middle back to `EdgeFadeId::NONE`.
  `with_edge_fade` and `with_content_mask_and_edge_fade` compose nested
  same-axis and cross-axis fades (as well as 2D `overflow_scroll()`) without
  dropping outer bands. `ViewElementCacheKey` carries `edge_fade` so cached
  views replay when unchanged and invalidate when the fade changes, and
  `DeferredDraw` captures and restores `edge_fade` alongside `content_mask`.
  `Window::paint_live` / `move_live` (`window/live.rs`) likewise capture the
  active `edge_fade` chain and remap quad fade ids into `rendered_frame.scene`
  so live meters inside a scrolled edge keep their fade across refreshes.
* **Scrollable divs and lists.** `StatefulInteractiveElement::scroll_fade`
  (`Div`) and `List::scroll_fade` share `EdgeFadeBand::from_scroll`, ramping
  each edge smoothly from `0` (past `SCROLL_FADE_EPSILON_PX` = 0.5 px) up to
  `min(fade, viewport / 4)` according to how much content is hidden past that
  edge—handling top/middle/end, 2D `overflow_scroll()`, exact item boundaries,
  unmeasured leading items (after `scroll_to_end()` or width-resize
  invalidation) and `ListAlignment::Bottom`. Both `prepaint` and `paint` push
  the identical mask and fade bands.
* **Uniform lists settle a scroll request first.** `scrolled_to_item` answers a
  `UniformListScrollHandle` request before the container's own prepaint, so the
  fades match where the items go. The container's content size includes the
  list's borders, so the last item is never cut; a `Bottom` request keeps its
  offset free below the item, and a request past the end of a flipped list
  goes to the visual bottom.
* Tests: `scene::tests::edge_fade_table_interns_deduplicates_chains_and_saturates`,
  `scene::tests::scene_replay_remaps_edge_fade_ids_across_scenes`,
  `window::mandara_rounded_mask_tests::edge_fade_chain_prunes_outside_fade_bands_and_preserves_nested_fades`,
  `elements::div::tests::div_scroll_fade_top_middle_end_short_and_2d`,
  `elements::div::tests::cached_view_replays_and_invalidates_when_edge_fade_changes`,
  `elements::list::test::list_scroll_fade_top_middle_end_boundary_unmeasured_and_bottom_alignment`
  `elements::uniform_list::test::a_scroll_request_settles_before_the_edge_fade`,
  `elements::uniform_list::test::a_scroll_request_keeps_to_its_edge_and_its_offset`,
  `elements::uniform_list::test::the_last_item_clears_the_border`
  and `window::live::tests::live_quads_keep_scroll_edge_fade_across_refreshes`.

## 38. Activation tokens for other apps (`app.rs`, `platform.rs`)

`App::activation_token` asks the compositor for an `xdg_activation_v1` token
for the latest press. A tray app gets it before `Activate`, so the window it
opens may take the focus. Other platforms return `None`. See patch 15 in
`gpui_linux`.

## 39. An inner area keeps the scroll (`window.rs`, `elements/div.rs`, `elements/list.rs`)

Upstream moves every scrolling area under the pointer at once, so a list in a
page dragged the page along. `Window::scroll_taken` notes, for each scroll
event, the directions an inner area moved by; the areas around it leave those
alone. An area at its end takes nothing, so the next one out goes on. A wheel
turned sideways by a horizontal strip still scrolls the page too, as before.
`on_scroll` listeners hear every event as they did. An area kept to one
direction (`restrict_scroll_to_axis`) judges the gesture by its whole movement,
before what was taken is left out.

* Tests: `elements::div::tests::an_inner_area_keeps_the_scroll_until_it_reaches_its_end`,
  `elements::div::tests::a_direction_left_over_never_locks_the_area_around`,
  `elements::div::tests::a_slanted_gesture_goes_on_past_the_inner_areas_end`,
  `elements::list::test::a_list_at_its_end_leaves_the_scroll_to_the_page` and
  `elements::list::test::a_provisional_list_that_moves_keeps_the_scroll`.

## 40. Sources a window follows itself (`window.rs`)

A window is redrawn whenever an entity it read while drawing notifies. The
shell's hub carries a dozen services, and a bar shows only a few of them, so a
window title or a clipboard entry redrew every bar and open panel.
`Window::observes_itself` leaves one entity out of that list for one window:
its views observe the entity and notify themselves when what they show changed.

* Test: `app::test::a_source_a_window_observes_itself_leaves_its_frame_alone`.

## 41. Glass (`scene.rs`, `window.rs`, `text_guard.rs`)

Two primitives, both absent from a frame without glass.

**A lens** lies over what is painted before it. `Window::paint_lens` paints a
rounded rectangle whose sloping rim bends what is under it, splits its colours
and catches the light; the whole piece can magnify, frost and tint. A second
shape can join it with round fillets, like one drop leaving another. `Lens`
carries the shapes, `LensOptics` the optics. The scene keeps one `LensSprite`
per piece, batched in order as `PrimitiveBatch::Lenses`; overlapping pieces get
different orders like any other primitive, so glass can lie on glass.
`LensSprite::bends` tells glass that looks at what is under it from glass that
only adds colour and light, which renderers draw without a copy of the frame.

**A pane** is the body of a surface. `Window::paint_pane` paints up to
`PANE_MAX_SHAPES` shapes as one sheet of glass over a picture that lies behind
the window (`PaneBackdrop`), which the window can't read itself: shapes closer
than `PaneStyle::merge` join, and `GlassBand` holds what shows through between
two lightnesses, so text on it stays readable. The picture is an ordinary
`RenderImage` in the sprite atlas with its smaller sizes beside it
(`pane_level`).

`TextGuard::held` is the guard for text on such glass: a surface that never
gets brighter or darker than a known colour, where no soft edge is needed.

* Tests: `scene::tests` whose names start with `lens` or `pane`, and
  `text_on_a_held_surface_only_changes_its_colors`.

## 42. Round line ends (`path_builder.rs`)

`path_builder.rs` also exports lyon's `LineCap`, so a stroked path can end
round through the existing `PathBuilder::with_style`. Progress rings use it.

## 43. What a frame covers (`scene.rs`)

`Scene::drawn_areas` gives up to four boxes around everything the scene draws, blurred
shadows and turned sprites included, as it is at that moment. `gpui_wgpu`'s patch 37
tells the compositor with it which part of a surface can have changed.

## Packaging changes

`Cargo.toml` spells out the workspace-inherited fields and dependencies with
the exact specs from Zed's root manifest at that revision (sibling Zed crates
from the same git revision), declares its own empty `[workspace]` so it stays
outside Mandara's, sets `publish = false`, turns doc tests off and keeps only
`unexpected_cfgs = "allow"` of Zed's workspace lints. Vendored: `src/`,
`build.rs`, `README.md` (the crate docs include it), `LICENSE-APACHE` and the
one 378-byte JPEG a unit test embeds (`examples/image/`). Not vendored:
examples, benches, docs, integration tests and the Windows resources (only
read on Windows). The dev-dependencies only examples, doc tests and benches use
(`gpui_platform`, `reqwest_client`, `bench_metrics`) are dropped; the rest are
kept for the library tests.

## N. `test-support` omits X11 (`Cargo.toml`)

Mandara's `xtask` X11 guard rejects any `x11` / `xcb` (and related) crate in
`Cargo.lock`. Upstream `test-support` enabled GPUI's `x11` feature, which
optional-depends on `zed-scap` with X11 and polluted the lockfile when a crate
added `gpui` with `features = ["test-support"]` in dev-dependencies. The vendored
feature list keeps Wayland for the test platform and drops `"x11"`.

## Upstreaming notes

The change is behaviour-preserving for rectangular masks (identical clip
bounds and output; the shaders skip the SDF when every radius is zero) and
fixes a long-standing gap (the `ContentMask` doc comment always planned for
"more complex shapes"). Upstreaming needs the Metal shaders and
`gpui_apple`'s `ContentMask` literal updated the same way as `gpui_wgpu`'s.
