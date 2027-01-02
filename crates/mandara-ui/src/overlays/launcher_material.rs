//! The launcher in Material 3: its results are segments of one list, the
//! chosen one a secondary container that springs from row to row, the search
//! field a search bar, and what a query can start with a row of chips you can
//! press instead of a sentence to remember.

use gpui::{AnyElement, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px};
use mandara_config::workflow::LauncherProviders;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;

use super::LauncherView;
use crate::bidi::Bidi as _;
use crate::components::surfaces::Surface as _;
use crate::icons::icon;
use crate::m3::{self, Tone};

/// What plain text finds, as the empty field says it.
pub(super) const PLACEHOLDER: &str = tk("Apps, settings, commands");
/// The search bar's glyph and padding.
pub(super) const SEARCH_ICON_PX: f32 = 22.0;
const CHIP_GAP: f32 = 8.0;
const CHIP_PAD: f32 = 12.0;
const CHIP_ICON_PX: f32 = 16.0;
/// What asks the AI Shell Agent.
const AGENT_PREFIX: &str = "!";
const _: () = assert!(AGENT_PREFIX.as_bytes()[0] as char == mandara_services::command_agent::PREFIX);

/// A query's beginning: the prefix, and the chip that types it.
pub(super) struct Start {
    prefix: SharedString,
    glyph: &'static str,
    label: &'static str,
}

/// The chip of a provider, in [`LauncherProviders::all`]'s ids.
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

/// Everything a query can start with under these settings.
pub(super) fn starts(providers: &LauncherProviders, agent: bool) -> Vec<Start> {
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

/// The list's segments behind the rows: `rows` of a group, `row_h` apart
/// from `top`, each a hair short of the next. The one the chosen row's
/// container (at `chosen`) slides over rounds off with it, so that no corner
/// of it shows beneath. Only those in the list's `view_h` px.
pub(super) fn segments(top: f32, rows: usize, row_h: f32, view_h: f32, chosen: f32, p: &MandaraPalette) -> impl Iterator<Item = Div> + use<> {
    let bg = Tone::surface(p).bg.hsla();
    let first = ((-top / row_h).floor().max(0.0) as usize).min(rows);
    let last = (((view_h - top) / row_h).ceil().max(0.0) as usize).min(rows);
    (first..last).map(move |i| {
        let at = top + i as f32 * row_h;
        let corners = m3::segment_corners(i, rows);
        let under = (1.0 - (at - chosen).abs() / row_h).max(0.0);
        let corners = if under > 0.0 { corners.map(|c| *c + (m3::corner(m3::CORNER_L) - *c) * under) } else { corners };
        segment(at, row_h).with_corners(corners).bg(bg)
    })
}

/// The chosen row's container, `top` from the list's.
pub(super) fn chosen(top: f32, row_h: f32, p: &MandaraPalette) -> Div {
    segment(top, row_h).rounded(m3::corner(m3::CORNER_L)).bg(Tone::secondary_container(p).bg.hsla())
}

fn segment(top: f32, row_h: f32) -> Div {
    div().absolute().left_0().right_0().top(px(top)).h(px(row_h - m3::LIST_GAP))
}

/// The search bar's own shape.
pub(super) fn search_bar(el: Div, p: &MandaraPalette) -> Div {
    el.rounded_full().bg(Tone::surface_highest(p).bg.hsla())
}

impl LauncherView {
    /// The chips under the search bar; the one the query starts with is on,
    /// and pressing it again goes back to plain search.
    pub(super) fn starts_element(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let starts = self.hint.starts(&self.ctx.providers, self.agent_enabled);
        let (on, off) = (Tone::secondary_container(p).fg, p.primary);
        let typed = starts.iter().filter(|s| self.query.starts_with(s.prefix.as_ref())).map(|s| s.prefix.len()).max();
        let chips: Vec<AnyElement> = starts
            .iter()
            .enumerate()
            .map(|(i, start)| {
                let chosen = typed == Some(start.prefix.len()) && self.query.starts_with(start.prefix.as_ref());
                let prefix = start.prefix.clone();
                m3::filter_chip(div().id(("launcher-start", i)), chosen, p)
                    .flex_none()
                    .pad_start(px(CHIP_PAD - 4.0))
                    .pad_end(px(CHIP_PAD))
                    .row()
                    .items_center()
                    .gap(px(CHIP_GAP))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .child(icon(if chosen { "check" } else { start.glyph }, CHIP_ICON_PX, if chosen { on } else { off }))
                    .child(t(start.label))
                    // What to type for it.
                    .child(div().text_color(p.on_surface_variant.hsla()).child(start.prefix.clone()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.chip_strip.dragged() {
                            return;
                        }
                        let next = if chosen { String::new() } else { prefix.to_string() };
                        this.take_seed(next, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        self.chip_strip.row("launcher-starts").h(px(super::launcher_looks::chips_h())).flex_none().w_full().gap(px(CHIP_GAP)).children(chips).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_for_everything_a_query_can_start_with() {
        let mut providers = LauncherProviders::default();
        let on = |providers: &LauncherProviders| providers.all().into_iter().filter(|(_, p)| p.enabled && !p.prefix.is_empty()).count();
        assert_eq!(starts(&providers, false).len(), on(&providers) + 2, "every provider has a face");
        assert_eq!(starts(&providers, true).len(), on(&providers) + 3);
        providers.files.enabled = false;
        providers.clipboard.prefix.clear();
        assert!(starts(&providers, false).iter().all(|s| s.glyph != "folder" && s.glyph != "clipboard"));
    }
}
