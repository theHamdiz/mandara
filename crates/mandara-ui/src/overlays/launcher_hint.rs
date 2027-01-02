//! What a query can start with, one source for every launcher look.
//!
//! `/` slash commands, `=` arithmetic, the AI Shell Agent's `!` while it is
//! switched on, then each provider that is on and has a prefix (`:` emoji,
//! `@` windows…), with the prefix you configured. The empty field shows them
//! as key caps to press ([`LauncherView::starts_placeholder`]), and the one a
//! query begins with is a chip in front of the rest ([`Lead`]). Material's
//! chip row lists the same ([`super::launcher_material`]).
//!
//! The list is gathered once per prefix-settings revision ([`PrefixHelp`]),
//! never per frame: the launcher bumps the revision from its config observer
//! when the provider settings or the agent switch change while it is open.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Context, Div, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div, px};
use mandara_config::workflow::LauncherProviders;
use mandara_core::{SpringConfig, SpringValue, ToGpui as _};
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;

use super::{CARET_W_PX, LauncherView};
use crate::bidi::Bidi as _;
use crate::m3::Tone;

/// What plain text finds, as the empty field says it.
pub(super) const PLACEHOLDER: &str = tk("Apps, settings, commands");
/// What asks the AI Shell Agent.
const AGENT_PREFIX: &str = "!";
const _: () = assert!(AGENT_PREFIX.as_bytes()[0] as char == mandara_services::command_agent::PREFIX);

/// Key caps and chips of the field, of its type's size: height, padding,
/// roundness; and the gaps inside an entry and between two.
const CAP_H_EM: f32 = 1.55;
const CAP_PAD_EM: f32 = 0.4;
const CAP_RADIUS_EM: f32 = 0.45;
const CAP_TEXT_EM: f32 = 0.86;
const ENTRY_GAP_EM: f32 = 0.42;
const ENTRIES_GAP_EM: f32 = 1.05;
/// The typed chip's own padding and its tint.
const LEAD_PAD_EM: f32 = 0.6;
const LEAD_ALPHA: f32 = 0.16;
const HINT_ALPHA: f32 = 0.7;
/// Between the chip and what follows it.
const LEAD_GAP_EM: f32 = 0.5;
/// Between the caret and the first cap.
const CARET_GAP_EM: f32 = 0.2;

/// The chip opens out of its edge with a touch of spring; the key caps glide
/// into place one after the other. Both go quicker than they came.
const CHIP_SPRING: SpringConfig = SpringConfig::new(560.0, 36.0, 1.0);
const CAPS_SPRING: SpringConfig = SpringConfig::new(200.0, 29.0, 1.0);
const LEAVE_STIFFNESS: f32 = 1100.0;
/// How much later than the one before it each cap starts, of one's own way.
const CAPS_STAGGER: f32 = 0.16;
/// Caps past this one arrive with it.
const CAPS_STAGGERED: usize = 6;
/// How far a cap glides, and how far the row moves on as it leaves, in ems.
const CAP_GLIDE_EM: f32 = 0.9;
const CAPS_LEAVE_EM: f32 = 0.8;
/// Less of it than this shows nothing.
const UNSEEN: f32 = 0.01;

/// A query's beginning: the prefix, and the face of what it searches.
pub(super) struct Start {
    pub prefix: SharedString,
    pub glyph: &'static str,
    pub label: &'static str,
}

/// The face of a provider, in [`LauncherProviders::all`]'s ids.
fn face(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "emoji" => ("smile", tk("Emoji")),
        "windows" => ("window", tk("Windows")),
        "clipboard" => ("clipboard", tk("Clipboard")),
        "wallpapers" => ("image", tk("Wallpapers")),
        "files" => ("folder", tk("Files")),
        "actions" => ("zap", tk("Actions")),
        "universe" => ("globe", tk("GPUI Universe")),
        _ => return None,
    })
}

