//! The Sound panel in Material 3: the output in a container of its own with
//! its level as the headline, the microphone in a card, apps as a list.

// AI agents: follow the rules for plugin code in docs/performance.md.

use super::*;
use crate::components::shapes::Shape;
use crate::components::surfaces::Surface as _;
use crate::m3::{self, Tone};

const BADGE_PX: f32 = 56.0;
const SMALL_BADGE_PX: f32 = 40.0;
const MUTE_PX: f32 = 48.0;
const SMALL_MUTE_PX: f32 = 40.0;
const ROW_GAP: f32 = 16.0;
const APP_PAD_X: f32 = 16.0;
const APP_PAD_Y: f32 = 12.0;

/// What one frame draws.
pub(super) struct Frame<'a> {
    pub state: &'a AudioState,
    pub sound: Option<Sound>,
    /// The spectrum, and the app it lies under (else under the output).
    pub spectrum: Option<(&'a External, Option<&'a [f32]>)>,
    pub host: Option<&'a str>,
    pub devices: (device_picker::Controls, device_picker::Controls),
    pub rows: &'a [(Rc<apps::AppGroup>, f32)],
    /// The devices' own ceiling: an app's ([`RowCx::limit`]) can be higher.
    pub limit: f32,
    pub row: &'a RowCx<'a>,
}

impl Frame<'_> {
    pub(super) fn draw(self, panel: &PanelCx, sheet: &m3::Sheet, cx: &App) -> AnyElement {
        let (p, s) = (self.row.palette, self.state);
        let status = (!s.available).then(|| t("Audio server unavailable").into());
        let mute_all = s.available.then(|| {
            let (glyph, tone) = if s.all_muted { ("volume-off", Some(Tone::error_container(p))) } else { ("volume-off", None) };
            m3::icon_button("audio-mute-all", glyph, SMALL_MUTE_PX, tone, p, |_, cx| send(cx, AudioCommand::ToggleMuteAll)).into_any_element()
        });
        let spectrum = |external: &External, bands: Option<&[f32]>| div().pt(px(APP_PAD_Y)).child(spectrum_bars(external, bands.unwrap_or(&[]), p.primary, p.tertiary, p, VIZ_H, VIZ_BAR_GAP_PX));
        let (outputs, inputs) = self.devices;
        let mut blocks = Vec::with_capacity(5);
        blocks.push(reveal(panel, 0, m3::top_bar(t("Sound"), status, mute_all, p)));
        if s.all_muted {
            blocks.push(reveal(panel, 1, silenced(p)));
        }
        let under = self.spectrum.filter(|_| self.host.is_none()).map(|(external, bands)| spectrum(external, bands).into_any_element());
        blocks.push(reveal(panel, 2, output(s, self.sound, outputs, self.limit, under, p)));
        blocks.push(reveal(panel, 3, microphone(s, inputs, self.limit, p)));
        let count = self.rows.len();
        let apps = self.rows.iter().enumerate().map(|(i, (group, shown))| {
            let under = self.spectrum.filter(|_| self.host == Some(group.key.as_str())).map(|(external, bands)| spectrum(external, bands));
            let h = apps::ROW_H + APP_PAD_Y * 2.0 + if under.is_some() { APP_PAD_Y + VIZ_H } else { 0.0 };
            let item = div().h(px(h)).px(px(APP_PAD_X)).py(px(APP_PAD_Y)).with_corners(m3::segment_corners(i, count)).bg(Tone::surface(p).bg.hsla()).child(apps::panel_row(group, self.row, cx)).children(under);
            // An app that comes or goes folds its item.
            div().flex_none().h(px(shown * (h + if i == 0 { 0.0 } else { m3::LIST_GAP }))).overflow_hidden().opacity(*shown).child(div().when(i > 0, |el| el.pt(px(m3::LIST_GAP))).child(item))
        });
        let list = if count == 0 { m3::card(p).child(m3::line(t("No apps are playing sound"), m3::BODY_MEDIUM, p.on_surface_variant)) } else { div().flex().flex_col().children(apps) };
        blocks.push(reveal(panel, 4, div().flex().flex_col().child(m3::subheader(t("Apps"), None, p)).child(list)));
        sheet.draw(m3::PANEL_W, blocks, p)
    }
}

