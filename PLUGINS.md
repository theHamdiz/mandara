# Writing and publishing Mandara plugins

Everything in Mandara is a plugin: the bar items, the panels that drop from
them, and the sidebar cards. Third-party plugins are written in **Rust**,
compiled to a **WebAssembly component**, and run **sandboxed**. A plugin has
no filesystem, network or environment access, each call has a time budget,
and a crash only disables that plugin. The shell keeps running.

Plugins can go deep: rich native views in the bar, panels, the sidebar, on
the desktop and as tabs in Studio's pages; launcher results; commands people
run from the terminal, compositor shortcuts, hooks, workflows and agents;
private storage and timers; and the desktop's own services (media,
wallpapers, folders, windows, workspaces, the clipboard, notifications, the
network, other plugins), each behind a capability the person grants and can
revoke. Mandara enforces every rule.

Plugins hot-reload: drop a folder in, rebuild, edit a translation, or delete
it, and Mandara picks the change up live, without restarting. Bar items,
panels and sidebar cards that are already open switch to the new build at
once.

**Studio → Plugins** is a store with five places: **Discover** (the store
front), **Installed** (your library), **Updates** (marketplace plugin
updates), **Community** (the GitHub marketplace) and **Develop** (the
author's handbook). Every card opens the plugin's **product page**: its
cover and icon, what it may access, its settings, where it fits in the bar
and sidebar, and its homepage and folder.

**Studio → Plugins → Develop** (`mandara studio plugins --tab develop`) is this
guide, built from your system. It shows your plugin folders resolved to real
paths, the format, the architecture with the real time budgets, the WIT
contract of your Mandara build, and copyable commands. Its **Validate**
section lists every plugin it finds with its load status and the actual
error, and can test-load a plugin. Jump to a section with `--scroll
<folders|format|architecture|contract|quick-start|validate>`. The tabs'
older names still work as deep links: `--tab local` opens Develop and
`--tab marketplace` opens Community.

Contributing to Mandara itself (built-in plugins, Studio, the shell)? See
[AGENTS.md](AGENTS.md), the contributor guide.

## Contents

1. [Quick start](#quick-start)
2. [Anatomy of a plugin](#anatomy-of-a-plugin)
3. [The API (WIT)](#the-api-wit)
4. [Views](#views)
5. [Desktop widgets](#desktop-widgets)
6. [Outlets in plugin.toml](#outlets-in-plugintoml)
7. [Capabilities](#capabilities)
8. [Security model](#security-model)
9. [Designing views](#designing-views)
10. [Walkthrough: the moon-phase example](#walkthrough-the-moon-phase-example)
11. [Settings, commands and permissions](#settings-commands-and-permissions)
12. [Localization](#localization)
13. [Where plugins live](#where-plugins-live)
14. [Publishing to the marketplace](#publishing-to-the-marketplace)
15. [Design and quality standard](#design-and-quality-standard)

## Quick start

You need a running Mandara (download a release and run `bin/mandara
install`; see [Install](docs/install.md)) and a Rust toolchain.

```bash
rustup target add wasm32-wasip2
git clone --depth 1 https://github.com/theHamdiz/mandara mandara-src
cp -r mandara-src/plugins/examples/moon-phase my-plugin
cp -r mandara-src/crates/mandara-plugins/wit my-plugin/wit
cd my-plugin
# The example points at the WIT inside Mandara's repository; use your copy.
sed -i 's#"../../../crates/mandara-plugins/wit"#"wit"#' src/lib.rs
sed -i 's/^name = "moon-phase"/name = "my-plugin"/' Cargo.toml
# edit plugin.toml (id, name) and src/lib.rs
cargo build --release --target wasm32-wasip2
mkdir -p ~/.local/share/mandara/plugins-dev/my-plugin
cp plugin.toml ~/.local/share/mandara/plugins-dev/my-plugin/
cp -r locales assets icon.png cover.png ~/.local/share/mandara/plugins-dev/my-plugin/ 2>/dev/null
cp target/wasm32-wasip2/release/my_plugin.wasm ~/.local/share/mandara/plugins-dev/my-plugin/plugin.wasm
```

The plugin appears in **Studio → Plugins** within a second: on Installed,
under *Third-party*, with a *Development* badge. Plugins in the development
folder are enabled automatically. Add it to the bar from its product page
or the bar designer (Studio → Bars → Items), or open its panel with
`mandara msg panel open my-plugin`.

To iterate, rebuild and copy the `.wasm` again. Mandara notices the change
and reloads the plugin in place, including any of its surfaces that are
open.

## Anatomy of a plugin

An installed plugin is one folder:

```
my-plugin/
├── plugin.toml        # manifest (required)
├── plugin.wasm        # the compiled component (required)
├── locales/           # translations (optional)
│   ├── ar.toml
│   └── es.toml
├── assets/            # images the plugin draws, through asset-image (optional)
├── icon.png           # 256×256 rounded-square tile: Studio cards and product page (optional)
└── cover.png          # 16:9 cover (1600×900) on top of the product page (optional)
```

Its source project is an ordinary Rust crate with the WIT contract beside
it:

```
my-plugin/
├── Cargo.toml
├── plugin.toml
├── src/lib.rs
├── wit/plugin.wit     # copied from crates/mandara-plugins/wit/
├── locales/
├── icon.png
└── cover.png
```

See [`assets/README.md`](assets/README.md) for the grid, palette and style the
built-in icons and covers use; matching it makes a plugin feel native.

### `plugin.toml`

Studio → Plugins → Develop shows an annotated `plugin.toml` with every field
and every setting type. A unit test checks it with the real parser
(`mandara_plugins::authoring::EXAMPLE_MANIFEST`). The essentials:

```toml
id = "moon-phase"            # 1–64 lowercase letters, digits, - and _; unique
name = "Moon phase"
description = "Tonight's moon: phase, illumination and days to the next full moon"
author = "Your Name"
version = "0.1.0"            # default "0.0.0"
zone = "right"               # default bar zone: left | center | right
entry = "plugin.wasm"        # the component, relative to this folder (default; no absolute path, no `..`)
permissions = []             # capabilities it asks for (see Capabilities)
homepage = "https://github.com/you/mandara-moon-phase"   # "Homepage" button in Studio

# Name and description per language (ISO 639-1 codes).
[i18n.ar]
name = "طور القمر"
description = "قمر الليلة: طوره ونسبة إضاءته والأيام حتى البدر"
```

Only `id` and `name` are required. An invalid id, an empty name or an
unknown permission is reported (in the log and in Develop → Validate); the
marketplace refuses invalid ids.

### `Cargo.toml`

```toml
[package]
name = "my-plugin"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
wit-bindgen = "0.63"

[profile.release]
opt-level = "s"
lto = true
strip = true
```

## The API (WIT)

The interface is [`crates/mandara-plugins/wit/plugin.wit`](crates/mandara-plugins/wit/plugin.wit)
(package `mandara:plugin@0.2.0`, API level 1): one `plugin` world. Generate
the bindings from your copy of the `wit/` folder:

```rust
wit_bindgen::generate!({ world: "plugin", path: "wit" });

use mandara::plugin::{broker, host, storage};
use mandara::plugin::ui::{self, Surface, Value};
// `Palette`, `View`, `Context`, `Event`, `Hit` and `HostInfo` come from the world.

struct MyPlugin;

impl Guest for MyPlugin {
    fn negotiate(_host: HostInfo) -> Vec<String> { vec!["ui.layout".into()] }
    fn init() -> Result<(), String> { host::log("hello"); Ok(()) }
    fn render(theme: Palette, context: Context) -> Option<View> {
        match context.surface {
            Surface::Bar => Some(bar_item()),
            Surface::Panel => Some(panel()),
            _ => None,
        }
    }
    fn on_event(event: Event) { /* clicks, typing, commands, broker replies */ }
    fn refresh_ms() -> u32 { 60_000 } // render again while on screen (0 = only after events)
    fn launcher_query(provider: String, query: String, limit: u32) -> Vec<Hit> { Vec::new() }
    fn on_call(caller: String, operation: String, payload: String) -> Result<String, String> { Err("no operations".into()) }
}

export!(MyPlugin);
```

**Exports:** your plugin provides these.

| Function | Purpose |
|---|---|
| `negotiate(host)` | Called first, with the API level, the host's features and Mandara's version. Return the features you use; a host lacking one refuses to load the plugin with a clear message instead of half-working. |
| `init()` | Runs once after `negotiate`. Return `Err` to refuse to load. |
| `render(theme, context)` | The view for a surface (`bar`, `panel`, `sidebar`, `desktop`, `studio`) and outlet (`""` for your bar item, panel and sidebar card; a `[[widgets]]` id; a `[[studio-tabs]]` or `[[studio-pages]]` id), or none for nothing there. |
| `on-event(event)` | Input (a click, typed text, Enter, a switch, a slider, a choice, a key, a list's visible rows), a launcher choice, a command, and broker replies. Afterwards every surface of the plugin renders again. |
| `refresh-ms()` | How often to render again while a surface is on screen, in milliseconds (`0` = only after events). While reduce motion is on, anything else is at least 250 ms (the recommended default); with full motion, down to 33 ms (~one animation frame). Shell surfaces (bar item, panel, sidebar card, desktop widget) keep that rate; Studio pages and tabs refresh at most 4 times a second (every 250 ms), because each refresh there redraws the whole Studio window. It runs only while a surface is drawn: a closed panel or a hidden sidebar costs nothing. |
| `launcher-query(provider, query, limit)` | Results for one of your `[[launcher]]` providers, under a 30 ms launcher budget (past it the plugin stops). At most 24 results. |
| `on-call(caller, operation, payload)` | Another plugin calls an operation you list in `serves`. JSON in, JSON out. |

**Host imports:** Mandara provides these.

| Function | Purpose |
|---|---|
| `log(message)` | Writes to Mandara's log, tagged with your id. |
| `now-unix-ms()` | The current time, in milliseconds since the Unix epoch. |
| `setting(key)` | Your `[plugins.settings.<id>]` value, as JSON (the declared default until the user changes it). |
| `command(line)` | Queues one of Mandara's interface commands. Needs the `commands` permission (and, for commands a capability covers, that capability). |
| `locale()` | The interface language: `en`, `ar`, `fa`, `ur`, `es`, `pt`, `fr`, `it`, `de`, `tr`, `ru`, `hi`, `mr`, `bn`, `te`, `id`, `sw`, `vi`, `zh`, `ja` or `ko`. |
| `translate(text)` | Looks `text` up in your `locales/` catalog. |
| `submit(request)` | Asks a host service for something: returns a request id at once, never waits. The answer arrives as a `replies` event. |
| `cancel(id)` | Ends a subscription or drops a waiting request. |
| `granted()` | The capabilities granted right now. |
| `asset-image(name)` | An image handle for a PNG, JPEG or WebP in your `assets/` folder (at most 512 KiB, no folders, no links out of `assets/`). |
| `get(key)`, `set(key, value)`, `remove(key)`, `keys()` | Your private storage (`storage` interface): kept across restarts in `~/.local/share/mandara/plugin-storage/<id>.json`, out of every other plugin's reach, at most 1024 keys, 128-byte keys, 64 KiB values and 1 MiB in all. |

**Features** `negotiate` may name (this host has all of them): `ui.layout`,
`ui.input`, `ui.toggle`, `ui.slider`, `ui.choice`, `ui.grid`, `ui.scroll`,
`ui.list`, `ui.image`, `ui.canvas`, `ui.keys`, `launcher`, `studio-tabs`,
`broker`, `plugin-calls`, `files.read`, `net.binary`, `net.images`,
`launcher.async`, `studio.live-wallpaper`, `settings` (the
`settings:<pointer>` capability), `studio-pages` (whole Studio pages),
`net.public-images` (the `net.images` capability), `net.large-bodies`
(the larger response limits below), `ui.pointer` and `ui.item-panel` (the
pointer on one part of a view, and a panel that opens there), `ui.app-icon`
(an app's own icon), `ui.window-preview` (a window's live picture), `ui.bar`
(controls on a bar item, see [On a bar](#on-a-bar)), `shell.control` (the
shell's commands, see [Controlling the shell](#controlling-the-shell)),
`ui.text-area` and `ui.validation` (longer text, limits and errors, see
[Text fields](#text-fields)), `ui.image-fit` (a picture shown whole), and
`files.pick`, `screen.capture`, `camera`, `clipboard.image` and `pictures`
(see [What the person hands you](#what-the-person-hands-you)). Name the ones you rely on: an older
Mandara then says what it lacks instead of loading a plugin that half
works, and plugins that don't name them load exactly as before.

**The palette** every render receives is the live theme as `#rrggbb`
strings: `primary`, `on-primary`, `surface`, `on-surface`,
`on-surface-variant`, `container`, `error`, `success`, `warning`, and
`dark` (whether the theme is dark). Views can't set colours directly (use
tones), so the palette is for decisions, such as picking a different
picture in light mode.

## Views

A view is a tree stored as an arena: `nodes[root]` is the top node and
`children` are indices into the list. Mandara draws it with its own
components, so plugins look native in every theme, light or dark, and
right to left in Arabic. Every
node has a stable `id` (it keeps a field's text and caret, a list's scroll
and keyboard focus across renders), `kind`, `text`, `hint` (placeholder,
tooltip or image description), `action`, `value`, `min`, `max`, `step`,
`index`, `children`, `style`, `options`, `image`, `marks` and `disabled`.

| Kind | Meaning |
|---|---|
| `row` / `column` | Children side by side / stacked, `style.gap` apart. `style.align`: `auto` (rows centre, columns stretch), `start`, `center`, `end`, `stretch`. |
| `group` | An inset grouped section: one quiet rounded surface whose children are rows separated by hairlines, the settings-list look. Prefer groups to cards in cards. |
| `card` | A rounded card. |
| `grid` | Children in `index` equal columns (1–12). |
| `scroll` | A vertical scroll area, `style.height` tall. A slim scrollbar shows while it moves or the pointer is at its edge. |
| `list` | A virtual list: `index` rows of `style.min-height` each (default 36) in a `style.height` viewport. Send only the rows around what's visible as children (rows `value` .. `value + children`); scrolling elsewhere sends a `range(first, count)` event, and rows you haven't sent draw as placeholders. It has the same scrollbar. Mark rows `grow` to fill the width. |
| `text`, `icon` | A label; a bundled icon by name, or an app's own icon with `text` set to `app:` and its app id (`app:org.mozilla.firefox`), from the person's icon theme. |
| `button` | `style.tone`: `accent` is your one filled primary action, `muted` a plain text button, anything else a quiet tinted button. Children (an icon) come before `text`, in the button's own ink unless they have a `tone`. |
| `meter`, `spacer`, `divider` | Progress (`value` 0–1), flexible space, a thin rule. |
| `input` | A text field: `text` is its value, `hint` its placeholder; sends `text` while typing and `submit` on Enter. It can have several lines, a limit, an error and a helper line: see [Text fields](#text-fields). |
| `toggle` | A switch (on when `value` ≥ 0.5) with `text` as its label; sends `checked`. |
| `slider` | `min`..`max`, snapping to `step`; sends `number` once per value reached, not per pointer move. It stands upright where its `style.height` is larger than a `style.width` you set, and on a side bar unless its `style.width` is larger than its `style.height`. |
| `choice` | A segmented control: `options` (`value`, `label`), the chosen one at `index`, raised; sends `choice`. |
| `image` | A host-issued image handle, drawn at `style.width` × `style.height` with `style.radius`. Pictures are decoded once at the size they're drawn by Mandara's bounded thumbnail worker, never full size. They fill their box; the option `fit` / `contain` shows them whole (feature `ui.image-fit`). With `image` 0 and `text` set to `window:` and a window's id (from `windows.read`), a live picture of that window: see [Window pictures](#window-pictures); with `camera:`, what your camera sees: see [The camera](#the-camera). |
| `canvas` | Vector `marks` (`rect`, `ellipse`, `line`) in fractions of the canvas, with a tone, opacity and corner radius: bars, rings, sparklines and charts. Without a width a canvas fills its parent. |

Nodes with an `action` are focusable: Enter or Space activates them, and
other keys arrive as `key` events (with Ctrl, Alt, Shift and Super). A view
can name a node in `focus` to move keyboard focus there once.

### Text fields

An `input` asks for more through its `options`. The first four need the
feature `ui.text-area`, the rest `ui.validation`:

| `value` | `label` | What it does |
|---|---|---|
| `lines` | 1–24 | The field has several lines and is at least this tall. Enter starts a new line, Ctrl+Enter submits. |
| `max-lines` | 1–24 | It grows with its text up to this many lines, then the text scrolls inside it. |
| `enter` | `submit` | Enter submits a field with several lines, and Shift+Enter starts a new one (a chat box). |
| `max-length` | a number | Typing and pasting stop at this many characters. |
| `limit` | a number | More characters than this are allowed but shown as an error, so nothing pasted is lost. The field counts: `312 / 300`. |
| `counter` | `on` or `off` | Shows or hides the count (of `limit`, `max-length`, or only the number). |
| `error` | why, or empty | The field has an error: its edge, and the reason under it. |
| `helper` | a line of text | A quiet line under the field. An error takes its place. |

Every design language draws these its own way (Material 3 colours the label
and the outline, for instance), so never build an error out of text nodes.
Characters are what people count, not bytes. The `text` event always carries
the whole text: check it there and set `error` in the next view.

```rust
fn message(tree: &mut Tree, text: &str) -> u32 {
    let field = tree.add(Kind::Input, text);
    let n = tree.node(field);
    (n.id, n.action, n.hint) = ("message".into(), "message".into(), "Your message".into());
    n.options = vec![option("lines", "3"), option("max-lines", "8"), option("limit", "300")];
    if text.contains('\t') {
        n.options.push(option("error", "Tabs can't be sent."));
    }
    field
}
```

A field never hides its text behind dots: a plugin can't ask for a password.

### The pointer on one part

A row, column, card, text, icon, button, toggle or image can also ask for
other gestures, through its `options` (feature `ui.pointer`). Each option's
`value` names the gesture and its `label` the action to send, as an event
with that node's id (a plain click is still `action`, which rows and columns
don't take: put it on the card, icon, button or image inside):

| `value` | `label` | What arrives |
|---|---|---|
| `hover` | an action | `checked(true)` when the pointer comes onto the part, `checked(false)` when it leaves. No user gesture. |
| `secondary` | an action | `activate` on a right click. |
| `middle` | an action | `activate` on a middle click. |
| `scroll` | an action | `number(steps)` as the wheel turns: 1 up, -1 down, more for a fast wheel. A touchpad's small moves add up to steps. A slider takes it too (feature `ui.bar`). |
| `panel` | `hover`, `secondary` or `click` | Your panel opens at this part on that gesture (feature `ui.item-panel`). List it once per gesture. |
| `panel` | `none` | A click on this part doesn't open your panel. |

`panel` works on the parts of your bar item that have an `id`: an app's
button in a taskbar, a day in a week strip. The panel comes out of that part
instead of the whole item, and moves along when another part opens it.

- With `hover` it opens once the pointer has rested on the part for a
  moment, and closes when the pointer has left both. If the part asks for
  `hover` events too, you get one `checked(true)` right before the panel
  opens or moves there, so you know what to show, none for the parts the
  pointer only crosses, and no `checked(false)`.
- With `secondary` or `click` the panel stays until it is dismissed, and
  the same gesture on the same part closes it. Your event arrives first.
- People can pin that panel or pop it out into a floating window like any
  other; while they do, resting on a part leaves it alone.
- A part that lists `panel` never opens it by a plain click unless it lists
  `click`; elsewhere on your bar item a click opens the panel as always.

```rust
fn app_button(app: &App) -> Node {
    Node {
        id: format!("app-{}", app.id),
        kind: Kind::Icon,
        text: format!("app:{}", app.id),
        action: format!("focus:{}", app.id),
        options: vec![
            option("hover", &format!("show:{}", app.id)),
            option("secondary", &format!("show:{}", app.id)),
            option("panel", "hover"),
            option("panel", "secondary"),
        ],
        ..blank()
    }
}
```

### On a bar

Your bar item, your panel and your sidebar card come with every plugin: people
place the item on any top, bottom or side bar and the card in the sidebar,
in Studio → Bars and Studio → Sidebar, and one item can sit on several bars at
once. A bar item isn't only a label: sliders, switches, buttons, segmented
controls and progress bars work there too (feature `ui.bar`).

- `context.instance` says how the bar runs, `horizontal` or `vertical`, and
  `context.height` (or `context.width` on a vertical one) is the room across
  it. The other is 0: your content decides it. Stack your parts in a column on
  a vertical bar; content wider than it is cut off.
- A slider is 96 px long unless you give it a `style.width`, or on a vertical
  bar, where it stands upright, a `style.height`. Dragging it never opens your
  panel.
- A switch or a button on the item opens the panel as well when it is clicked.
  Give it the option `panel` / `none` to stop that.
- With the option `scroll` on the item, people turn the wheel over it to
  change a value. Setting something this way is the person's own gesture, so a
  `settings:` change is allowed.

A night light item, for instance, needs the permission `settings:/night_light`:

<!-- {% raw %} -->
```rust
fn bar_item(tree: &mut Tree, context: &Context, on: bool, kelvin: f32) -> u32 {
    let lamp = tree.add(Kind::Icon, "moon");
    tree.node(lamp).id = "lamp".into();
    tree.node(lamp).action = "switch".into();
    tree.node(lamp).options = vec![option("panel", "none")];
    tree.node(lamp).style.tone = if on { Tone::Accent } else { Tone::Muted };

    let warmth = tree.add(Kind::Slider, "");
    let n = tree.node(warmth);
    (n.id, n.action) = ("warmth".into(), "warmth".into());
    // From cool to warm: fewer kelvins are warmer.
    (n.min, n.max, n.step, n.value) = (0.0, 4000.0, 100.0, 6500.0 - kelvin);

    let item = if context.instance == "vertical" { tree.column(6.0, &[warmth, lamp]) } else { tree.row(6.0, &[lamp, warmth]) };
    tree.node(item).id = "item".into();
    tree.node(item).options = vec![option("scroll", "step")];
    item
}

fn on_event(event: Event) {
    let (setting, value) = match (event.action.as_str(), event.value) {
        ("switch", _) => ("enabled", toggle().to_string()),
        ("warmth", Value::Number(v)) => ("night_temperature", set_kelvin(6500.0 - v).to_string()),
        ("step", Value::Number(steps)) => ("night_temperature", set_kelvin(kelvin() - steps * 100.0).to_string()),
        _ => return,
    };
    let payload = format!(r#"{{"pointer":"/night_light/{setting}","value":{value}}}"#);
    let _ = broker::submit(&broker::Request { capability: "settings:/night_light".into(), operation: "set".into(), payload });
}
```
<!-- {% endraw %} -->

For anything else the shell can do, from the volume to workspaces, see
[Controlling the shell](#controlling-the-shell).

(`Tree` is the small builder in the moon-phase example, `option` makes an
`OptionItem`, and `toggle`, `kelvin` and `set_kelvin` keep the plugin's own
state, as whole kelvins.)

### Window pictures

With the `windows.preview` permission granted, an `image` node whose `text`
is `window:<id>` shows a live picture of that window. Mandara draws it: your
plugin names the window and never gets the pixels. Pictures are captured on
this computer when the node first shows, follow the window's title and
focus while it is on screen, and are freed as soon as it isn't. A window
that closed, a compositor that can't capture windows, or a missing grant
shows a soft placeholder, so give the node a size and put the window's
title beside it. Take window ids from `windows.read`, and use
`windows.control` to focus or close one.

A view is checked before anything is drawn and refused whole (the plugin
keeps running) when it has more than 2048 nodes, 262144 bytes of text
(256 KiB), 2048 canvas marks, 32 options in a choice, 100000 list rows, or
a child index outside the view.

A third-party panel opens at 360 × 380 px (or its `[panel]` size) with
16 px of padding and a quiet line naming the plugin. One plugin instance
backs every surface, so state you keep in the plugin is shared between them.

**The design language decides how your nodes look.** People choose between
Mandara's own surfaces, liquid glass and Material 3 for the whole shell, and your
view follows: in Material 3 your buttons, choices, switches, sliders, groups,
text sizes and corners become Material's. You write the same view for all three
and there is nothing to detect. So use `tone` for what something means (`error`,
`warning`, `accent`) instead of fixed colours, leave heights to the node, and let
a column scroll when it could grow: Material's controls are taller.

## Desktop widgets

A plugin can also put widgets on the desktop, next to Mandara's own clocks,
weather and gauges (which are first-party plugins themselves). People find
your widgets in Studio → Desktop → Widgets and in the desktop's right-click
**Add widget** menu, place them anywhere, resize them and choose their
numerals, calendar and language.

List them in `plugin.toml`, so Mandara can offer them without loading your
plugin:

```toml
[[widgets]]
id = "moon"                     # lowercase letters, digits and - (unique)
name = "Moon tonight"           # translated through locales/
description = "Tonight's phase, large"
icon = "moon"                   # a bundled icon (default "package")
width = 280                     # logical px at scale 1 (default 320 × 180)
height = 200
```

Choose an icon for what the widget does. `sparkles` is reserved for AI
features; procedural generation and ordinary automation use other symbols.
At most 16 widgets per plugin.

`render` draws each placed widget with `context.surface = desktop` and
`context.outlet` set to its id; `context.instance` tells placed copies
apart, `width` and `height` are its size now, and `numerals` (`auto`,
`western` or `eastern-arabic`), `calendar` (`gregorian`, `hijri`, `both` or
`none`) and `language` (a code, empty for the interface language) are the
person's choices for its text. Honour them: write Eastern Arabic digits
when asked (or when `auto` and the language is Arabic), and leave dates out
for `none`.

```rust
fn render(_theme: Palette, context: Context) -> Option<View> {
    match context.surface {
        Surface::Desktop if context.outlet == "moon" => Some(moon_widget(&context)),
        _ => None,
    }
}
```

The view is drawn on a glass card of that size in the theme. Switching your
plugin off in Studio hides its widgets (people keep them in their list),
and nothing of it runs until one of its widgets is placed and shown.

## Outlets in plugin.toml

```toml
# Plugin-level fields first: after a [table] or [[array]] header, TOML
# would give them to that table.
# Operations other plugins may call (they need plugins.call:moon-phase).
serves = ["phase"]
# Where its code lives and where to report problems: Studio shows
# "Source code" and "Report an issue" on its page and its store card.
repository = "https://github.com/you/moon-phase"
support = "https://github.com/you/moon-phase/issues"

# Its panel's size (logical px; 280–720 wide, 200–880 tall).
[panel]
width = 380
height = 572

# Typed first in the launcher, it asks only this provider. With global =
# true it also adds a few results to plain searches, once the person grants
# `launcher.global` (it then sees what they type). At most 4 providers.
[[launcher]]
id = "moon"
name = "Moon phases"
prefix = "moon "
icon = "moon"

# A tab in a Studio page's tab bar: themes, bars, desktop or wallpaper.
[[studio-tabs]]
page = "desktop"
id = "moon"
title = "Moon"
icon = "moon"

# A whole page in Studio's sidebar, under Extend (at most 2). Render it for
# the `studio` surface with this id as the outlet; it can't share an id
# with one of your Studio tabs.
[[studio-pages]]
id = "moon-studio"
title = "Moon Studio"
icon = "moon"

# Commands: `mandara msg plugins run moon-phase remind`, from a compositor
# shortcut, a hook, a workflow or an agent. `mandara msg plugins commands`
# lists every plugin's.
[[commands]]
name = "remind"
summary = "Post a reminder of the next full moon"
```

Studio tabs appear after a page's own tabs with an "Added by …" line above
your view, so people always know what is yours. Studio pages are listed in
the sidebar's Extend group after Studio's own pages, only while your plugin
is on, with your plugin's name beside the title; the page's header reads
"Your Plugin › Your Page" with the "Added by …" line under it, and the
keyboard's page-to-page keys reach it in that order. Studio's own pages
never change. A page title has at most 40 characters, no control or
text-direction characters, and can't be the name of one of Studio's own
pages or groups (in any letter case; a translation that takes one hides
the page, and one with hidden characters falls back to your English
title). `mandara msg studio plugin-page/<plugin>/<page>` opens one, and the
launcher finds it as "Your Plugin › Your Page". Launcher results run
`mandara msg plugins launch <plugin> <provider> <id>` when chosen, and you
get a `launch` event; a command arrives as a `command` event with its name
and words.

## Capabilities

Every service is a capability: list it in `permissions`, and the person
grants it on your plugin's page in Studio (Plugins → your plugin →
Permissions). Declaring grants nothing, every grant can be revoked at any
time, and Mandara checks the live grants when each request arrives:
revoking closes open subscriptions at once and image handles that relied on
the grant stop drawing. Ask only for what you use.

| Capability | Operations (payload → answer) |
|---|---|
| `commands` | Interface commands through `host::command` (declaring it is consent; commands a capability below covers need that capability too). |
| `media.read` | `status` → the track (`title`, `artist`, `album`, `position`, `length`, `status`, `can_next`, `can_seek`, `volume`, `art` image handle, `at_ms`); `subscribe` → the same, again on every change. |
| `media.control` | `play-pause`, `next`, `previous`, `seek {seconds}`, `volume {level 0–1}`. |
| `wallpaper.read` | `current` → `{name, image}`; `list {offset, limit ≤ 60}` → `{total, offset, items: [{name, image}]}` of the wallpaper folder. |
| `wallpaper.set` | `apply {image}`: a handle from `wallpaper.read` or `files.folders` only (needs a user gesture). |
| `files.folders` | `folders` → the folders the person chose for you in Studio (`{id, name}`, never paths); `list {folder, offset, limit}` → image names and handles (or `list {project, offset, limit}` for the pictures inside one project); `projects {folder, offset, limit ≤ 60}` → `{total, offset, items: [{project, name, title, kind, live, preview}]}`, the folders directly inside it as opaque project handles, with the title and type from a `project.json`, `live` when it can run as a live wallpaper, and a preview image handle (its declared preview, else its first image, `0` when none); `choose` opens your Studio page to add one (needs a user gesture). |
| `files.read` | With `files.folders` and an approved folder: `entries {folder, offset, limit ≤ 60}` (or `{directory: handle, ...}`) lists regular files and subfolders as `{name, kind, handle, size}`; `read {file: handle, offset, limit ≤ 65536}` returns `{encoding: "base64", body, size, offset, next_offset, eof}`. Entries scan at most 20,000 names and report `truncated`. Links and special files are skipped. This permission is separate from image/project browsing and must be granted explicitly. |
| `wallpaper.live` | `render {project, output?}` plays a project handle from `projects` as a live wallpaper, on one display (a name from `status`) or on every display that shows the wallpaper (needs a user gesture) → `{rendering: [outputs], renderer}`; `stop {output?}` ends your scenes → `{stopped}`; `status` → `{renderer, problem?, outputs: [{output, state: off, running, paused or failed, plugin, error}]}`. Needs `files.folders` too. |
| `notifications.send` | `send {title, body}`. |
| `windows.read` | `list`, `active` (the JSON of `mandara msg window list` / `window active`; each window in the list has its `id`, `app_id`, `app_name`, `title`, `activated` and `minimized`, the last used first). |
| `windows.control` | `focus {id}` (your open panel closes unless it is pinned), `close {id}` (closing needs a user gesture). |
| `windows.preview` | Not a service: lets an `image` node show a live picture of a window ([Window pictures](#window-pictures)). |
| `workspaces.read` | `list`. |
| `workspaces.control` | `view {workspace 1–32}`. |
| `system.read` | `resources`, `power`. |
| `clipboard.read` | `text` → the copied text (needs a user gesture), at most 64 KiB; `null` when something else is copied, or a password manager's secret. |
| `clipboard.write` | `text {text}` copies it; `picture {picture}` copies a picture you may look into. |
| `clipboard.image` | `picture {codes?}` → the copied picture as `{picture, width, height, codes?}`, or `{picture: null}` when none is copied (needs a user gesture). |
| `files.pick` | `open {types?, multiple?}` opens the file dialog → `{files: [{name, size, file, picture?}]}`, or `{cancelled: true, files: []}` (needs a user gesture); `read {file, offset?, limit?: 4 to 65536 bytes, as?: "text" or "base64"}` → `{encoding, body, size, offset, next_offset, eof}`; `save {name, text or base64 or picture}` asks where to save → `{saved: true, name}` or `{cancelled: true}` (needs a user gesture). See [What the person hands you](#what-the-person-hands-you). |
| `screen.capture` | `region {codes?}` freezes the screen and lets the person drag over a part of it → `{picture, width, height, codes?}` of that part, or `{cancelled: true}` (needs a user gesture). |
| `camera.use` | `cameras` → `{cameras: [{id, name}]}`; `start {camera?, mirror?}` → `{camera, name, width, height}` (needs a user gesture); `scan` → `{codes}` once one is in front of it; `picture {codes?}` → `{picture, width, height, codes?}`; `status`, `stop`. See [The camera](#the-camera). |
| `pictures` | `codes {picture}` → `{codes: [{format: "qr", text}]}`; `pixels {picture, max?, format?: "rgba" or "gray"}` → `{width, height, format, base64}`; `make {width, height, format?, base64, scale?}` → `{picture, width, height}`. Needs no grant: it only works with pictures the person handed you and your own. |
| `open.web` | `open {url}`: https only, no user name or password (needs a user gesture). |
| `osd.show` | `show {title, icon, level 0–100}`. |
| `theme.control` | `mode {mode: "light" or "dark"}`. |
| `settings:<pointer>` | Appearance settings at or inside a config path, such as `settings:/style`, `settings:/bar/height` (that key on every bar) or `settings:/wallpaper`: `get {pointer}` → `{pointer, value}`; `set {pointer, value}` → `{pointer, value}` as stored, or `set {changes: [{pointer, value}, …]}` (up to 16, all or none) → `{changes: [{pointer, value}, …]}` (needs a user gesture). `pointer` is a JSON pointer like `mandara msg config set` takes, inside the one you declared. See **Settings** below for what it can reach. |
| `shell.read:<area>` | `run {command: [words]}` → the JSON of that `mandara msg` command, for the commands of one area that only tell something; `subscribe {command: [words]}` → the same, again whenever it changes. See [Controlling the shell](#controlling-the-shell). |
| `shell.control:<area>` | The same, and every command of that area plugins can run: volume, brightness, displays, Wi-Fi, Bluetooth, power, bars, looks, apps, notes and the rest. Some need a user gesture, and for some Mandara asks the person first. |
| `events` | `subscribe {topic}`: `theme`, `wallpaper`, and with their read capability `windows`, `workspaces` and `power`, and with `wallpaper.live` `live-wallpaper` (the `outputs` of `status`). Each change arrives as `{topic, value}`. |
| `timers` | `after {ms}` (5 s to 1 day) or `every {ms}` (at least a minute): wake-ups arrive as replies. Needs no grant. |
| `launcher.global` | Not a service: lets your `global` launcher providers see plain searches and add results to them (at most 2 plugins are asked per search). |
| `net:<host>` | `fetch {url, method GET or POST, body}` returns text (up to 1 MiB); `fetch-binary` returns up to 2 MiB as `{status, encoding: "base64", body}`; `fetch-image {url}` uses GET and returns `{status, image}` for a PNG, JPEG or WebP picture (4 MiB encoded, at most 4096 px per side). All use the exact approved HTTPS host on port 443, no redirects/proxy/private addresses, and the existing 10 s network budget, which includes looking the name up (at most 4 lookups run at once, 2 of them for one plugin). Request bodies stay under 16 KiB. Two requests run at a time, with at most 32 waiting across plugins. |
| `net.images` | `fetch-image {url}` from any public HTTPS website, for plugins that show pictures from many sites (album covers, previews, avatars). The same rules as `net:<host>`: https on port 443, a public DNS name (never an IP address, `localhost` or a local-network name such as `.local`, `.lan` or `.internal`), addresses checked and pinned, no redirects, proxy, user name or password. Only pictures come back, as image handles; any failure to fetch one is the same error, `the picture couldn't be loaded`, so a plugin can't map which names lead into your network. Studio tells the person those sites see which pictures you ask for. |
| `plugins.call:<id>` | Any operation plugin `<id>` lists in `serves`, with a JSON payload; answered on the next tick (calls never nest). |

**User gestures.** Reading the clipboard (its text or picture), opening a
page, a file dialog, capturing the screen, starting the camera, setting a
wallpaper, starting a live wallpaper, closing a window, changing a
setting, opening the folder chooser and the shell commands marked
`…-after-click` or `ask` only work while
your plugin handles the person's own input: a click, key press or typed
text in your view, or a launcher result or command they chose in the
launcher (Enter or a click). A command run any other way (`mandara msg
plugins run` from a shortcut, a hook, a script or an agent) reaches your
plugin as usual but is no gesture, and neither is a render, a timer or a
reply. One gesture allows one
such request; a request made at another time fails at once. For settings,
that one request may be a batch: a "Coastal preset" button changes its
radius, opacity and font together with one `set {changes: […]}`, which
lands whole or not at all (a second `set` from the same click fails).

**Results arrive on the next tick.** Replies are delivered a frame after
the call that caused them, never inside it, so answering a reply with a new
request is fine and can't loop the shell.

For asynchronous launcher providers, cache your reply in `extension-event`
and return the cached hits from `launcher-query`. A broker reply refreshes an
open launcher query that used your plugin, even when its first result was empty.
The selected result is kept when it still exists. Closing the launcher removes
its subscription; no launcher refresh timer runs in the background.
Permission changes replace pending replies with cancellation errors. Clear the
matching pending query on an error so the same search can retry after approval.

Studio's folder permission offers **Find Steam Workshop folders**. It reads
Steam's registered libraries, including libraries on other drives and Flatpak
Steam, then presents existing Workshop content folders for individual approval.
Discovery grants nothing. General file reads additionally need `files.read`;
directory traversal uses host-issued handles and refuses links and special files.
At most two file operations run at a time, with one per plugin and at most 32
waiting across plugins. A stalled folder in one plugin leaves a worker for others.

Use `fetch-image` for supported static pictures, then put the returned image
handle in a view or launcher hit. With `net:<host>`, API and picture CDN hosts
each need their own permission; `net.images` covers pictures from any public
host. Images share a content-addressed disk cache, bounded to 256 files and
64 MiB (the least recently fetched go first), and decode through the existing
thumbnail worker at the size they are drawn; the one transient full decode
behind that is bounded by the decoder's own allocation limit (160 MB of
pixels, plus at most 8 MiB for a colour profile and text beside them). Evicted
handles may need fetching again; GIF animation is not supported.

**Settings.** `settings:<pointer>` lets a theme switcher, a bar tuner or a
wallpaper clock change how Mandara looks, the way Studio does: a change
lands at once on every surface and is saved after the usual short pause.
What it can reach is the part of your pointer inside Mandara's appearance
settings: the theme and its colours, style, typography, motion's springs
and speed, grain, panels' look, the bars' and side bars' look, the dock's
look, the sidebar, the launcher's look, notifications' and OSDs'
placement and look, screen corners, the window switcher's and session
menu's look, the wallpaper's fill, transition, desktop clock and depth
split, the desktop menu's look, and the night light: `/night_light/enabled`,
`/night_light/schedule` (`sun`, `fixed` or `always`) and
`/night_light/night_temperature`. Declare `settings:/night_light` for a bar
item that switches it and sets its warmth.
It can never reach (Mandara refuses them whatever you declare, and checks
again on every request): what runs or opens something (apps, commands,
hooks, scripts, launcher commands, workflows and providers, startup apps,
click actions, bar contents), files, folders, paths and web addresses,
plugins, grants and the lists of plugins switched on or removed, shortcuts
and keybinds, the compositor's rules, binds and include lines, the
greeter, lock screen, updates, network, power and privacy, and anything
that holds a password, key or token. Settings that look like appearance
but do something else are refused by name too, each for its reason: the
wallpaper depth mode (it downloads a model and runs it), the depth effect
switch, the weather and audio ring on the desktop clock, visualizers (they
capture sound), window previews in the switcher (they capture windows),
the app name on notifications and the source badges in the launcher (a
plugin could hide who it is), what the launcher remembers or catches,
contrast and reduced motion (your accessibility choices), motion
presets for the compositor's windows, and where floating panels sit.
A `/bar/…` pointer changes every bar at once (reading it reads the primary
bar); `/bars/<id>/…` names one bar, and a scope naming one bar never
reaches `/bar/…`.

A value is refused when it is the wrong type for the setting (nothing
changes), when it holds text that looks like a path, a web address or a
command line, when it is larger than 512 items or
text longer than 256 bytes, or when a number it changes is outside what
Studio offers for that setting: a slider's range or a choice's values (a
number left as it is passes, so you can write back what you read). No opacity a plugin sets
goes below 0.3, so notifications, panels and the rest stay visible.
An object changes only the keys it names (`set /style {"shadows": false}`
keeps the radius as it is) and is answered with those keys as stored (and
its `kind`), never the ones it left alone, such as your wallpaper's path
beside a theme's `variant`; a key the setting doesn't have is refused, and
an object of another `kind` (a theme from a preset instead of a seed
colour) replaces the setting whole. One `set` changes each setting once:
two pointers that reach the same setting (`/bar/height` with
`/bars/main/height`, or `/style` with `/style/shadows`) are refused
together. The live config decides the rest: a theme preset that doesn't
exist, a fill colour that isn't `#rrggbb` hex, and, while Typography →
System fonts → "Apply Mandara fonts to the desktop" is on, the interface,
display, Arabic and monospace families (your other apps use them too) are
refused; the per-surface families stay open. The desktop clock's `clock_x`, `clock_y`,
`clock_scale`, `clock_style`, `show_date` and `desktop_clock` move and
switch the clock widget they mirror, however small the change (a change
the widgets can't show, such as switching the clock off while a second
clock is on, is refused; only the keys you write are checked). A change
is also refused when it would reach past its own settings: a bar's
`side_gap` that would change your windows' gaps while Compositor → "Gaps
follow the bar" is on, or a clock (or its date line) that would start
fetching the weather for the person's location.
Settings are committed by the running shell: in Studio open on its own, a
plugin's `get` and `set` go to the shell, which checks the grant again
(one withdrawn or changed since Studio saw it is refused with `Plugin
permissions changed. Try again.`), applies a `set` all or none to its own
config and answers with what happened. If the shell took the requests
but its answer didn't come back in time, the answer is the error `the
shell didn't answer in time: the change may have landed (read the setting
to see)`: unlike any other error, the change may have landed, so read the
setting before trying again (the shell drops a request it hadn't started
once nobody waits for it). Only when no shell is running at all does
Studio commit the change itself: it checks your grant in Studio and again
in the saved config file (one withdrawn or changed there, by a shell that
has since stopped, is refused the same way), applies a `set` all or none
to the file as it is, and the running shell, once started, reads it like
any other edit. Changes wait for a short write tick, so dragging a slider
writes at most once a tick: a newer change to the same settings replaces
the waiting one, answered with `{pointer, replaced: true}` (for a batch,
`{changes: [{pointer}, …], replaced: true}`, naming each of its settings).
A newer change the live config would refuse is refused at once and the
waiting one stays; in Studio on its own, where the shell decides, the
waiting change goes along before the newer one and is answered with its
own outcome, so a newer one the shell refuses leaves it. At most 32
requests wait across plugins.
A plugin may declare at most 16 settings permissions.

### What the person hands you

Your plugin has no files, screen or camera of its own. It asks, the person
picks with something Mandara draws, and you get exactly what they picked:

- **A file** (`files.pick`). `open` shows the desktop's own file dialog,
  titled with your plugin's name. `types` narrows it: MIME types (`image/*`,
  `text/plain`) and endings (`.csv`), up to 16. You get each file's name,
  size and a `file` handle to `read` in parts of up to 64 KiB, never its
  path. A PNG, JPEG or WebP also comes as a `picture` handle. `save` writes
  your text, bytes (as base64) or a picture where the person says; the
  dialog asks before it replaces a file.
- **A part of the screen** (`screen.capture`). `region` freezes the screen
  and the person drags over what you may see; letting go of the button
  answers you at once. Enter gives you the whole screen, Esc nothing. Only
  the selected part leaves the frozen picture.
- **The copied picture** (`clipboard.image`).
- **The camera** (`camera.use`): see below.

Your panel makes way by itself and comes back afterwards, so don't close it:
for a capture your panel, your floating panel and an open sidebar leave the
screen first. What stays there otherwise, such as your bar item, a desktop
widget or a pinned sidebar, can be in the picture. Only one thing is picked at a time.

With `codes: true` the answer also has the QR codes in the picture, as
`codes: [{format, text}]`, read on a worker, light on dark too. So a scanner is
one request:

```rust
// A click on "Scan from screen".
("scan", Value::Activate) => broker::submit(&broker::Request {
    capability: "screen.capture".into(),
    operation: "region".into(),
    payload: r#"{"codes":true}"#.into(),
}),
```

A `picture` is an image handle like any other: put it in an `image` node.
What the person handed you, and what you made, you may also look into with
`pictures`: `codes` finds the codes in it, `pixels` gives you its pixels (at
most `max` along a side, 512 unless you say, and 2 MiB in all), and `make`
turns pixels of yours into a picture (`gray`, one byte each, or `rgba`, four;
`scale` draws each as a square that large, up to 2048 px a side). Covers,
wallpapers and pictures from the web can be shown, never looked into.

These pictures live in the session's memory, in files only the person can
read, and never in the picture cache on disk. You may hold 16 of them and
48 MiB; past that the oldest goes, and all go when your plugin unloads or the
permission is withdrawn. At most 32 pieces of picture work wait across
plugins, one at a time.

[`plugins/examples/code-scanner`](plugins/examples/code-scanner) does all of
this: it reads codes from the screen, a file, the camera and the clipboard,
and makes, copies and saves them.

### The camera

The camera is on only while the person can see what it sees. Ask `start` from
a click, and once it answers show the live picture: an `image` node with
`image` 0 and the text `camera:`, at least 96 × 72 px, in your panel or your
sidebar card, with at least that much of it in sight. Mandara draws it, mirrored like a mirror (`mirror: false` turns
that off; your pictures never are). When it isn't on screen for 3 seconds,
because the panel closed, something covers it or it was scrolled away, or as soon as the screen is
locked or the permission withdrawn, the camera stops.

You don't get a stream, and nothing at all before the live picture was drawn
once. `scan` waits until a QR code is in front of the camera
and answers with it; ask again for the next. `picture` takes one picture at
the camera's own size. When the camera stops, for any reason, whatever still
waits is answered with an error, so keep a `scan` open to know.

- One plugin uses the camera at a time; another one's `start` fails.
- `start` fails with a reason you can show: `no camera is connected`, `another
  app is using the camera`.
- The privacy indicator shows the camera like any other app's use of it.
- Cameras that only work through libcamera (some laptops' MIPI sensors) aren't
  found.

### Controlling the shell

Anything the shell can do with a command, your plugin can do too, one area of
the shell at a time. `mandara commands` lists every command, and
`mandara commands --json` says for each what a plugin needs: its
`plugin.permission` and `plugin.level`.

```toml
permissions = ["shell.control:audio", "shell.read:network"]
```

```rust
broker::submit(&broker::Request {
    capability: "shell.control:audio".into(),
    operation: "run".into(),
    payload: r#"{"command": ["audio", "volume", "set", "40"]}"#.into(),
})
```

`command` is a list of words, not a line: a value with spaces is one word, and
nothing is quoted. The answer is the JSON that `mandara msg` gets for the same
command, or its error. `shell.control:<area>` includes
reading, so you never need both for one area.

| Area | What it covers | Asks the person first |
|---|---|---|
| `audio` | Volume, sound devices and equalizer | `equalizer export`, `equalizer import`, `sound import`, `sound install` |
| `media` | Music, radio and soundscapes | `radio add` |
| `display` | Displays, brightness and night light | nothing |
| `appearance` | Themes, wallpapers, icons and fonts | `boot apply`, `boot import`, `boot install`, `boot restore`, `cursor import`, `cursor install`, `cursor remove`, `depth download`, `fonts install`, `fonts remove`, `fonts sources add`, `fonts sources remove`, `icons import`, `icons install`, `icons remove`, `look export`, `look import`, `theme apps enable`, `theme apps import`, `theme export`, `wallgen schedule` |
| `layout` | Bars, dock, panels and desktop | `hotcorners trigger`, `profile apply`, `sidebar tab widget add` |
| `network` | Wi-Fi, network and VPN | `network hotspot start`, `network ipv4 set`, `network saved forget`, `network vpn import`, `network vpn remove`, `tailscale exit-node` |
| `bluetooth` | Bluetooth devices | `bluetooth forget`, `bluetooth pair`, `bluetooth trust` |
| `power` | Battery, power profile and keep awake | nothing |
| `session` | Lock, sleep, log out and shut down | `quit`, `restart`, `session do`, `session reboot-to`, `session run` |
| `windows` | Windows, workspaces and compositor | `compositor dispatch`, `compositor fix`, `compositor install-include`, `compositor sync` |
| `apps` | Apps, launcher and tray | `apps autostart add`, `apps autostart enable`, `apps default set`, `apps install`, `apps jobs trash-file`, `apps uninstall`, `launcher run`, `launcher workflow run` |
| `notifications` | Notifications and progress | nothing |
| `clipboard` | Clipboard history | `clipboard copy * paste`, `clipboard edit` |
| `capture` | Screenshots, recording and color picker | `ocr`, `panel capture` |
| `planner` | Notes, tasks, calendar and timers | `calendar add`, `notes export` |
| `files` | Drives, shared files, shelves and backups | `backups cleanup confirm`, `backups cleanup locations`, `backups cleanup preview`, `backups cleanup review`, `backups init`, `backups restore`, `backups storage confirm`, `backups storage inspect`, `backups storage preview`, `dock trash`, `drives open`, `drives unlock`, `share clipboard`, `share file`, `share screenshot`, `share text` |
| `system` | Processes, services and system details | `containers pause`, `containers restart`, `containers start`, `containers stop`, `containers unpause`, `hooks test`, `ports kill`, `processes kill`, `screentime reset`, `services disable`, `services enable`, `services restart`, `services start`, `services stop` |
| `updates` | Software updates | `updates apply`, `updates nixos run`, `updates run` |
| `devices` | Phone and smart home | `home action`, `phone action` |
| `web` | Weather, feeds and online services | `feeds discover`, `feeds export`, `feeds import`, `feeds refresh *`, `feeds subscribe`, `git fetch`, `universe open` |
| `ai` | AI chat, models and translation | `agent prepare`, `agent purge`, `models download`, `models remove` |
| `location` | Your location and time zone | `time auto`, `time zone` |
| `faith` | Prayer times, Quran and hadith | nothing |
| `games` | Games | nothing |

Each command has a level, whatever the person granted:

| Level | What it means |
|---|---|
| `read` | Runs at once, from a timer too. `shell.read:<area>` is enough. |
| `read-after-click` | Private (copied text, notifications, processes, logs, the launcher's results): needs a user gesture. `shell.read:<area>` is enough. |
| `change` | Runs at once: volume, brightness, warmth, media, do not disturb, workspaces, looks. Sliders and schedules work with these. |
| `change-after-click` | Needs a user gesture, one for each command: Wi-Fi and Bluetooth on or off, closing a window, deleting a note, unmuting the microphone, staying awake, locking the screen. |
| `ask` | Needs a user gesture, and then Mandara asks the person in its own window, which names your plugin and shows the exact command. Refusing answers your request with the error `the person said no`. The command may have at most 400 bytes. |
| `never` | Refused whatever is granted. |

A `*` stands for any word, or the rest of one: `home action * toggle` needs a click, any other
`home action` asks. `plugin.arguments` in the catalog lists these. A web
address, a path to write to, a new trusted device or another plugin's card
always asks, because a click in your plugin doesn't show where it leads. So
does the Install button of one of Mandara's own notifications.

`notifications send` posts under your plugin's name, and `launcher search`
finds apps, sums, emoji and wallpapers; copied text, files and windows have
areas of their own.

These are `never`: passwords and one-time codes, Mandara's settings file
(use `settings:<pointer>`), app permissions, installing or granting plugins
and the `plugins` commands, pressing another plugin's buttons (use
`plugins.call:<id>`), and previews that look like a real password prompt or
lock screen. A command that is new in a release and not sorted yet is refused
as well.

`subscribe` follows the states the shell keeps anyway, so nothing polls:
`audio status`, `bars list`, `bluetooth status`, `dock status`,
`media status`, `network status`, `nightlight status`,
`notifications status`, `privacy status`, `side-bars status`,
`theme current`, `wallpaper current`, `weather`, `window active`,
`window list`, `workspace list`.
The first answer is the state now; later ones come only when it differs. When
the person changes any of your permissions, every subscription ends with an
error: ask again for the ones you may still have, as the example does.

Up to 30 commands a second run for one plugin; more wait their turn. When a
slider is dragged, a newer value replaces the ones still waiting, which are
answered with `{"replaced": true}`, so the last value always lands and you may
send every step. While the screen is locked, commands that need a gesture are
refused, and while Mandara asks the person something, so are all that change
anything. These run in the shell: in a Studio tab they answer with an error.

Ask only for the areas you use: the person sees each of them, and an area that
can only be read reads better than one that can be controlled. They may grant
some and not others, and take one back at any time, so show what works and
leave out the rest.

[`plugins/examples/quick-controls`](plugins/examples/quick-controls) does all
of this in a few hundred lines: a volume slider for any bar, switches that
follow the shell, a button that asks first, and a view for the time before
anything is granted.

**Limits.** At most 8 requests wait or run per plugin and 8 subscriptions
stay open; a request payload is at most 16384 bytes (16 KiB) of JSON, 1 MiB for
`files.pick` `save` and `pictures` `make`, and a
reply at most 4 MiB (an answer from another plugin's `serves` at most
256 KiB); 32 replies, and at most 8 MiB of them, wait for you (past 32
the oldest goes; past 8 MiB the oldest large replies are answered with
the error `reply dropped: too many large replies waiting` instead, so every
request still gets an answer; a subscription's older update is replaced by
its newest); 256 image handles per instance. A reply too large for these is
an error, never cut short.

| Limit | Size |
|---|---|
| `fetch` text response | 1 MiB, and at most 4 MiB once escaped as JSON text (a body full of control characters is refused with that reason: use `fetch-binary`) |
| `fetch-binary` response | 2 MiB (about 2.7 MiB as base64) |
| `fetch-image` picture | 4 MiB encoded, 4096 px per side, decoded at the drawn size |
| `files.pick` `read` | 64 KiB at a time; up to 32 files from one dialog |
| A picture the person hands over | 34 million pixels, 12,000 px per side |
| Private pictures | 16 and 48 MiB per plugin, the oldest first |
| Picture disk cache | 64 MiB and 256 files, least recently fetched first |
| Request body | 16 KiB |
| Network requests | 2 running, 32 waiting across plugins |
| Broker reply | 4 MiB; 8 MiB waiting per plugin |
| Settings changes | 32 waiting across plugins; up to 16 in one `set`; text up to 256 bytes; opacity at least 0.3 |

## Security model

- The sandbox is unchanged: no files, network, environment or programs,
  and blocking waits return at once. Services are reached only through the
  broker, and the broker is enforced by Mandara, never by WIT alone.
- Requests are checked three times: when submitted (declared, granted, a
  known operation, the payload's size and shape, a user gesture where
  needed), against the live config before anything runs, and again when a
  result is delivered. Revoking a grant applies to every loaded plugin at
  once, drawn or not.
  Internal per-plugin permission generations also cancel earlier work and
  non-asset handles when access is revoked then restored before Studio's edits
  reach the shell. Restoring a permission never revives an earlier request.
- A plugin id belongs to the repository it was installed from. While that
  plugin is installed, another repository's plugin with the same id is
  refused. Once it is uninstalled, the other one can be installed, and it
  starts with no permissions, settings or stored data from the first (a
  copy of the settings and data stays in `~/.local/share/mandara/plugin-kept`);
  reinstalling from the same repository keeps them. A repository that was
  renamed or moved counts as another one. A copy someone put in the plugins
  folder by hand belongs to no repository: it has to be uninstalled first too.
- Shell commands (`shell.read:<area>`, `shell.control:<area>`) are sorted one
  by one into areas and levels, and an unsorted one is refused. The ones that
  can't be taken back are confirmed in a window of the shell's own, where text
  that hides or reorders characters is made visible, the safe answer is the
  one Enter gives, and "Allow" takes clicks only after a moment. The grant is
  checked again after the answer.
- `host::command` also needs the capability a
  command stands for (media commands need `media.control`, `notifications
  send` needs `notifications.send`, and so on), so `commands` can't get
  around a revoked grant.
- Views must be trees (each node has one parent), so a small view can't
  expand into a huge one; list rows are at least 16 px.
- Pictures are measured from their headers before decoding and refused past
  about 40 megapixels; decoded sizes are rounded so the cache stays small.
- Image handles are opaque and belong to one plugin instance; their files
  are re-checked against the grants before every draw. Folder listings
  never leave the granted folder (links pointing out are skipped), and
  links are resolved when a folder is read, so a folder swapped for a link
  since it was listed can't lead out either. Project handles die with the
  folder's grant and are never drawn.
- Live wallpapers run only a renderer Mandara knows
  (`linux-wallpaperengine`, a build with `--layer`), found on `PATH` when you
  ask. Mandara writes its whole command line: the project folder from your
  handle, checked again inside the granted folder; the display from its own
  list; your video wallpaper frame-rate limit, sound and mouse off, and its
  usual pause for fullscreen windows. Plugins never send a program, an argument, a path or
  an environment variable. Only scene and video projects run (web ones run
  scripts). The renderer gets no shell, a minimal environment and no
  input, leads its own process group, and is killed if the shell dies. One
  runs per display. It is paused (`SIGSTOP`) where the desktop can't be
  seen, by the video wallpaper rules, and it ends when any wallpaper is
  applied, either grant is revoked, the plugin is switched off, removed or
  rebuilt, the display goes away or the shell quits.
- What the person hands over (`files.pick`, `screen.capture`, `clipboard.image`,
  `camera.use`) each needs its own grant and a user gesture, and each shows the
  person what is happening in something the shell or the desktop draws: a dialog
  or a frozen screen that names the plugin, the camera's live picture. The plugin
  gets that file, that part of the screen, that picture, and never a path, a
  device or a stream. Nothing is captured while the screen is locked. The pictures are
  files of mode 0600 in the session's runtime folder, deleted with their last
  handle. Only pictures handed over or made by the plugin can be read as
  pixels or codes.
- Payloads never become command lines: window and workspace ids are
  validated, and controls run Mandara's own documented commands.
- Plugin-to-plugin calls need both sides: the caller's grant and the
  callee's `serves`. They run on the next tick, so two plugins can't call
  into each other re-entrantly.
- Network: one host per capability, https only, no redirects. The host's
  addresses are checked once and the connection is pinned to exactly those
  (a second lookup can't redirect it to your network: DNS rebinding).
  `net.images` follows the same rules for any public host, refuses IP
  addresses and local-network names before looking anything up, and only
  ever answers with an image handle.
- Settings: a `settings:` permission reaches appearance settings only,
  through an allow-list kept by Mandara, a deny-list of anything that
  names a program, command, file, address, plugin, grant, shortcut or
  security setting, and a list of look-alike settings that download,
  capture, go online, keep your data or undo an accessibility choice.
  Mandara checks the pointer, the scope, the lists and the value when you
  submit, again against the live config before it writes, keeps every
  number inside Studio's own range for it (and every opacity at 0.3 or
  more), and writes the way `mandara msg config set` does (a value of the
  wrong type changes nothing). The interface commands `commands` allows
  never change a setting on their own: `theme mode` needs `theme.control`,
  and `switcher bind` (which would write a shortcut) is refused.
- Studio loads a plugin's tab in its own process; there, the services that
  belong to the shell (media, windows, events, …) answer with an error.
  `wallpaper.live` forwards typed status, render and stop requests to the shell,
  which rechecks its current grants, plugin state, display and project before
  acting. Studio never owns a renderer process and cannot supply its executable
  or arguments. The same pause, stop and crash-cleanup rules apply from either
  interface.
- Combined grants add up. A plugin that may read something (your media,
  clipboard, windows, chosen files, screen or camera) and connect to the internet could send what it
  reads there; Studio warns when a plugin has both.
- Spoofing: plugin panels end with a quiet line naming the plugin, Studio
  tabs and pages say "Added by …", launcher results name their plugin, and
  fields never mask text (no fake password prompts).
- The compliance check probes every surface, desktop widget, Studio tab,
  Studio page and launcher provider, and fails a release whose views break a limit,
  whose launcher runs past its budget, or that needs features no host has.

## Designing views

Mandara's surfaces are calm and consistent, and yours should blend in: one
surface, sections as `group`s with rows and a value at the trailing edge,
one filled `accent` button at most, a segmented `choice` for switching
views, `caption`-sized muted text for context, tabular figures for numbers,
and real artwork (images or canvas marks) rather than emoji used as art.
Check light and dark themes and right-to-left languages before publishing.
The moon-phase example shows each of these; `quick-controls` shows a bar item
that works on every edge and controls the shell, and `code-scanner` works with
files, the screen, the camera and longer text.

## Walkthrough: the moon-phase example

[`plugins/examples/moon-phase`](plugins/examples/moon-phase) is a complete
plugin: a moon icon with the lit percentage in the bar, and a panel with
tonight's moon as rendered
artwork, a look-ahead slider, a segmented view switch, grouped details, an
illumination chart, a virtual list of coming full and new moons, a date
field and a reminder. It adds a month-of-moons tab to Studio → Desktop,
launcher results (`moon `), `remind` and `show` commands, a desktop widget,
remembers its view in private storage, and serves a `phase` operation to
other plugins. Its moon pictures are original, rendered by the Rust program
in [`art/`](plugins/examples/moon-phase/art) for every phase and hemisphere.
Read [`src/lib.rs`](plugins/examples/moon-phase/src/lib.rs) alongside this;
the notes below cover the parts every plugin has.

| Its panel | Its tab in Studio → Desktop |
|---|---|
| <img src="docs/screenshots/plugin-showcase-dark.webp" alt="The moon-phase panel in the dark theme" width="300"/> <img src="docs/screenshots/plugin-showcase-light.webp" alt="The moon-phase panel in the light theme" width="300"/> | <img src="docs/screenshots/plugin-studio-tab-dark.webp" alt="The moon calendar tab in Studio, dark" width="420"/> <img src="docs/screenshots/plugin-studio-tab-light.webp" alt="The moon calendar tab in Studio, light" width="420"/> |

**Named sizes on a 4 px rhythm.** Every size and gap is a constant:

```rust
const HERO_MOON_PX: f32 = 72.0;
const ROW_MOON_PX: f32 = 16.0;
const TITLE_PX: f32 = 20.0;
const CAPTION_PX: f32 = 11.0;
const SECTION_GAP: f32 = 16.0;
const ROW_GAP: f32 = 8.0;
```

**Negotiate what you use.** An older Mandara without one of these refuses
to load the plugin with a clear message:

```rust
fn negotiate(_host: HostInfo) -> Vec<String> {
    FEATURES.iter().map(|f| (*f).to_string()).collect()
}
```

**Real artwork through image handles.** The moon is a picture per phase in
`assets/`, asked for once and cached:

```rust
fn moon_image(m: &Moon, hemi: Hemisphere) -> u64 {
    let frame = ((m.age / SYNODIC * ART_PHASES).round() as usize) % ART_PHASES as usize;
    let name = format!("moon-{}-{frame:02}.png", if hemi == Hemisphere::North { 'n' } else { 's' });
    ART.with(|art| *art.borrow_mut().entry(name).or_insert_with_key(|name| broker::asset_image(name).unwrap_or(0)))
}
```

**Groups of rows, values at the trailing edge.** One helper builds a
settings-list row; a `group` draws hairlines between rows:

```rust
fn line(t: &mut Tree, lead: Option<u32>, label: &str, value: &str, detail: &str) -> u32 { /* label, spacer, value, muted detail */ }

let full = line(t, Some(full_art), &host::translate("Full moon"), &date.short(), &when(days));
t.group(&[full, new, age, side])
```

**State in one place.** Everything the views remember lives in one small
`State` in a `thread_local!` `RefCell` (numbers and two short strings,
nothing that grows), and events update it:

```rust
("ahead", Value::Number(v)) => with(|s| s.ahead = v.round().clamp(-LOOK_DAYS, LOOK_DAYS) as i32),
("upcoming", Value::Range((first, _))) => with(|s| s.list_start = first.min(UPCOMING)),
("date", Value::Submit(text)) => with(|s| s.found = Date::parse(&text).map(|d| d.days)),
```

**A virtual list that pages.** The list declares 200 rows but sends only
the 24 around what's on screen; scrolling elsewhere sends a `range` event
and the plugin answers with those rows on the next render.

**Services through the broker.** "Remind me" submits a request and shows
what happened when the reply arrives; until notifications are granted in
Studio, it says so instead:

```rust
match broker::submit(&broker::Request { capability: "notifications.send".into(), operation: "send".into(), payload }) {
    Ok(id) => with(|s| s.reminder = Some(id)),
    Err(why) => with(|s| s.status = denied(&why)),
}
```

**Settings arrive as JSON.** A choice is a quoted string, a switch is
`true` / `false`:

```rust
fn hemisphere() -> Hemisphere {
    match host::setting("hemisphere").as_deref() {
        Some("\"south\"") => Hemisphere::South,
        _ => Hemisphere::North,
    }
}
```

**Remembered across restarts.** The chosen view goes to private storage
and `init` reads it back:

```rust
let _ = storage::set(MODE_KEY, &key);
```

**Translation.** Labels, hints and option labels in views are translated by
the host from `locales/`. Composed strings go through `host::translate`
with a placeholder:

```rust
host::translate("In {days} days").replace("{days}", &n.to_string())
```

**One render for every surface.** `render` matches on `context.surface`:
the bar item, the panel, the compact sidebar card, the desktop widget (with
the person's digits) and the Studio tab. `refresh_ms()` returns `60_000`:
the moon changes slowly.

## Settings, commands and permissions

- **Settings:** declare them in `plugin.toml` with `[[settings]]` and
  Studio shows them, with native controls, in your plugin's **settings
  modal** (its product page → Settings, or
  `mandara studio plugins --plugin <id> --settings`). Edits apply live.
  The moon-phase example declares:

  ```toml
  [[settings]]
  key = "hemisphere"            # lowercase letters, digits, - and _
  type = "choice"               # bool | number | text | choice
  label = "Hemisphere"          # translated through locales/<code>.toml
  help = "Where you watch from: it decides which side of the moon is lit"
  default = "north"
  choices = [{ value = "north", label = "Northern" }, { value = "south", label = "Southern" }]

  [[settings]]
  key = "show_percent"
  type = "bool"
  label = "Illumination in the bar"
  help = "Show the lit percentage next to the moon icon"
  default = true
  ```

  A number with both `min` and `max` becomes a slider:

  ```toml
  [[settings]]
  key = "refresh"
  type = "number"
  label = "Refresh every"
  default = 15
  min = 5                       # min + max → a slider; otherwise a number field
  max = 60
  step = 5
  unit = " min"
  ```

  | Field | Applies to | Meaning |
  |---|---|---|
  | `key` | all | Required, at most 64 characters. The name you read with `host::setting`. |
  | `type` | all | `bool` (switch, the default), `number`, `text` or `choice`. |
  | `label`, `help` | all | Shown in Studio and translated through your catalog; the key is used when `label` is empty. |
  | `default` | all | Used until the user changes it; must match `type` (for `choice`, one of the values). Without one: `false`, `min` (or 0), `""`, or the first choice. |
  | `min`, `max`, `step`, `unit` | `number` | Slider range (both `min` and `max`), snapping step and suffix. |
  | `choices` | `choice` | Plain strings (`["north", "south"]`) or `{ value, label }` tables. |

  Invalid declarations (bad key, a choice without choices, a default of the
  wrong type, `min` ≥ `max`, a step that isn't positive, a duplicate key)
  are skipped with a warning in the log and in Develop → Validate. Values
  are stored in `~/.config/mandara/config.toml`:

  ```toml
  [plugins.settings.moon-phase]
  hemisphere = "south"
  ```

  Read them with `host::setting("hemisphere")`, which returns the JSON text
  `"south"` (the declared default when the user hasn't chosen yet). A change
  in Studio reaches your plugin before its next render.
- **Commands:** with `permissions = ["commands"]`, `host::command("media play-pause")`
  runs one of Mandara's interface commands, the same as `mandara msg …`.
  Only interface actions are allowed, because commands run outside the
  WebAssembly sandbox: `panel`, `sidebar`, `sidebar tab open`, `launcher`,
  `launcher search`, `switcher`, `menu`, `osd`, `osd show`, `media next` /
  `previous` / `play-pause` / `seek`, `audio volume up` / `down` / `set`,
  `audio mute`, `audio mic mute`, `notifications send`, `notifications dnd`,
  `pomodoro`, `weather refresh`, `calendar refresh`, `theme mode`,
  `workspace view` / `toggle` / `cycle-layout`, `todo add`, `todo done`,
  `notes add`, `notes append`, `clock now`, `info` and `ping`. Anything that
  starts programs or changes settings, startup apps, compositor config,
  plugins, power or the network is refused (and logged). Commands run
  after your call returns, their output doesn't come back to your plugin,
  and a failure is logged.
  At most 16 commands can be queued per call, and without the permission
  `host::command` returns an error.
  Users see the permission, with what it allows, on your plugin's product
  page in Studio.
- **Capabilities:** plugins reach Mandara's services through
  [capabilities](#capabilities) the person grants and can revoke.
- **No other access:** there is no filesystem, network, environment or
  subprocess access (WASI is linked but empty). Each call has a 100 ms time budget (1 s for `init`). A
  call that runs past it, or traps, stops the plugin: its surfaces show
  *plugin stopped* until it is reloaded (a rebuild or any change to its
  files, or a shell restart). Components are compiled to native code once
  and cached in `~/.cache/mandara/plugins/`. Loading is lazy: a plugin is
  instantiated the first time one of its surfaces is shown.

## Localization

Write your plugin in English. Ship translations as
`locales/<code>.toml` files containing `"English" = "Translation"` pairs:

```toml
# locales/ar.toml
"Full moon" = "بدر"
"{percent}% illuminated" = "مضاء بنسبة {percent}%"
"In {days} days" = "بعد {days} أيام"
```

- **Labels:** every `text` and `button` label in your views is translated
  automatically.
- **Composed strings:** call `host::translate` with a placeholder, then
  substitute the value:

  ```rust
  host::translate("{percent}% illuminated").replace("{percent}", &format!("{:.0}", m.illumination() * 100.0))
  ```

- **Settings:** `label`, `help` and choice labels go through the same
  catalog.
- **Name and description:** translate these in `plugin.toml` under
  `[i18n.<code>]`.
- **Fallback:** anything without a translation stays English, which is the
  fallback for every language.
- **RTL:** when `host::locale() == "ar"` the interface is right-to-left.

Mandara itself is translated into English, العربية, Español, Français,
Deutsch, Türkçe, Русский, हिन्दी, 简体中文 and 日本語. Each plugin decides which
of these it supports.

## Where plugins live

| Folder | Origin | Default |
|---|---|---|
| `~/.local/share/mandara/plugins-dev/` | your own, in development | enabled |
| `~/.local/share/mandara/plugins/` | installed (marketplace or by hand) | opt-in (a marketplace install switches it on) |
| `$XDG_DATA_DIRS/mandara/plugins/` (e.g. `/usr/share/mandara/plugins/`) | distribution packages | opt-in |

Mandara's built-in plugins are composable: a calm default set is on (the bar
essentials, quick settings, media, weather, wallpaper, screenshot and
clipboard) and the rest ship opt-in (`PluginManifest::opt_in`): the dock,
mini stats, screen time, prayer times, the wallpaper generator, Wallhaven,
cursor themes, Boot look, containers, services, drives, updates, the process hunter,
the authenticator, soundscapes, world clock, network speed, the color
picker, Pomodoro, notes, to-do, privacy, the app installer and the games. A
config written before a default changed keeps what it had on: `[plugins]
defaults_version` records the defaults a config was written for, and
`mandara_config::upgrade` writes the plugins an older config had on into
`enabled`. An opt-in plugin's state can be read without the registry with
`PluginsConfig::opted_in(id)` (the compositor emitters use it for
`cursors`).
First-party plugins without a bar item work the same way, for example the
**App installer** (`app-installer`): it installs apps dropped on the dock or
Studio (AppImage, Flatpak, portable archives, native packages through the
system package manager), with its settings in its Studio modal and the
`apps install` / `apps jobs` commands; other surfaces call its Rust API
(`mandara_ui::plugins::app_installer::{accepts, install, queue}`). The
**Wallpaper generator** (`wallpaper-generator`) is another: procedural
wallpapers and AV1 loops from `mandara-wallgen`, designed in Studio →
Wallpaper, with a Generate button in the wallpaper picker, an opt-in
schedule and the `wallgen …` commands; other surfaces call
`mandara_ui::plugins::wallpaper_generator::{generate, generate_from_picker, wallgen}`.

Any plugin can be switched off (`plugins disable <id>`), which stops its bar
item, sidebar card, launcher entries, commands (they answer that the plugin
is off) and background work. A built-in can also be removed
(`plugins remove <id>`): off, out of the bar and sidebar layouts, and listed
under *Removed Mandara plugins* in Studio until `plugins restore <id>` puts
it back where it was. The launcher, the session menu and the main menu are
core and refuse both. Config: `[plugins] enabled`, `disabled`, `removed`
(+ `removed_places`).

If the same id exists in several folders, the first one in this table wins.
An id that clashes with a built-in plugin is skipped with a warning.
Changes are picked up about half a second after the last write, by the
shell and by an open Studio window alike, with no restart.

To see why a plugin doesn't show up, open **Studio → Plugins → Develop →
Validate** (`mandara studio plugins --tab develop --scroll validate`). It
shows each folder Mandara found and its status: running, off, failed to load
(with the error), stopped after a trap, invalid manifest, component missing,
shadowed by another folder, or clashing with a built-in. **Test load** runs
the plugin once in Studio's own sandbox.

Useful commands:

```bash
mandara msg plugins list             # every plugin: origin, enabled, removed / essential, runtime (running / failed / disabled + error, or not-loaded)
mandara msg plugins reload           # rescan now: adds, reloads changed and drops deleted plugins (normally automatic)
mandara msg plugins enable my-plugin # disable <id> turns it off again
mandara msg panel open my-plugin     # open its panel
```

## Publishing to the marketplace

The marketplace is free and runs on GitHub. There is no account to create
and no review queue.

1. **Make a public repository**, for example `you/mandara-moon-phase`, with
   the plugin's source (including its `wit/` folder).
2. **Add the topic** `mandara-plugin` (repository → About → ⚙ → Topics).
3. **Package a release.** Attach an asset named `<id>.mandara.tar.gz`
   containing your plugin folder:

   ```bash
   cargo build --release --target wasm32-wasip2
   mkdir -p dist/moon-phase
   cp plugin.toml dist/moon-phase/
   cp target/wasm32-wasip2/release/moon_phase.wasm dist/moon-phase/plugin.wasm
   cp -r locales assets icon.png cover.png dist/moon-phase/ 2>/dev/null || true
   tar -czf moon-phase.mandara.tar.gz -C dist moon-phase
   gh release create v0.1.0 moon-phase.mandara.tar.gz --title "v0.1.0" --notes "First release"
   ```

4. **That's it.** If the store policy permits it, your plugin shows up in **Studio → Plugins → Community**
   (and in Discover's *New & updated* and *Community picks* shelves),
   ranked by stars. Users can install, update or remove it with one click.
   Installing switches it on (it's added to `plugins.enabled`) and it loads
   live, without restarting the shell.

The topic discovers plugins, and the store's moderation policy filters the
results. Forks and archived repositories are included (archived ones carry
a badge). A repository without a usable release is
still listed; installing it says *No release yet* (or *No plugin file yet*
when releases exist but none has the archive) and offers *Check again*.

- **Which release:** the latest release if it has the archive, otherwise
  the newest published release that does, pre-releases included. Drafts
  are never used.
- **Which file:** any asset ending in `.mandara.tar.gz` (any case). If a
  release has several, the one named after the repository wins
  (`mandara-moon-phase` or `moon-phase`). The plugin id always comes from
  `plugin.toml`, not from the file name.
- **Archive layout:** `plugin.toml` at the root of the archive or inside
  one top-level folder.

Archives are checked when installed. Absolute paths and paths that escape
the plugin folder are rejected, links and device files are skipped,
archives are limited to 64 MB, and the id must be valid. The new version is
staged and swapped into `~/.local/share/mandara/plugins/<id>/` in one
rename. Releases are fetched over HTTPS from GitHub's API.

Studio finds plugins with one anonymous search of the topic (up to 100
plugins per request, 300 at most) and never asks GitHub about a single
plugin until someone installs it. The list is kept for six hours, *Check
now* reads it again, and searching looks through it on your computer: only
when there are more than 300 plugins does a search go to GitHub. Cards show
the repository's own description and its name written out
(`mandara-moon-phase` is *Moon phase*), so both are worth choosing well.
When GitHub's limit is hit, the last list stays; without one, Studio says
how many seconds to wait. Offline mode (Studio → Privacy) blocks the marketplace
entirely.

To test your release flow without publishing, point Mandara at a mirror
or mock of the API with `MANDARA_MARKETPLACE_API` (default
`https://api.github.com`), for example
`MANDARA_MARKETPLACE_API=http://127.0.0.1:8080 mandara studio plugins --tab community`.
It needs `/search/repositories`, `/repos/<owner>/<repo>`,
`/repos/<owner>/<repo>/releases/latest` and `/repos/<owner>/<repo>/releases`.
The API override keeps the central moderation policy active. Local test
fixtures supply an explicit `PolicySource`; the integration tests in
`crates/mandara-plugins/tests/marketplace.rs` and
`crates/mandara-services/tests/self_update.rs` do this without reaching GitHub.

### Store moderation

Community listings follow [`policy.toml` in mandara-store-policy](https://github.com/theHamdiz/mandara-store-policy).
It is runtime data: changing a rule needs no Mandara build or release and
does not trigger Mandara's CI. An empty file allows every repository.

The optional `version` is `1`. Each `[[publishers]]` entry selects an
account with a positive `github_id`, a `login`, or both. Each `[[plugins]]`
entry selects a repository with a positive `repository_id`, an
`owner/repo` string in `repository`, or both. Names are case-insensitive.
When supplied, numeric IDs take precedence over readable names, so rules
follow renames without affecting someone who later takes the old name.
GitHub metadata must include the IDs needed by numeric rules.

Every entry accepts an optional `reason` and two booleans: `hide` and
`deny_install`, both defaulting to `true`. `deny_install` covers updates
as well as first installs. Set `deny_install = false` to hide a listing
while allowing direct installs, or `hide = false` to leave a blocked
plugin visible. Matching account and repository restrictions combine.
Unknown fields, unsupported versions and invalid selectors reject the
whole policy update.

Mandara checks the policy when community results are requested and before
an install or update, including direct repository installs and cached
update plans. It reuses a validated answer for up to a minute, then checks
with an ETag; there is no background polling. Cached search results are
filtered again with the checked policy. A failed refresh keeps the last
valid rules. After 24 hours without successful validation, installs and
updates pause until verification succeeds; browsing still applies the
known rules. If another Mandara process keeps the refresh lock past its
timeout, the same cache limits apply: reading the last valid rules does not
renew their age or start a competing refresh. If no valid policy has ever
loaded, community browsing,
installs and updates pause with a retry message. Offline mode sends no
requests.

Moderation never disables or removes installed plugins, changes enabled
settings, or affects built-in plugins and local development folders.
Unlike a release's compliance warning, a store block cannot be bypassed
with **Install anyway**.

### Before you publish: compliance check

Every release is checked on the user's machine before it installs or
updates, in the real sandbox with the normal time budgets (it takes well
under a second). Run the same check on your folder first:

```bash
mandara msg plugins vet ./dist/moon-phase   # {"ok":true}, or {"ok":false,"class":…,"reason":…}
```

A release that fails is classed as one of three:

- **Broken:** `plugin.toml` doesn't parse or has problems, `plugin.wasm`
  is missing, isn't a `wasm32-wasip2` component or doesn't compile or
  start, or `init` or a render traps or runs past its time budget.
- **Malicious:** its id or name is a built-in plugin's, it imports
  interfaces beyond the plugin world and the empty WASI the host links, or
  it queues commands while loading or rendering, before any user event.
- **Placeholder:** it's the unchanged template (`my-plugin`) or one of the
  examples republished as it is, or its bar item, panel and sidebar card
  all show nothing.

A failing release doesn't install. Studio flags that version with the
reason ("This version (v1.2) isn't recommended: …") and offers *Install
anyway* (with a second confirmation for a malicious one); an update that
fails isn't applied and the installed version keeps running. The flag
belongs to that release only: your next release is checked afresh, and
when it passes the warning disappears.

### Automating releases (GitHub Actions)

<!-- {% raw %} -->
```yaml
# .github/workflows/release.yml
on: { push: { tags: ["v*"] } }
jobs:
  release:
    runs-on: ubuntu-latest
    permissions: { contents: write }
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with: { targets: wasm32-wasip2 }
      - run: cargo build --release --target wasm32-wasip2
      - run: |
          ID=$(grep '^id' plugin.toml | cut -d'"' -f2)
          mkdir -p dist/$ID && cp plugin.toml dist/$ID/
          cp target/wasm32-wasip2/release/*.wasm dist/$ID/plugin.wasm
          cp -r locales assets icon.png cover.png dist/$ID/ 2>/dev/null || true
          tar -czf $ID.mandara.tar.gz -C dist $ID
      # Optional: delta updates. Users on the previous version download a
      # small patch for plugin.wasm instead of the whole archive (Mandara
      # falls back to the archive whenever the patch can't be used).
      - name: Patch from the previous release
        env: { GH_TOKEN: "${{ github.token }}" }
        run: |
          cargo install --locked --git https://github.com/theHamdiz/mandara mandara-delta
          ID=$(grep '^id' plugin.toml | cut -d'"' -f2)
          PREV=$(gh release list --exclude-drafts --json tagName --jq '.[].tagName' | grep -vxF "$GITHUB_REF_NAME" | head -n 1 || true)
          mkdir -p previous
          [ -n "$PREV" ] && gh release download "$PREV" --pattern "$ID.mandara.tar.gz" --dir previous || true
          mandara-delta plugin --new $ID.mandara.tar.gz $( [ -f previous/$ID.mandara.tar.gz ] && echo --old previous/$ID.mandara.tar.gz ) --out delta
          (cd delta && sha256sum * ../$ID.mandara.tar.gz | sed 's#\.\./##' > SHA256SUMS)
      - uses: softprops/action-gh-release@v2
        with:
          files: |
            *.mandara.tar.gz
            delta/*
```
<!-- {% endraw %} -->

The delta step writes `update.json` (the archive's and `plugin.wasm`'s
SHA-256s, plus the patch from the previous release), the patch
`<id>-<old>-to-<new>.patch.zst`, a small `<id>-<new>.meta.tar.gz` (every
file but `plugin.wasm`, so the manifest, icons and locales stay current)
and `SHA256SUMS`. `version` in `plugin.toml` names the versions. Releases
without these still update: Mandara downloads the archive (checked against
`SHA256SUMS` when present; a `SHA256SUMS` that doesn't list the archive is
refused). To try it locally, run `mandara-delta plugin
--new new.mandara.tar.gz --old old.mandara.tar.gz --out delta` (or `cargo
xtask plugin-delta` in Mandara's repository).

### Updates

Mandara checks installed marketplace plugins with its own update check:
Studio → Plugins → **Updates**, the *N plugin updates · Update all* banner
on Installed and the About update card (**Include marketplace plugins**),
or the command line:

```bash
mandara update plugins                       # installed marketplace plugins with a newer release
mandara update plugins apply [ID] [--full] [--dry-run]
mandara update plugins rollback ID           # put the previous version back
```

It compares the release tag with the installed one (semver when both are),
updates by patch first and the archive as the fallback, swaps the folder
atomically and keeps the previous one. The shell hot-reloads the plugin and
its enabled state is kept.

## Design and quality standard

Every plugin, by a person or an AI coding agent, is held to the same bar as
the built-in ones: it should look designed, feel native, and cost next to
nothing. **If you are an AI agent, everything in this section is a
requirement, not a suggestion.** Don't report a plugin as done until each
pass below has run and found nothing left to fix.

### Design: tasteful and creative, never a template

- **Start from the glance.** Decide what someone needs in one second and
  make that the hero: one large value or icon, then supporting details in
  `muted` text. Build the hierarchy from size, weight and tone, not from
  more colours or more boxes.
- **Be creative inside the native vocabulary.** Grouped sections, grids,
  charts, images, meters, sliders and segmented controls go a long way: a
  meter as a progress arc of the day, a small chart as the story of the
  week, a grid of images as the hero (see [Designing views](#designing-views)).
  A card holding a title and three plain text lines is a placeholder, not a
  design (and `plugins vet` refuses placeholders).
- **One job per surface.** The bar item is compact: an icon and at most a
  short value. The panel holds the details and actions. The sidebar card is
  a summary. The desktop widget is readable from across the room. A Studio
  tab holds settings and browsing, laid out like Studio's own pages.
- **Tones, never colours.** Mandara themes every node for each palette,
  light and dark, from the wallpaper. Use `accent` for the one thing that
  matters most, `error` / `warning` / `success` only for real states.
- **A spacing scale.** Pick a few named gaps and sizes (for example 4, 8,
  12 and 16 px; 13, 16 and 28 px text) and use only those. Keep icon sizes
  consistent within a row, and give numbers a fixed width so values don't
  jitter.
- **Every state is designed.** Loading, empty, error and "nothing today"
  each get a deliberate view with a short sentence, never a blank card.
- **Real data only.** Never show made-up values as real.
- **Words.** Short labels in sentence case. Translations run longer
  (German) and right to left (Arabic, Persian and Urdu); Mandara mirrors
  rows for them, so check that nothing clips or reads in the wrong order.
- **Icons mean what they say.** Sparkles are only for AI features; pick the
  icon that names the thing.

### Polish: several passes, pixel by pixel

Rebuild and look again after every pass. Inspect real screenshots of the
bar item, the panel, the sidebar card and any desktop widget; reading the
code is not looking. In a Mandara checkout, the demo sandbox gives you a
private desktop for this:

```bash
cargo xtask sandbox up
mkdir -p target/sandbox/home/data/mandara/plugins-dev/my-plugin
# copy plugin.toml, locales/, icons and plugin.wasm there (it hot-reloads)
cargo xtask sandbox msg plugins enable my-plugin
cargo xtask sandbox msg panel open my-plugin
cargo xtask sandbox shot my-plugin-panel.png
cargo xtask sandbox msg theme mode light                     # then dark
```

1. **Structure.** Does the tree follow the hierarchy you chose? Remove every
   node that adds nothing, and flatten wrappers that only add depth.
2. **Visual.** Light and dark, two or three wallpapers, English and Arabic.
   Is the hero obvious? Does it look like it belongs next to the built-in
   media, calendar and weather plugins?
3. **Pixel.** Zoom in. Equal gaps, aligned edges and baselines, text and
   icons centred on the same line, nothing truncated or wrapping onto a
   lonely word, no uneven padding.
4. **Resources.** The checks in the next section, measured, not assumed.
5. **Code.** The Rust rules below, Clippy, then `mandara msg plugins vet
   <dir>`.

If a pass changes anything, run every pass again.

### Resources: extremely light

- **Memory only grows.** A WebAssembly plugin's linear memory never shrinks:
  whatever you allocate at the peak stays reserved for as long as the
  plugin runs. Keep peaks small. Stream instead of buffering, reuse one
  scratch buffer, and give every collection a fixed upper bound (a ring of
  the last *n* readings, not an ever-growing list).
  64 MiB is the most one plugin may have, all its memories together; asking
  for more traps.
- **Render cheaply.** `render` runs for every surface each time it is
  drawn. Compute when state changes (in `on-event`, or when the time moves past a
  boundary), keep the result, and only rebuild the small view tree from it.
  Don't format, parse or sort the same data on every call.
- **Refresh rarely.** Use `refresh-ms` `0` if only clicks change the view,
  and otherwise the longest interval that still looks right. A clock showing
  minutes doesn't need a 250 ms refresh.
- **Small trees.** Fewer nodes render faster and use less memory on both
  sides. Never send hidden or off-screen content.
- **Small binaries.** Few dependencies with `default-features = false`, no
  heavyweight crates for simple jobs (a hand-written parser beats a regex
  engine for one format), and the release profile from the example
  (`opt-level = "s"`, `lto = true`, `strip = true`). Check the size of
  `plugin.wasm` after each change and keep it as small as you can.

### Rust: no anti-patterns

- **Never panic.** A panic traps and switches your plugin off. No `unwrap`,
  `expect`, unchecked indexing or `panic!` on any path real input can
  reach; handle the error and show the designed error state.
- **Borrow, don't copy.** Pass `&str` and slices. No `.clone()` just to
  satisfy the borrow checker, no `collect()` only to count, search or
  iterate once, no `to_string()` on values you only compare.
- **Allocate once.** `Vec::with_capacity` when the size is known; `write!`
  into one reused `String` instead of chains of `format!` in hot paths.
- **Simple state.** Plugin state is shared by the bar item, the panel and
  the card: keep it in a `thread_local!` or `static` with `Cell`, `RefCell`
  or atomics. No `static mut`, no `unsafe` you can't justify in a comment,
  no webs of `Rc<RefCell<…>>`.
- **Types that say what they mean.** Enums instead of strings and flags,
  named constants instead of magic numbers, small focused functions.
- **Clean tools.** `cargo fmt`, and `cargo clippy --release --target
  wasm32-wasip2 -- -D warnings` prints nothing. Read what
  `clippy::pedantic` suggests and fix what applies.

### The basics

- **Be native.** Use tones, not hard-coded colors, so your plugin fits
  every palette.
- **Name your numbers.** Keep sizes and gaps in named constants, as the
  example does, so the layout is easy to tune.
- **Be clear.** Use short labels, and give sentences one placeholder per
  value.
- **Translate.** Ship at least the languages you can review; English is the
  fallback.
- **Ask for little.** Request `commands` only if the plugin really runs
  Mandara commands; users see every permission before they install.