/// Everything a query can start with under these settings. Built-in syntax
/// and the agent lead, so they stay in sight in a narrow field.
fn starts(providers: &LauncherProviders, agent: bool) -> Vec<Start> {
    let fixed = |prefix: &'static str, glyph, label| Start { prefix: SharedString::new_static(prefix), glyph, label };
    let mut out = vec![fixed("/", "terminal", tk("Commands")), fixed("=", "calculator", tk("Calculator"))];
    if agent {
        out.push(fixed(AGENT_PREFIX, "sparkles", tk("AI Shell Agent")));
    }
    out.extend(providers.all().into_iter().filter(|(_, p)| p.enabled && !p.prefix.is_empty()).filter_map(|(id, p)| {
        let (glyph, label) = face(id)?;
        Some(Start { prefix: p.prefix.clone().into(), glyph, label })
    }));
    out
}

/// The one `query` starts with: the longest, as providers are routed.
pub(super) fn started<'s>(query: &str, starts: &'s [Start]) -> Option<&'s Start> {
    starts.iter().filter(|s| query.starts_with(s.prefix.as_ref())).max_by_key(|s| s.prefix.len())
}

/// The start of a query drawn as a chip: what the field shows after it
/// begins at byte `len`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lead {
    pub len: usize,
    pub typed: SharedString,
    /// What it searches (a workflow's keyword says it by itself).
    pub label: Option<&'static str>,
}

/// The [`Lead`] of `query`: a prefix, or the keyword of the workflow it
/// calls with the space after it.
pub(super) fn lead(query: &str, starts: &[Start], keyword: Option<&str>) -> Option<Lead> {
    if let Some(start) = started(query, starts) {
        return Some(Lead { len: start.prefix.len(), typed: start.prefix.clone(), label: Some(start.label) });
    }
    let (word, _) = query.split_once(' ')?;
    (keyword?.to_lowercase() == word.to_lowercase()).then(|| Lead { len: word.len() + 1, typed: word.to_owned().into(), label: None })
}

/// The starts under the settings in force, gathered once per revision.
#[derive(Default)]
pub(super) struct PrefixHelp {
    /// Bumped whenever the providers or the agent switch change.
    revision: u64,
    starts: Option<(u64, Rc<[Start]>)>,
}

impl PrefixHelp {
    /// The settings they come from changed: the next [`Self::starts`]
    /// gathers again.
    pub(super) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn starts(&mut self, providers: &LauncherProviders, agent: bool) -> Rc<[Start]> {
        match &self.starts {
            Some((revision, starts)) if *revision == self.revision => starts.clone(),
            _ => {
                let starts: Rc<[Start]> = starts(providers, agent).into();
                self.starts = Some((self.revision, starts.clone()));
                starts
            }
        }
    }
}

/// How the field's chip and key caps come and go.
pub(super) struct FieldMotion {
    /// The chip shown, kept while it leaves.
    chip: Option<Lead>,
    chip_in: SpringValue<f32>,
    /// The chip's width when it is all there, as laid out last.
    chip_w: Rc<Cell<f32>>,
    caps_in: SpringValue<f32>,
}

impl Default for FieldMotion {
    fn default() -> Self {
        Self { chip: None, chip_in: SpringValue::new(0.0, CHIP_SPRING), chip_w: Rc::default(), caps_in: SpringValue::new(0.0, CAPS_SPRING) }
    }
}

impl FieldMotion {
    /// On toward `lead` and, in an `empty` field, the key caps. Whether
    /// anything still moves.
    fn step(&mut self, lead: Option<Lead>, empty: bool, instant: bool, dt: f32) -> bool {
        let toward = |spring: &mut SpringValue<f32>, config: SpringConfig, on: bool| {
            spring.set_config(if on { config } else { SpringConfig::critical(LEAVE_STIFFNESS) });
            spring.set_instant(instant);
            spring.set_target(if on { 1.0 } else { 0.0 });
            spring.step(dt)
        };
        let chip = toward(&mut self.chip_in, CHIP_SPRING, lead.is_some());
        let caps = toward(&mut self.caps_in, CAPS_SPRING, empty);
        if lead.is_some() || !chip {
            self.chip = lead;
        }
        chip || caps
    }

