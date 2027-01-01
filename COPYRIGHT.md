# Copyright

Mandara Shell
Copyright (C) 2026 Ahmad Hamdi (theHamdiz) and contributors

This program is free software: you can redistribute it and/or modify it
under the terms of the GNU General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option)
any later version.

This program is distributed in the hope that it will be useful, but WITHOUT
ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License
(LICENSE.md) for more details.

SPDX-License-Identifier: `GPL-3.0-or-later`

Third-party material keeps its own license: vendored code under `vendor/`
keeps the license stated in its directory, and fonts and models that
Mandara downloads on demand keep theirs (SIL Open Font License for Google
Fonts; Apache-2.0 for the PaddleOCR models and for Depth Anything V2 Small,
the wallpaper depth model, in its `onnx-community/depth-anything-v2-small`
ONNX export). The Kufic words on the main menu's tiles are glyph outlines
from Reem Kufi (SIL Open Font License 1.1, its text in
`crates/mandara-ui/assets/calligraphy/OFL.txt`). Ink Rush's comic display face is
Bangers by Vernon Adams (SIL Open Font License 1.1, its text in
`assets/fonts/bangers/OFL.txt`), downloaded on demand like the other Google
Fonts. The icons of the apps Mandara works with are their projects' own:
[skwir](https://github.com/skwir-org/skwir), the Files app (Apache-2.0, its text
in `assets/apps/skwir.LICENSE`), [Playhead](https://github.com/edinabazi/playhead),
the Music app (MIT, `assets/apps/playhead.LICENSE`), and
[con](https://github.com/nowledge-co/con-terminal), a terminal (MIT,
`assets/apps/con.LICENSE`). The Material 3 design language uses Google Sans Flex
(SIL Open Font License 1.1, its text in `crates/mandara-ui/assets/fonts/OFL.txt`)
and Material Symbols (Apache-2.0, `crates/mandara-ui/assets/symbols/LICENSE`),
and the geometry of some of its components is ported from
[gpui-m3](https://crates.io/crates/gpui-m3) (MIT,
`crates/mandara-ui/assets/licenses/gpui-m3.txt`).
Mandara's icon set is Colloid by Vince Liuice
(GPL-3.0, <https://github.com/vinceliuice/Colloid-icon-theme>), downloaded
unchanged from its release or taken from your distribution.

The full license text is in [LICENSE.md](LICENSE.md).

## Optional command models

The command agent downloads no models until requested. Arctic Embed XS and
Qwen3 0.6B retain their Apache-2.0 licenses. FunctionGemma retains Google's
[Gemma terms](https://ai.google.dev/gemma/terms). Quantized artifacts come from
their linked Hugging Face repositories; model weights are not included in
Mandara's binary or source distribution.

The bounded Gemma GGUF adapter in
`crates/mandara-agent/src/gemma.rs` (shipped in the `mandara-agent` companion) derives from Hugging Face
Candle 0.11.1 under Apache-2.0; the adjacent `gemma.LICENSE` preserves its license.
It shares quantized embeddings and rotary tables, bounds context, and corrects
chunked attention masks and the activation used by Gemma 3.
