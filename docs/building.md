# Building from source

```bash
cargo build --release -p mandara-app      # → target/release/mandara
cargo test --workspace
cargo xtask build                         # release build + fingerprint, hashes and line count
```

**Contributing**, by hand or with a coding agent: [AGENTS.md](../AGENTS.md)
covers the repository map, the checks to run, the hard rules (all-Rust,
every string translated, no magic numbers, non-destructive dotfiles), the
design principles and how to add a plugin, setting, command or compositor
feature. [docs/development.md](development.md) has the demo sandbox.

Or let cargo fetch and build it, then install the result like a release
(packages, compositor, login screen):

```bash
cargo install --locked --git https://github.com/theHamdiz/mandara mandara-app
mandara install
```

`cargo xtask build` is the full build recipe. It fingerprints every build
input (SHA-256 over the sources, lock file, toolchain, target, profile and
features; no git or timestamps involved), builds the release binary with
that fingerprint embedded (`mandara --version` shows it), hashes the
binary, counts the lines of code, writes a build manifest next to it and
refreshes the [build fingerprint](#build-fingerprint) table below.

The Nix flake uses the official stable Rust binary toolchain, pinned through
`rust-overlay` in `flake.lock`. This keeps Rust's CPU intrinsics and LLVM
matched. `nix build .#checks.x86_64-linux.rust-intrinsics` checks the AVX-512
VNNI compiler path without requiring that instruction set on the builder.

The source build requires **Rust 1.97 or newer**, matching the WebAssembly
runtime’s minimum version. The installer updates an older rustup toolchain
before attempting a source build.

## Dependency updates

The committed lockfiles cover the shell and the standalone delta tool.
Use `--locked` for reproducible builds. When updating the OCR geometry
dependency, run `cargo test -p mandara-services --test ocr_geometry`: it
checks pixel padding, text orientation and detected region bounds without
downloading inference models. Keep the geometry adapter's constant-black
border and its parallel row processing.

Keep Git installed when building from a checkout. Cargo uses the Git client
to fetch pinned GitHub dependencies, including the first build on Nix runners.

## Processor code

The AV1 decoder and encoder carry hand-written code for AVX2, AVX-512 (assembled
by [nasm](https://nasm.us), needed to build on x86-64) and NEON, and pick what
the processor has while running. So every build is fast at video, also the plain
x86-64 one. Measured on a Ryzen 9 9950X with a 1080p clip, against the same
build without that code: decoding took 58 ms instead of 319 ms, encoding 2.1 s
instead of 10.7 s. `cargo test -p mandara-media --test processor_code`,
with and without `--features asm`, checks that both decode to the same pictures.

The rest of Mandara gets faster with the x86-64-v3 build
(`RUSTFLAGS="-C target-cpu=x86-64-v3"`): shrinking a 4K picture took 48% less
time, reading a wallpaper's colours 20%, writing WebP 17%. A build for AVX-512
(`x86-64-v4`) gained at most a few percent more, so none is released.

## Build options: memory allocator

Mandara uses the system's malloc. The default feature `alloc-system-tuned` of
`mandara-app` tunes glibc's: at most 2 arenas, a fixed mmap threshold, and a
trim after large caches are released. `--no-default-features` builds with glibc
malloc untouched, for comparison:

```bash
cargo build --release -p mandara-app --no-default-features
```

The startup log names the allocator (`config: … (allocator: …)`). The
measurements behind the default, against mimalloc and jemalloc, are in
[docs/releasing.md](releasing.md#memory-allocator).

The workspace contains these crates:

| Crate | Role |
|---|---|
| `mandara-app` | binary, CLI, IPC, supervisor, setup |
| `mandara-core` | layer-shell surfaces, input masking, springs, OKLCH |
| `mandara-config` | reactive config store, compositor emitters |
| `mandara-theme` | HCT + OKLCH engine, presets, app theme templates |
| `mandara-compositor` | MangoWM, Niri, Hyprland, Umbriel, Sway, River, KWin, Aqueous, labwc, COSMIC, DriftWM, Jay, Pinnacle, scroll, dwl and Zoolander drivers |
| `mandara-services` | D-Bus services, audio, spectrum, OCR, screenshots, recording, Wallhaven, marketplace |
| `mandara-plugins` | plugin registry, commands, WebAssembly host |
| `mandara-i18n` | localization |
| `mandara-version` | build identity: per-component versions and content hashes |
| `xtask` | dev and release tooling: `cargo xtask status / bump / verify / dist`, `resource-check`, the demo `sandbox` ([development.md](development.md)) |
| `mandara-ui` | the shell's views and built-in plugins |
| `mandara-studio` | Mandara Studio |

`vendor/gpui_wgpu` is GPUI's wgpu renderer with Mandara's video-memory
patches, applied through `[patch]` in the workspace manifest; its
`MANDARA-PATCHES.md` lists each change and its measurements. `vendor/gpui`
is GPUI itself with rounded content masks, so a rounded card that hides its
overflow clips covers and art to its corners, and hover styles that follow
the pointer on every element, with or without an id
([`MANDARA-PATCHES.md`](../vendor/gpui/MANDARA-PATCHES.md)).
`vendor/pure-onnx-ocr` is the OCR engine with upstream's sources and a
manifest that no longer turns on every codec of the `image` crate
([`MANDARA-PATCHES.md`](../vendor/pure-onnx-ocr/MANDARA-PATCHES.md)).

`vendor/gpui_linux` is GPUI's Linux platform with touchscreen input: its
Wayland client takes the seat's touch device, so a tap on the bar, a panel
or Studio clicks like the left mouse button, a swipe scrolls, and a finger
on a slider drags it. Where nothing can scroll, a finger may move up to 20 px
and still tap
([`MANDARA-PATCHES.md`](../vendor/gpui_linux/MANDARA-PATCHES.md)).

`vendor/xkbcommon` keeps GPUI’s keyboard API while loading the system
library only when keyboard input is used. This lets `mandara install`
start before the runtime packages have been installed
([`MANDARA-PATCHES.md`](../vendor/xkbcommon/MANDARA-PATCHES.md)).

## Build fingerprint

The last `cargo xtask build`: source fingerprint, toolchain, binary hashes and
lines of code ([`docs/releasing.md`](releasing.md#build-fingerprint)).

<!-- build-info:start -->
<!-- Generated by `cargo xtask build`; edits here are overwritten. -->
| Build | |
|---|---|
| Version | `0.64.1-dev` |
| Source fingerprint | `200cee25fe3c` |
| Toolchain | `rustc 1.101.0 (4fe83d837 2026-12-22)`, LLVM 23.1.8 |
| Target · profile | `x86_64-unknown-linux-gnu` · `release` |
| Features | `alloc-system-tuned` (default) |
| `mandara` SHA-256 | `3f18df0a0fcd7a47…` |
| `mandara-agent` SHA-256 | `7a38313375bf001a…` |
| `mandara-wallgen` SHA-256 | `2df202e5da876ef4…` |
| `mandara-boot-look` SHA-256 | `552e9ed3e7e38743…` |
| Rust | 630,313 code · 84,846 comments · 48,604 blank · 21 crates · 1,630 files |
| Vendored Rust | 105,212 code · 18,273 comments · 12,944 blank · 157 files |
| Plugin examples | 1,063 code · 158 comments · 129 blank · 5 files |
| Locales · WIT | 246,621 lines in 40 catalogs · 182 lines in 1 WIT file |
| Built | 2026-12-26 04:23:05 UTC |

<details><summary>Full hashes and lines per crate</summary>

```text
source fingerprint  200cee25fe3c10bf80213388bc601fd33e63ce93084d0edf1795aae6dbe36278
mandara             3f18df0a0fcd7a475795e72bb740db520a65530e9a384a9a4ce7bb087351c9ae
mandara-agent       7a38313375bf001a4f48ad7e4d4d8a0eb7b5b39c4b6263f17d807c8996e6e1fb
mandara-wallgen     2df202e5da876ef400ae4bb72e80572eaaa4496f828e857603443b9eb1536fec
mandara-boot-look   552e9ed3e7e3874314556831f65123a6a4c2be3137fe3caaeff83320be0ebeee
```

| Crate | Files | Code | Comments | Blank |
|---|---:|---:|---:|---:|
| `mandara-agent` | 10 | 2,454 | 203 | 222 |
| `mandara-app` | 24 | 6,893 | 991 | 484 |
| `mandara-av1` | 1 | 474 | 65 | 39 |
| `mandara-boot-look` | 16 | 4,757 | 767 | 390 |
| `mandara-compositor` | 52 | 15,155 | 1,943 | 1,526 |
| `mandara-config` | 148 | 64,591 | 9,165 | 4,457 |
| `mandara-core` | 26 | 7,285 | 1,470 | 789 |
| `mandara-greeter` | 33 | 15,639 | 2,835 | 1,250 |
| `mandara-i18n` | 6 | 1,687 | 420 | 187 |
| `mandara-install` | 19 | 8,935 | 1,925 | 712 |
| `mandara-media` | 13 | 4,684 | 537 | 351 |
| `mandara-plugins` | 20 | 6,465 | 1,306 | 728 |
| `mandara-services` | 421 | 131,348 | 18,327 | 12,290 |
| `mandara-studio` | 157 | 86,331 | 8,056 | 4,445 |
| `mandara-theme` | 37 | 9,077 | 823 | 672 |
| `mandara-ui` | 560 | 244,744 | 32,662 | 18,334 |
| `mandara-version` | 6 | 1,495 | 417 | 182 |
| `mandara-wallgen` | 30 | 4,449 | 1,180 | 364 |
| `mandara-wallgen-model` | 11 | 1,372 | 293 | 176 |
| `mandara-webp` | 1 | 648 | 85 | 49 |
| `xtask` | 39 | 11,830 | 1,376 | 957 |
| **Total** | **1,630** | **630,313** | **84,846** | **48,604** |

</details>
<!-- build-info:end -->

Script-only fallback fonts do not need Latin glyphs. The vendored renderer
loads their selected face directly; its Devanagari regression font is test-only
and licensed under the SIL Open Font License. Primary font validation remains
separate from fallback selection.