    /// Where the query goes on after its chip (one that leaves stands for
    /// nothing any more).
    pub(super) fn from(&self) -> usize {
        self.chip.as_ref().filter(|_| self.chip_in.target() > 0.0).map_or(0, |lead| lead.len)
    }

    /// How much of cap `i` is there, 0 to 1.
    fn cap(&self, i: usize) -> f32 {
        let p = self.caps_in.value();
        let whole = 1.0 + CAPS_STAGGER * CAPS_STAGGERED as f32;
        (p * whole - CAPS_STAGGER * i.min(CAPS_STAGGERED) as f32).clamp(0.0, 1.0)
    }
}

/// What the empty field says.
#[derive(Clone)]
pub(super) enum Placeholder {
    Text(&'static str),
    Starts(Rc<[Start]>),
}

fn cap(size: f32, typed: SharedString, palette: &MandaraPalette) -> Div {
    div()
        .flex_none()
        .h(px(size * CAP_H_EM))
        .min_w(px(size * CAP_H_EM))
        .px(px(size * CAP_PAD_EM))
        .rounded(px(crate::style::radius(size * CAP_RADIUS_EM)))
        .flex()
        .items_center()
        .justify_center()
        .bg(crate::plugins::panel_fx::wash(crate::plugins::panel_fx::WASH_STRONG, palette).hsla())
        .text_color(palette.on_surface.hsla())
        .text_size(px(size * CAP_TEXT_EM))
        .font_weight(FontWeight::MEDIUM)
        .child(typed)
}

/// The chip of what the query begins with, `shown` of it open: its plate
/// grows along the line and uncovers the words.
fn lead_chip(lead: &Lead, shown: f32, width: &Rc<Cell<f32>>, size: f32, palette: &MandaraPalette) -> Div {
    let (bg, fg) = match crate::m3::on() {
        true => {
            let tone = Tone::secondary_container(palette);
            (tone.bg, tone.fg)
        }
        false => (palette.primary.with_alpha(LEAD_ALPHA), palette.primary),
    };
    let laid = width.clone();
    let words = div()
        .absolute()
        .top_0()
        .inset_start(px(0.0))
        .h_full()
        .px(px(size * LEAD_PAD_EM))
        .row()
        .items_center()
        .gap(px(size * ENTRY_GAP_EM))
        .whitespace_nowrap()
        .text_color(fg.hsla())
        .text_size(px(size * CAP_TEXT_EM))
        .child(div().font_weight(FontWeight::BOLD).child(lead.typed.clone()))
        .children(lead.label.map(|label| div().font_weight(FontWeight::MEDIUM).child(t(label))))
        .child(canvas(move |b, window, _| {
            if laid.replace(b.size.width.into()) != f32::from(b.size.width) {
                window.request_animation_frame();
            }
        }, |_, _, _, _| {}).absolute().inset_0());
    div()
        .relative()
        .flex_none()
        .h(px(size * CAP_H_EM))
        .w(px(width.get() * shown.max(0.0)))
        .overflow_hidden()
        .rounded(px(crate::style::radius(size * CAP_RADIUS_EM)))
        .bg(bg.hsla())
        .opacity(shown.clamp(0.0, 1.0))
        .child(words)
}

impl LauncherView {
    /// The start of the query that stands as a chip, `None` while it is being
    /// composed by an input method or a Beacon mode routes the query.
    pub(super) fn query_lead(&mut self) -> Option<Lead> {
        if self.query.is_empty() || self.mode.is_some() {
            return None;
        }
        let starts = self.hint.starts(&self.ctx.providers, self.agent_enabled);
        let keyword = self.results.first().and_then(super::called_keyword);
        lead(&self.query, &starts, keyword).filter(|lead| self.marked_range.as_ref().is_none_or(|marked| marked.start >= lead.len))
    }

