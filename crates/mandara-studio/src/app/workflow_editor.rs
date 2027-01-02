//! Studio → Launcher → Apps and commands: workflows. A card each, its steps
//! in order, every step a kind and the text that goes with it.

use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_config::routine::StepKind;
use mandara_config::{ShellConfig, Skill};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::state::update_config;

use super::StudioView;
use super::choice::{self, ChoiceItem};
use super::compositor_page::{button, card, tip};
use super::launcher_page::page_section;
use super::themes_page::section_head;
use crate::tokens::*;

/// The step whose kind is being picked.
#[derive(Default)]
struct Picking(Option<(usize, usize)>);
impl gpui::Global for Picking {}

/// A kind of step as it is offered: its icon, name and an example.
fn face(kind: StepKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        StepKind::Mandara => ("bolt", tk("Mandara command"), "theme mode dark"),
        StepKind::Open => ("window", tk("Open"), "firefox, ~/Documents"),
        StepKind::Url => ("globe", tk("Web address"), "https://…/?q={query}"),
        StepKind::Run => ("terminal", tk("Read output"), "date +%A"),
        StepKind::Exec => ("play", tk("Start a program"), "steam"),
        StepKind::Copy => ("copy", tk("Copy text"), "{result}"),
        StepKind::Notify => ("bell", tk("Notification"), "{result}"),
        StepKind::Wait => ("hourglass", tk("Pause"), "2s"),
    }
}

/// Workflows that are a good place to start: name, keyword, what it does,
/// icon and steps.
type Ready = (&'static str, &'static str, &'static str, &'static str, &'static [&'static str]);
const READY: [Ready; 4] = [
    (
        tk("Look it up everywhere"),
        "all",
        tk("Searches the web, Wikipedia and YouTube for your words"),
        "search",
        &["url:https://duckduckgo.com/?q={query}", "url:https://en.wikipedia.org/w/index.php?search={query}", "url:https://www.youtube.com/results?search_query={query}"],
    ),
    (tk("Keep what I copied"), "keep", tk("Saves the clipboard as a note"), "note", &["notes add {clipboard}", "notify:{clipboard}"]),
    (tk("Room on the disk"), "disk", tk("Tells how much space is left in your home"), "disk", &["run:df -hP \"$HOME\" | awk 'NR==2 {print $4}'", "notify:{result}"]),
    (tk("Movie night"), "movie", tk("Dark, quiet and awake"), "moon", &["theme mode dark", "notifications dnd on", "keep-awake on"]),
];

fn change(cx: &mut Context<StudioView>, edit: impl FnOnce(&mut Vec<Skill>) + 'static) {
    update_config(cx, move |c| edit(&mut c.launcher.skills));
    cx.notify();
}

/// Runs the workflow at `i`: two may go by the same name.
fn start(i: usize, cx: &App) {
    let Some(ipc) = cx.try_global::<crate::perf::ShellIpc>().cloned() else { return };
    let words = ["launcher", "workflow", "run", &format!("{}{}", mandara_ui::overlays::launcher_flow::PLACE, i + 1)].map(String::from).to_vec();
    std::thread::spawn(move || {
        if let Err(error) = (ipc.0)(words) {
            tracing::warn!("workflow: {error}");
        }
    });
}

/// A small round button of a row; `does` is nothing while it can't be used.
fn round(id: String, glyph: &'static str, hint: &'static str, enabled: bool, danger: bool, p: &MandaraPalette) -> gpui::Stateful<Div> {
    let hover = if danger { p.urgent_coral.with_alpha(ALPHA_14) } else { p.on_surface.with_alpha(ALPHA_8) };
    div()
        .id(SharedString::from(id))
        .size(px(DIM_28_PX))
        .flex_none()
        .rounded_full()
        .row()
        .items_center()
        .justify_center()
        .when(enabled, |el| el.cursor_pointer().hover(|s| s.bg(hover.hsla())).tooltip(tip(t(hint), p)))
        .when(!enabled, |el| el.opacity(ALPHA_30))
        .child(icon(glyph, ICON_14_PX, p.on_surface_variant))
}

