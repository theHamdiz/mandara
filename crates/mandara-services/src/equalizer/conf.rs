//! The `pipewire -c` configuration of the equalizer: a `filter-chain`
//! module whose capture side is the equalizer sink and whose playback side
//! plays into the chosen device.
//!
//! The graph is a preamp followed by the ten bands in a row, each one of
//! PipeWire's builtin biquads (`bq_lowshelf`, `bq_peaking`,
//! `bq_highshelf`). The preamp is a `bq_highshelf` at 0 Hz, which PipeWire
//! (like the Web Audio code it comes from) turns into a plain gain; it is
//! also how PipeWire's own `param_eq` writes a preamp. A mono graph is run
//! once per channel by `filter-chain`.

use std::fmt::Write as _;

use mandara_config::equalizer::{BANDS_HZ, BAND_COUNT, Gains, band_filter};

/// The equalizer sink's node name (what becomes the default output).
pub const SINK_NAME: &str = "mandara_equalizer";
/// The playback stream's node name.
pub const OUTPUT_NAME: &str = "mandara_equalizer_output";
/// A property on both nodes, so the mixer can tell them from apps and
/// devices.
pub const MARKER: &str = "mandara.equalizer";
/// The preamp node.
pub const PREAMP_NODE: &str = "pre";

/// Name of band `i`'s node (`b1` … `b10`).
pub fn band_node(i: usize) -> String {
    format!("b{}", i + 1)
}

/// `s` as a quoted SPA-JSON string: quotes and backslashes escaped, control
/// characters dropped.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What one equalizer process runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph<'a> {
    pub gains: &'a Gains,
    pub preamp: f32,
    /// The output device's node name.
    pub target: &'a str,
    /// The sink's name as shown in mixers.
    pub description: &'a str,
}

/// The whole configuration file for `graph`.
pub fn generate(graph: &Graph<'_>) -> String {
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# Written by Mandara's equalizer for `pipewire -c`; rewritten at every start.");
    out.push_str("context.spa-libs = {\n    audio.convert.* = audioconvert/libspa-audioconvert\n    support.*       = support/libspa-support\n}\n");
    out.push_str("context.modules = [\n");
    out.push_str("    { name = libpipewire-module-rt args = { } flags = [ ifexists nofail ] }\n");
    out.push_str("    { name = libpipewire-module-protocol-native }\n");
    out.push_str("    { name = libpipewire-module-client-node }\n");
    out.push_str("    { name = libpipewire-module-adapter }\n");
    out.push_str("    { name = libpipewire-module-filter-chain\n        args = {\n");
    let description = quote(graph.description);
    let _ = writeln!(out, "            node.description = {description}");
    let _ = writeln!(out, "            media.name = {description}");
    out.push_str("            filter.graph = {\n                nodes = [\n");
    let _ = writeln!(out, "                    {{ type = builtin name = {PREAMP_NODE} label = bq_highshelf control = {{ \"Freq\" = 0.0 \"Q\" = 1.0 \"Gain\" = {:.1} }} }}", graph.preamp);
    for i in 0..BAND_COUNT {
        let f = band_filter(i);
        let _ = writeln!(out, "                    {{ type = builtin name = {} label = {} control = {{ \"Freq\" = {:.1} \"Q\" = {:.3} \"Gain\" = {:.1} }} }}", band_node(i), f.label(), BANDS_HZ[i], f.q(), graph.gains[i]);
    }
    out.push_str("                ]\n                links = [\n");
    let mut from = PREAMP_NODE.to_string();
    for i in 0..BAND_COUNT {
        let to = band_node(i);
        let _ = writeln!(out, "                    {{ output = \"{from}:Out\" input = \"{to}:In\" }}");
        from = to;
    }
    out.push_str("                ]\n");
    let _ = writeln!(out, "                inputs = [ \"{PREAMP_NODE}:In\" ]");
    let _ = writeln!(out, "                outputs = [ \"{from}:Out\" ]");
    out.push_str("            }\n");
    out.push_str("            audio.channels = 2\n            audio.position = [ FL FR ]\n");
    out.push_str("            capture.props = {\n");
    let _ = writeln!(out, "                node.name = {SINK_NAME}");
    out.push_str("                media.class = Audio/Sink\n");
    let _ = writeln!(out, "                {MARKER} = true");
    out.push_str("            }\n            playback.props = {\n");
    let _ = writeln!(out, "                node.name = {OUTPUT_NAME}");
    let _ = writeln!(out, "                target.object = {}", quote(graph.target));
    out.push_str("                node.passive = true\n                node.dont-fallback = true\n                stream.dont-remix = true\n");
    let _ = writeln!(out, "                {MARKER} = true");
    out.push_str("            }\n        }\n    }\n]\n");
    out
}