    /// The field's chip and key caps, `dt` further. Whether they still move.
    pub(super) fn step_field(&mut self, instant: bool, dt: f32) -> bool {
        let lead = self.query_lead();
        self.field.step(lead, self.query.is_empty() && !self.closing, instant, dt)
    }

    /// `field` after the chip of the prefix its query starts with; `caret`
    /// stands before the chip when it stands before the prefix.
    pub(super) fn with_lead(&self, field: Div, caret: Option<Div>, size: f32, palette: &MandaraPalette) -> Div {
        let shown = self.field.chip_in.value();
        let Some(lead) = self.field.chip.as_ref().filter(|_| shown > UNSEEN) else { return field };
        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .row()
            .items_center()
            .children(caret)
            .child(lead_chip(lead, shown, &self.field.chip_w, size, palette))
            .child(div().flex_none().w(px(size * LEAD_GAP_EM * shown.max(0.0))))
            .child(field)
    }

    /// The key caps on their way out, under what is being typed.
    pub(super) fn leaving_caps(&self, placeholder: &Placeholder, size: f32, palette: &MandaraPalette, cx: &Context<Self>) -> Option<Div> {
        let p = self.field.caps_in.value().clamp(0.0, 1.0);
        let Placeholder::Starts(starts) = placeholder else { return None };
        (p > UNSEEN).then(|| {
            div().absolute().inset_0().row().items_center().opacity(p * p).pad_start(px(size * CAPS_LEAVE_EM * (1.0 - p))).child(self.starts_placeholder(starts, size, palette, cx))
        })
    }