impl StudioView {
    pub(super) fn launcher_workflows(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut cards: Vec<AnyElement> = Vec::new();
        for (i, skill) in cfg.launcher.skills.iter().enumerate() {
            cards.push(self.workflow_card(i, skill, p, cx));
        }
        let add = button("workflow-add", "plus", t("New workflow"), true, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.list_fields.clear();
            change(cx, |all| all.push(Skill { name: t("New workflow").into(), icon: "bolt".into(), steps: vec!["theme mode toggle".into()], ..Default::default() }));
        }));
        let ready: Vec<AnyElement> = READY
            .iter()
            .filter(|(name, ..)| !cfg.launcher.skills.iter().any(|s| s.name == *name))
            .map(|&(name, keyword, about, glyph, steps)| {
                button(format!("workflow-ready-{keyword}"), mandara_ui::icons::ICON_NAMES.iter().find(|n| **n == glyph).copied().unwrap_or("bolt"), t(name), false, p)
                    .tooltip(tip(t(about), p))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.list_fields.clear();
                        change(cx, move |all| {
                            all.push(Skill { name: name.into(), keyword: keyword.into(), description: about.into(), icon: glyph.into(), steps: steps.iter().map(|s| s.to_string()).collect() });
                        });
                    }))
                    .into_any_element()
            })
            .collect();
        let display = mandara_ui::fonts::fonts(cx).display.clone();
        let help = t("Several actions in a row behind one name. Type its keyword in the launcher, then any words it needs. In a step, {query} is what you typed after the keyword, {clipboard} what you copied, and {result} what the last command or program answered. A step that fails ends the workflow and tells you why.");
        if !ready.is_empty() {
            cards.push(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(div().text_size(px(TEXT_12_5_PX)).text_color(p.on_surface_variant.hsla()).child(t("Start from")))
                    .children(ready)
                    .into_any_element(),
            );
        }
        page_section(section_head(t("Workflows"), help, vec![add.into_any_element()], display, p), cards)
    }

    fn workflow_card(&mut self, i: usize, skill: &Skill, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let field = |this: &mut Self, part: &str, now: &str, hint: &'static str, set: fn(&mut Skill, String), cx: &mut Context<Self>| {
            this.list_field(
                format!("skill-{i}-{part}"),
                now,
                hint,
                Rc::new(move |cfg, v| {
                    if let Some(s) = cfg.launcher.skills.get_mut(i) {
                        set(s, v)
                    }
                }),
                cx,
            )
        };
        let name = field(self, "name", &skill.name, t("Name"), |s, v| s.name = v, cx);
        let keyword = field(self, "keyword", &skill.keyword, t("Keyword"), |s, v| s.keyword = v.split_whitespace().next().unwrap_or_default().trim_start_matches(['/', '>']).to_string(), cx);
        keyword.update(cx, |f, _| f.set_min_width(DIM_110_PX));
        let about = field(self, "desc", &skill.description, t("What it does"), |s, v| s.description = v, cx);
        // One that needs words is started from the launcher, with them.
        let runs = !skill.steps.is_empty() && !skill.uses("{query}");
        let head = div()
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .child(crate::app::grouped::mark_any(&skill.icon, p.primary))
            .child(div().flex_1().min_w(px(0.0)).child(name))
            .child(div().w(px(DIM_110_PX)).flex_none().child(keyword))
            .child(round(format!("workflow-{i}-run"), "play", tk("Run it now"), runs, false, p).when(runs, |el| el.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| start(i, cx)))))
            .child(round(format!("workflow-{i}-del"), "trash", tk("Remove"), true, true, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.list_fields.clear();
                cx.default_global::<Picking>().0 = None;
                change(cx, move |all| {
                    if i < all.len() {
                        all.remove(i);
                    }
                });
            })));
        let count = skill.steps.len();
        let mut steps = div().row().flex_col().gap(px(SPACE_6_PX));
        for (n, step) in skill.steps.iter().enumerate() {
            steps = steps.child(self.workflow_step(i, n, count, step, p, cx));
        }
        let add = button(format!("workflow-{i}-step"), "plus", t("Add step"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.default_global::<Picking>().0 = Some((i, count));
            change(cx, move |all| {
                if let Some(s) = all.get_mut(i) {
                    s.steps.push(StepKind::Open.step(""));
                }
            });
        }));
        card(p).child(head).child(about).child(steps).child(div().row().child(add)).into_any_element()
    }

    fn workflow_step(&mut self, i: usize, n: usize, count: usize, step: &str, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let (kind, text) = StepKind::of(step);
        let (glyph, label, example) = face(kind);
        let picking = cx.default_global::<Picking>().0 == Some((i, n));
        // The field is the kind's own: another kind shows another example.
        let input = self.list_field(
            format!("skill-{i}-step-{n}-{}", kind.prefix()),
            text,
            example,
            Rc::new(move |cfg, v| {
                if let Some(s) = cfg.launcher.skills.get_mut(i).and_then(|s| s.steps.get_mut(n)) {
                    *s = kind.step(&v);
                }
            }),
            cx,
        );
        let pick = div()
            .id(SharedString::from(format!("workflow-{i}-{n}-kind")))
            .w(px(DIM_180_PX))
            .h(px(DIM_32_PX))
            .flex_none()
            .px(px(SPACE_10_PX))
            .rounded(px(RADIUS_12_PX))
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .cursor_pointer()
            .bg(p.surface_container_high.hsla())
            .hover(|s| s.bg(p.surface_container_high.mix(p.on_surface, ALPHA_8).hsla()))
            .child(icon(glyph, ICON_14_PX, p.primary))
            .child(div().flex_1().min_w(px(0.0)).truncate().text_size(px(TEXT_12_5_PX)).font_weight(FontWeight::MEDIUM).child(t(label)))
            .child(icon(if picking { "chevron-up" } else { "chevron-down" }, ICON_12_PX, p.on_surface_variant))
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                let open = &mut cx.default_global::<Picking>().0;
                *open = if *open == Some((i, n)) { None } else { Some((i, n)) };
                cx.notify();
            }));
        let swap = move |with: usize| {
            move |this: &mut Self, _: &ClickEvent, _: &mut gpui::Window, cx: &mut Context<Self>| {
                this.list_fields.clear();
                cx.default_global::<Picking>().0 = None;
                change(cx, move |all| {
                    if let Some(s) = all.get_mut(i)
                        && n.max(with) < s.steps.len()
                    {
                        s.steps.swap(n, with);
                    }
                });
            }
        };
        let row = div()
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .child(div().w(px(DIM_18_PX)).flex_none().text_center().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child((n + 1).to_string()))
            .child(pick)
            .child(div().flex_1().min_w(px(0.0)).child(input))
            .child(round(format!("workflow-{i}-{n}-up"), "arrow-up", tk("Move up"), n > 0, false, p).when(n > 0, |el| el.on_click(cx.listener(swap(n.saturating_sub(1))))))
            .child(round(format!("workflow-{i}-{n}-down"), "arrow-down", tk("Move down"), n + 1 < count, false, p).when(n + 1 < count, |el| el.on_click(cx.listener(swap(n + 1)))))
            .child(round(format!("workflow-{i}-{n}-del"), "close", tk("Remove"), true, true, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.list_fields.clear();
                cx.default_global::<Picking>().0 = None;
                change(cx, move |all| {
                    if let Some(s) = all.get_mut(i)
                        && n < s.steps.len()
                    {
                        s.steps.remove(n);
                    }
                });
            })));
        let kinds = picking.then(|| {
            let items = StepKind::ALL
                .into_iter()
                .map(|k| {
                    ChoiceItem::new(format!("workflow-{i}-{n}-{}", k.prefix()), t(face(k).1), k == kind, cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.default_global::<Picking>().0 = None;
                        change(cx, move |all| {
                            if let Some(step) = all.get_mut(i).and_then(|s| s.steps.get_mut(n)) {
                                let text = StepKind::of(step).1.to_string();
                                *step = k.step(&text);
                            }
                        });
                    }))
                })
                .collect();
            choice::segmented(choice::Room::under(self.page.column_w - DIM_90_PX), &choice::SETTING_CHOICE, items, p)
        });
        div().row().flex_col().gap(px(SPACE_6_PX)).child(row).children(kinds).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ready_made_ones_are_whole() {
        for (name, keyword, about, glyph, steps) in READY {
            assert!(mandara_ui::icons::ICON_NAMES.contains(&glyph), "{glyph}");
            assert!(!name.is_empty() && !about.is_empty() && !keyword.contains(' ') && !steps.is_empty());
            let s = Skill { name: name.into(), keyword: keyword.into(), steps: steps.iter().map(|s| s.to_string()).collect(), ..Default::default() };
            assert_eq!(s.called(), keyword);
        }
    }

    #[test]
    fn every_kind_has_a_face_of_its_own() {
        let mut icons: Vec<_> = StepKind::ALL.map(|k| face(k).0).to_vec();
        assert!(icons.iter().all(|i| mandara_ui::icons::ICON_NAMES.contains(i)));
        icons.sort();
        icons.dedup();
        assert_eq!(icons.len(), StepKind::ALL.len());
    }
}