/// The `Props` value that sets every gain and the preamp of a running
/// equalizer (`pw-cli set-param <node> Props <value>`).
pub fn live_params(gains: &Gains, preamp: f32) -> String {
    let mut out = String::with_capacity(256);
    out.push_str("{ params = [ ");
    let _ = write!(out, "\"{PREAMP_NODE}:Gain\" {preamp:.1} ");
    for (i, g) in gains.iter().enumerate() {
        let _ = write!(out, "\"{}:Gain\" {g:.1} ", band_node(i));
    }
    out.push_str("] }");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::equalizer::{BUILTINS, auto_preamp};

    const TARGET: &str = "alsa_output.pci-0000_00_1f.3.analog-stereo";

    fn config_for(id: &str) -> String {
        let b = BUILTINS.iter().find(|b| b.id == id).unwrap();
        generate(&Graph { gains: &b.gains, preamp: auto_preamp(&b.gains), target: TARGET, description: "Mandara equalizer" })
    }

    /// The flat preset, whole: the shape every preset shares.
    #[test]
    fn golden_flat() {
        let expected = r#"# Written by Mandara's equalizer for `pipewire -c`; rewritten at every start.
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.*       = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-rt args = { } flags = [ ifexists nofail ] }
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-filter-chain
        args = {
            node.description = "Mandara equalizer"
            media.name = "Mandara equalizer"
            filter.graph = {
                nodes = [
                    { type = builtin name = pre label = bq_highshelf control = { "Freq" = 0.0 "Q" = 1.0 "Gain" = 0.0 } }
                    { type = builtin name = b1 label = bq_lowshelf control = { "Freq" = 31.0 "Q" = 0.707 "Gain" = 0.0 } }
                    { type = builtin name = b2 label = bq_peaking control = { "Freq" = 62.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b3 label = bq_peaking control = { "Freq" = 125.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b4 label = bq_peaking control = { "Freq" = 250.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b5 label = bq_peaking control = { "Freq" = 500.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b6 label = bq_peaking control = { "Freq" = 1000.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b7 label = bq_peaking control = { "Freq" = 2000.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b8 label = bq_peaking control = { "Freq" = 4000.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b9 label = bq_peaking control = { "Freq" = 8000.0 "Q" = 1.410 "Gain" = 0.0 } }
                    { type = builtin name = b10 label = bq_highshelf control = { "Freq" = 16000.0 "Q" = 0.707 "Gain" = 0.0 } }
                ]
                links = [
                    { output = "pre:Out" input = "b1:In" }
                    { output = "b1:Out" input = "b2:In" }
                    { output = "b2:Out" input = "b3:In" }
                    { output = "b3:Out" input = "b4:In" }
                    { output = "b4:Out" input = "b5:In" }
                    { output = "b5:Out" input = "b6:In" }
                    { output = "b6:Out" input = "b7:In" }
                    { output = "b7:Out" input = "b8:In" }
                    { output = "b8:Out" input = "b9:In" }
                    { output = "b9:Out" input = "b10:In" }
                ]
                inputs = [ "pre:In" ]
                outputs = [ "b10:Out" ]
            }
            audio.channels = 2
            audio.position = [ FL FR ]
            capture.props = {
                node.name = mandara_equalizer
                media.class = Audio/Sink
                mandara.equalizer = true
            }
            playback.props = {
                node.name = mandara_equalizer_output
                target.object = "alsa_output.pci-0000_00_1f.3.analog-stereo"
                node.passive = true
                node.dont-fallback = true
                stream.dont-remix = true
                mandara.equalizer = true
            }
        }
    }
]
"#;
        assert_eq!(config_for("flat"), expected);
    }

    /// Every other built-in differs from Flat only in its gain lines; each
    /// one is pinned here (preamp first, then bands 1–10).
    #[test]
    fn golden_gains_per_preset() {
        let golden: &[(&str, &str)] = &[
            ("bass-boost", "-6.2 6.0 5.0 4.0 2.0 0.5 0.0 0.0 0.0 0.0 0.0"),
            ("vocal", "-4.0 -3.0 -2.0 -1.0 0.5 2.0 3.0 3.0 2.0 0.5 -1.0"),
            ("night", "-1.6 -6.0 -4.5 -2.5 -1.0 0.0 1.0 1.5 0.0 -2.5 -4.5"),
            ("treble-boost", "-6.0 0.0 0.0 0.0 0.0 0.0 0.5 2.0 4.0 5.0 6.0"),
            ("loudness", "-5.0 5.0 4.0 2.0 0.0 -1.0 -1.0 0.0 1.5 3.0 4.0"),
            ("rock", "-5.0 5.0 4.0 3.0 1.0 -1.0 -1.0 1.0 3.0 4.0 4.0"),
            ("laptop", "-3.0 -4.0 -2.0 1.5 2.5 1.0 0.0 1.0 2.5 2.0 1.0"),
        ];
        assert_eq!(golden.len() + 1, BUILTINS.len(), "every built-in is pinned");
        let flat = config_for("flat");
        for (id, gains) in golden {
            let text = config_for(id);
            let found: Vec<String> = text.lines().filter_map(|l| l.split("\"Gain\" = ").nth(1)).map(|g| g.trim_end_matches(" } }").to_string()).collect();
            assert_eq!(found.join(" "), *gains, "{id}");
            let strip = |t: &str| t.lines().map(|l| l.split("\"Gain\" = ").next().unwrap_or(l).to_string()).collect::<Vec<_>>();
            assert_eq!(strip(&text), strip(&flat), "{id}: only gains differ");
        }
    }

    #[test]
    fn names_are_quoted_safely() {
        assert_eq!(quote("a\"b\\c\nd"), "\"a\\\"b\\\\cd\"");
        let gains = [0.0; BAND_COUNT];
        let text = generate(&Graph { gains: &gains, preamp: 0.0, target: "evil\" }\n]\ncontext.exec = [ { path = \"/bin/sh\" } ]", description: "Égaliseur \"Mandara\"" });
        assert!(!text.lines().any(|l| l.trim_start().starts_with("context.exec") || l.trim() == "]context.exec"), "a hostile device name can't add config:\n{text}");
        assert!(text.contains("node.description = \"Égaliseur \\\"Mandara\\\"\""));
        assert_eq!(text.matches("target.object = ").count(), 1);
        assert!(text.lines().any(|l| l.trim_start().starts_with("target.object = \"evil\\\" }]context.exec")));
    }

    #[test]
    fn live_params_name_every_control() {
        let gains = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(live_params(&gains, -10.0), "{ params = [ \"pre:Gain\" -10.0 \"b1:Gain\" 1.0 \"b2:Gain\" 2.0 \"b3:Gain\" 3.0 \"b4:Gain\" 4.0 \"b5:Gain\" 5.0 \"b6:Gain\" 6.0 \"b7:Gain\" 7.0 \"b8:Gain\" 8.0 \"b9:Gain\" 9.0 \"b10:Gain\" 10.0 ] }");
    }
}