    /// The empty field's key caps, as many as its one line holds whole:
    /// pressing one types it.
    pub(super) fn starts_placeholder(&self, starts: &[Start], size: f32, palette: &MandaraPalette, cx: &Context<Self>) -> Div {
        div()
            .flex_1()
            .min_w(px(0.0))
            .h(px(size * CAP_H_EM))
            .pad_start(px(CARET_W_PX + size * CARET_GAP_EM))
            .row()
            .flex_wrap()
            .items_center()
            .overflow_hidden()
            .text_color(crate::glass::hint(palette, HINT_ALPHA).hsla())
            .children(starts.iter().enumerate().map(|(i, start)| {
                let prefix = start.prefix.clone();
                let there = if self.query.is_empty() { self.field.cap(i) } else { 1.0 };
                div()
                    .id(("launcher-start-hint", i))
                    .relative()
                    .inset_start(px(size * CAP_GLIDE_EM * (1.0 - there)))
                    .opacity(there)
                    .flex_none()
                    .h(px(size * CAP_H_EM))
                    .pad_end(px(size * ENTRIES_GAP_EM))
                    .row()
                    .items_center()
                    .gap(px(size * ENTRY_GAP_EM))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .hover(|el| el.text_color(palette.on_surface.hsla()))
                    .child(cap(size, start.prefix.clone(), palette))
                    .child(div().text_size(px(size * CAP_TEXT_EM)).child(t(start.label)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.take_seed(prefix.to_string(), cx);
                    }))
                    .into_any_element()
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(providers: &LauncherProviders, agent: bool) -> Vec<String> {
        starts(providers, agent).iter().map(|s| s.prefix.to_string()).collect()
    }

    /// Every enabled prefix is listed as configured; the agent's `!` only
    /// while it is on. Built-in syntax leads.
    #[test]
    fn everything_a_query_can_start_with_is_listed() {
        let mut providers = LauncherProviders::default();
        let on = |providers: &LauncherProviders| providers.all().into_iter().filter(|(_, p)| p.enabled && !p.prefix.is_empty()).count();
        assert_eq!(typed(&providers, false).len(), on(&providers) + 2, "every provider has a face");
        assert_eq!(typed(&providers, true)[..3], ["/", "=", "!"]);
        providers.files.enabled = false;
        providers.clipboard.prefix.clear();
        providers.windows.prefix = "w:".into();
        let listed = starts(&providers, false);
        assert!(listed.iter().all(|s| s.glyph != "folder" && s.glyph != "clipboard"));
        assert!(listed.iter().any(|s| s.prefix == "w:") && listed.iter().all(|s| s.prefix != "@"));
    }

    #[test]
    fn the_start_of_a_query_is_a_chip() {
        let mut providers = LauncherProviders::default();
        let chip = |query: &str, providers: &LauncherProviders, keyword| lead(query, &starts(providers, false), keyword).map(|l| (l.len, l.typed.to_string(), l.label));
        assert_eq!(chip("=2+2", &providers, None), Some((1, "=".into(), Some("Calculator"))));
        assert_eq!(chip("@", &providers, None), Some((1, "@".into(), Some("Windows"))));
        assert_eq!(chip("firefox", &providers, None), None);
        assert_eq!(chip("!why", &providers, None), None, "the agent is off");
        // The longest wins, as it is routed.
        providers.files.prefix = "::".into();
        assert_eq!(chip("::notes", &providers, None), Some((2, "::".into(), Some("Files"))));
        // A workflow's keyword, once it is whole.
        assert_eq!(chip("All the lighthouses", &providers, Some("all")), Some((4, "All".into(), None)));
        assert_eq!(chip("all", &providers, Some("all")), None);
        assert_eq!(chip("always on", &providers, Some("all")), None);
    }

    /// Both renderers draw their field in one place, so no look keeps a
    /// placeholder of its own (Beacon's modes name what they search).
    #[test]
    fn every_renderer_takes_its_placeholder_from_here() {
        let classic = include_str!("../overlays.rs");
        let looks = include_str!("launcher_looks.rs");
        assert_eq!(classic.matches("self.query_field(").count() + looks.matches("self.query_field(").count(), 2, "one search field per renderer");
        assert_eq!(classic.matches("Placeholder::Starts(self.hint").count() + looks.matches("Placeholder::Starts(self.hint").count(), 2);
    }

    /// The chip stays while it leaves, and nothing moves once it has.
    #[test]
    fn the_chip_opens_and_leaves_and_then_rests() {
        const FRAME: f32 = 1.0 / 60.0;
        let chip = || Some(Lead { len: 1, typed: "@".into(), label: None });
        let mut motion = FieldMotion::default();
        let settle = |motion: &mut FieldMotion, lead: Option<Lead>, empty: bool| (0..240).position(|_| !motion.step(lead.clone(), empty, false, FRAME)).expect("comes to rest");
        settle(&mut motion, None, true);
        assert!((0..9).all(|i| motion.cap(i) == 1.0), "every cap is there");
        settle(&mut motion, chip(), false);
        assert!(motion.chip_in.value() == 1.0 && motion.caps_in.value() == 0.0);
        motion.step(None, true, false, FRAME);
        assert!(motion.chip.is_some() && motion.cap(0) > motion.cap(1));
        settle(&mut motion, None, true);
        assert!(motion.chip.is_none());
        assert!(!motion.step(chip(), false, true, FRAME) && motion.chip_in.value() == 1.0, "at once without animation");
    }

    /// Gathered once per revision; an edit gathers them again.
    #[test]
    fn the_starts_are_kept_until_the_settings_change() {
        let mut help = PrefixHelp::default();
        let mut providers = LauncherProviders::default();
        let first = help.starts(&providers, false);
        providers.emoji.enabled = false;
        assert!(Rc::ptr_eq(&first, &help.starts(&providers, false)), "nothing is gathered per frame");
        help.invalidate();
        let edited = help.starts(&providers, true);
        assert!(edited.iter().all(|s| s.glyph != "smile") && edited.iter().any(|s| s.prefix == "!"));
    }
}