/// "All sound muted", above everything it silences.
fn silenced(p: &MandaraPalette) -> AnyElement {
    let tone = Tone::error_container(p);
    m3::hero(tone)
        .row()
        .items_center()
        .gap(px(ROW_GAP))
        .child(icon("volume-off", 24.0, tone.fg))
        .child(div().flex_1().min_w(px(0.0)).flex().flex_col().child(m3::line(t("All sound muted"), m3::TITLE_MEDIUM, tone.fg)).child(m3::set(div(), m3::BODY_SMALL).text_color(tone.fg.hsla()).child(crate::bidi::paragraph(t("Every output and app is silent; your own mutes are kept")))))
        .into_any_element()
}

/// What the channel is and the device it goes through, in `tone`.
fn words(kind: &'static str, ch: &Channel, devices: AnyElement, tone: Tone, p: &MandaraPalette) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        // A device without a name goes by what it is.
        .when(!ch.name.is_empty(), |el| el.child(m3::line(t(kind), m3::BODY_MEDIUM, tone.fg)))
        .child(
            m3::set(div(), m3::TITLE_MEDIUM)
                .row()
                .items_center()
                .gap(px(CODEC_GAP_PX))
                .min_w(px(0.0))
                .child(div().min_w(px(0.0)).truncate().child(devices))
                .when_some(ch.codec.as_deref(), |row, codec| row.child(codec_badge(codec, p))),
        )
}

fn output(s: &AudioState, sound: Option<Sound>, devices: device_picker::Controls, lim: f32, spectrum: Option<AnyElement>, p: &MandaraPalette) -> AnyElement {
    let o = &s.output;
    let volume = shown_volume(OUT_SLIDER, o, lim);
    let (tone, badge) = if o.muted { (Tone::surface(p), Tone::surface_highest(p)) } else { (Tone::primary_container(p), Tone::primary(p)) };
    let mute = m3::icon_button("audio-out-mute", if o.muted { "volume-mute" } else { "volume-high" }, MUTE_PX, Some(if o.muted { Tone::error_container(p) } else { Tone::surface(p) }), p, |_, cx| send(cx, AudioCommand::ToggleMute));
    m3::hero(tone)
        .flex()
        .flex_col()
        .child(div().row().items_center().gap(px(ROW_GAP)).child(m3::badge(Shape::Cookie, BADGE_PX, badge, volume_icon(volume, o.muted))).child(words("Output", o, devices.name, tone, p)))
        .children(devices.list)
        .child(div().pt(px(APP_PAD_Y)).row().items_center().justify_between().child(m3::figure(volume_text(volume), m3::DISPLAY_LARGE, tone.fg)).child(mute))
        .child(div().pt(px(APP_PAD_Y)).child(volume_slider(OUT_SLIDER, o.volume / lim, volume_icon(volume, o.muted), o.muted, sound, p, move |v, _, cx| write(cx, AudioCommand::SetVolume(v * lim)))))
        .children(spectrum)
        .into_any_element()
}

fn microphone(s: &AudioState, devices: device_picker::Controls, lim: f32, p: &MandaraPalette) -> AnyElement {
    let i = &s.input;
    let volume = shown_volume(IN_SLIDER, i, lim);
    let (tone, glyph) = (Tone::surface(p), if i.muted { "mic-off" } else { "mic" });
    let mute = m3::icon_button("audio-in-mute", glyph, SMALL_MUTE_PX, Some(if i.muted { Tone::error_container(p) } else { Tone::surface_highest(p) }), p, |_, cx| send(cx, AudioCommand::ToggleMicMute));
    m3::card(p)
        .flex()
        .flex_col()
        .child(
            div()
                .row()
                .items_center()
                .gap(px(ROW_GAP))
                .child(m3::badge(Shape::Circle, SMALL_BADGE_PX, Tone::secondary_container(p), "mic"))
                .child(words("Microphone", i, devices.name, tone, p))
                .child(m3::figure(volume_text(volume), m3::TITLE_LARGE, p.on_surface))
                .child(mute),
        )
        .children(devices.list)
        .child(div().pt(px(APP_PAD_Y)).child(big_slider(IN_SLIDER, i.volume / lim, glyph, i.muted, p, move |v, _, cx| write(cx, AudioCommand::SetMicVolume(v * lim)))))
        .into_any_element()
}
