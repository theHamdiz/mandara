//! Studio → GPUI Universe: apps and libraries from awesome-gpui, laid out
//! like the plugin store. The catalog and every picture load off the UI
//! thread, and pictures decode at the size they are drawn.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, FontWeight, ImageSource,
    InteractiveElement, IntoElement, ObjectFit, ParentElement, Pixels, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, WeakEntity, Window, canvas, div, img, px,
};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tk};
use mandara_services::studio_feed::{self, UniverseProject};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::surfaces::{CardSurface as _, Fill};
use mandara_ui::icons::icon;

use super::plugin_gate::Gate;
use super::store_page::{self, ButtonSize, Tone};
use super::universe_art::{ArtCache, Job, Outcome, Shown};
use super::{StudioView, grid};
use crate::text_field::TextField;
use crate::tokens::*;

/// Project cards: minimum width, maximum width, gap.
const CARD_GRID: CardGrid = CardGrid {
    min_w: 260.0,
    max_w: 380.0,
    gap: SPACE_14_PX,
};
/// Banner height as a fraction of the card width.
const BANNER_RATIO: f32 = 0.52;
/// Icon edge on a card, logical px.
const ICON_PX: f32 = 36.0;
/// Banner decode width, physical px, bucketed.
const BANNER_DECODE_PX: u32 = 480;
/// Search field height, matching the plugin store.
const SEARCH_H_PX: f32 = 40.0;
/// Category chip height, matching the plugin store tabs.
const CHIP_H_PX: f32 = 36.0;
/// Description lines kept on every card; longer text ends in an ellipsis.
const DESCRIPTION_LINES: usize = 3;
/// Small store pills are this tall, so wrapped actions cannot change a card's height.
const ACTION_ROW_H_PX: f32 = DIM_30_PX;
/// Rows reserved at the bottom: one full-width action per row, so two and three actions both fit.
const ACTION_ROWS: usize = 3;
/// Height of the action block pinned to the bottom of every card.
const ACTION_BLOCK_H_PX: f32 =
    ACTION_ROW_H_PX * ACTION_ROWS as f32 + SPACE_6_PX * (ACTION_ROWS as f32 - 1.0);
/// Height of the text block under the banner, the same on every card.
const CARD_BODY_H_PX: f32 = SPACE_14_PX * 2.0
    + ICON_PX
    + SPACE_8_PX
    + LEADING_19_PX * DESCRIPTION_LINES as f32
    + SPACE_8_PX
    + ACTION_BLOCK_H_PX;

/// Rows of cards built beyond the ones on screen, above and below, so a
/// fast scroll never shows a gap before the next frame fills it.
const OVERSCAN_ROWS: usize = 2;
/// Rows built before the grid's place on the page is known (its first
/// frame): enough to fill a tall window.
const FIRST_FRAME_ROWS: usize = 6;
/// A grid that moved less than this since it was measured keeps its rows.
const MEASURE_EPSILON_PX: f32 = 0.5;

/// The page while the `gpui-universe` plugin is off or removed.
pub(super) const GATE: Gate = Gate {
    will: &[
        tk("Shows the apps and libraries of the awesome-gpui list, with their pictures, in Studio"),
        tk("Adds GPUI projects to the launcher's search, under their own prefix"),
        tk("Downloads the list and the pictures on screen only while you browse, and keeps a small cache"),
    ],
    wont: &[tk("Install or run any project; its links open in your browser")],
};

/// Page state, kept only while Studio is open.
pub(super) struct Universe {
    pub projects: Vec<UniverseProject>,
    /// Each project's search text (name, description, category and
    /// repository, lowercased), in `projects` order.
    pub hay: Vec<String>,
    /// The category chips, sorted, one per category.
    pub categories: Vec<String>,
    /// Where the card grid starts in the page's scrolled content, as last
    /// measured (`None` until it has been drawn once).
    pub grid_top: Rc<Cell<Option<f32>>>,
    pub loading: bool,
    pub error: Option<String>,
    pub started: bool,
    pub query: String,
    pub category: String,
    /// Show only projects that have a picture. On until the person turns it off.
    pub with_picture: bool,
    pub search: Option<Entity<TextField>>,
    pub(super) generation: u64,
}

impl Default for Universe {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            hay: Vec::new(),
            categories: Vec::new(),
            grid_top: Rc::default(),
            loading: false,
            error: None,
            started: false,
            query: String::new(),
            category: String::new(),
            with_picture: true,
            search: None,
            generation: 0,
        }
    }
}

thread_local! {
    static ART: RefCell<ArtCache<Arc<RenderImage>>> = RefCell::default();
    static UNIVERSE_VIEW: RefCell<Option<WeakEntity<StudioView>>> = const { RefCell::new(None) };
}

/// Drops decoded pictures when the page is left.
pub(super) fn release(cx: &mut App) {
    for image in ART.with(|art| art.borrow_mut().clear()) {
        cx.drop_image(image, None);
    }
}

/// Whether the card can show a picture: a screenshot or an icon over https.
pub(super) fn has_picture(project: &UniverseProject) -> bool {
    pictured(&project.screenshot) || pictured(&project.icon)
}

fn pictured(url: &str) -> bool {
    url.trim().starts_with("https://")
}

/// Banner height for a card of this width.
fn banner_height(width: f32) -> f32 {
    (width * BANNER_RATIO).round()
}

/// Shared height of every project card at this card width.
pub(super) fn card_height(width: f32) -> f32 {
    banner_height(width) + CARD_BODY_H_PX
}

/// A project's search text: name, description, category and repository,
/// lowercased (built once per catalog load, not per frame).
pub(super) fn haystack(project: &UniverseProject) -> String {
    format!(
        "{} {} {} {}",
        project.name, project.description, project.category, project.repo_url
    )
    .to_lowercase()
}

/// The category chips for `projects`: sorted, each category once.
pub(super) fn categories(projects: &[UniverseProject]) -> Vec<String> {
    let mut categories: Vec<String> = projects.iter().map(|p| p.category.clone()).collect();
    categories.sort_by_key(|name| name.to_lowercase());
    categories.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    categories
}

/// Whether a project matches every (lowercased) search term, the category
/// chip and the picture filter. `hay` is its [`haystack`].
pub(super) fn matches_terms(
    project: &UniverseProject,
    hay: &str,
    terms: &[String],
    category: &str,
    pictures_only: bool,
) -> bool {
    if pictures_only && !has_picture(project) {
        return false;
    }
    if !category.is_empty() && !project.category.eq_ignore_ascii_case(category) {
        return false;
    }
    terms.iter().all(|term| hay.contains(term.as_str()))
}

/// The lowercased words of a search.
pub(super) fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Whether a project matches every search term, the category chip, and the picture filter.
#[cfg(test)]
pub(super) fn matches(
    project: &UniverseProject,
    query: &str,
    category: &str,
    pictures_only: bool,
) -> bool {
    matches_terms(project, &haystack(project), &terms(query), category, pictures_only)
}

/// Where an element drawn at `drawn_y` (window coordinates) sits in a scroll
/// area's content: the area starts at `area_y`, and its content is shifted
/// by `offset_y` (zero at the top, negative once scrolled down).
pub(super) fn grid_top(drawn_y: f32, area_y: f32, offset_y: f32) -> f32 {
    drawn_y - (area_y + offset_y)
}

/// The rows of a grid to build: the ones that overlap the viewport, plus
/// [`OVERSCAN_ROWS`] either side. `grid_top` is the grid's place in the
/// scrolled content (`None` before it was first drawn), `scrolled` how far
/// the page is scrolled down, `viewport_h` the visible height and `row_h`
/// one row and its gap.
///
/// The offset may be stale: when a filter shortened the page since the last
/// layout, GPUI clamps it only during this frame's layout. So it is clamped
/// here first to the furthest the grid (`grid_h` tall) can be scrolled,
/// which keeps its last rows built instead of an empty range.
pub(super) fn visible_rows(
    grid_top: Option<f32>,
    scrolled: f32,
    viewport_h: f32,
    row_h: f32,
    grid_h: f32,
    rows: usize,
) -> std::ops::Range<usize> {
    let Some(top) = grid_top.filter(|_| row_h > 0.0 && viewport_h > 0.0) else {
        return 0..rows.min(FIRST_FRAME_ROWS);
    };
    let scrolled = scrolled.min((top + grid_h - viewport_h).max(0.0));
    let from = ((scrolled - top) / row_h).floor().max(0.0) as usize;
    let to = ((scrolled + viewport_h - top) / row_h).ceil().max(0.0) as usize;
    let first = from.saturating_sub(OVERSCAN_ROWS).min(rows);
    let last = to.saturating_add(OVERSCAN_ROWS).min(rows).max(first);
    first..last
}

/// The cards to build for a row range: `[first, last)` into the `len`
/// projects shown, both clamped so the slice is always valid.
pub(super) fn item_span(rows: &std::ops::Range<usize>, cols: usize, len: usize) -> (usize, usize) {
    let last = rows.end.saturating_mul(cols).min(len);
    let first = rows.start.saturating_mul(cols).min(last);
    (first, last)
}

impl StudioView {
    /// Forgets the catalog visit (the page was left, hidden, or its plugin
    /// turned off): late catalog results are rejected by generation, and the
    /// decoded pictures, queue and pending retries are released once the
    /// frame ends. Downloads still running finish into nothing.
    pub(super) fn universe_reset(&mut self, cx: &mut Context<Self>) {
        if !self.universe.started && self.universe.projects.is_empty() {
            return;
        }
        let generation = self.universe.generation.wrapping_add(1);
        self.universe = Universe {
            generation,
            ..Universe::default()
        };
        cx.defer(release);
    }

    fn universe_prime(&mut self, cx: &mut Context<Self>) {
        if self.universe.started {
            return;
        }
        self.universe.started = true;
        UNIVERSE_VIEW.with(|view| *view.borrow_mut() = Some(cx.entity().downgrade()));
        self.universe.loading = true;
        self.universe.generation = self.universe.generation.wrapping_add(1);
        let generation = self.universe.generation;
        let task = cx
            .background_executor()
            .spawn(async move { studio_feed::universe() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |studio, cx| {
                if studio.universe.generation != generation {
                    return;
                }
                studio.universe.loading = false;
                match result {
                    Ok(projects) => {
                        studio.universe.hay = projects.iter().map(haystack).collect();
                        studio.universe.categories = categories(&projects);
                        studio.universe.projects = projects;
                        studio.universe.error = None;
                    }
                    Err(error) => studio.universe.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn universe_search(&mut self, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some(field) = &self.universe.search {
            return field.clone();
        }
        let this = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                String::new(),
                t("Search GPUI projects…"),
                true,
                Rc::new(move |value: String, _, cx| {
                    let _ = this.update(cx, |studio, cx| {
                        studio.universe.query = value;
                        cx.notify();
                    });
                }),
                cx,
            )
            .bare()
        });
        self.universe.search = Some(field.clone());
        field
    }

    /// The GPUI Universe catalog, or the plugin's offer while it is off.
    pub(super) fn universe_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = cx
            .try_global::<mandara_plugins::PluginRegistry>()
            .is_none_or(|r| r.is_enabled(mandara_ui::plugins::gpui_universe::ID, &cfg.plugins));
        if !on {
            self.universe_reset(cx);
            return self.plugin_gate(mandara_ui::plugins::gpui_universe::ID, &GATE, p, window, cx);
        }
        self.universe_prime(cx);
        ART.with(|art| art.borrow_mut().next_frame());
        let search = self.universe_search(cx);
        let categories = self.universe.categories.clone();
        let current = self.universe.category.clone();
        let terms = terms(&self.universe.query);
        let pictures_only = self.universe.with_picture;
        let shown: Vec<&UniverseProject> = self
            .universe
            .projects
            .iter()
            .zip(&self.universe.hay)
            .filter(|(project, hay)| matches_terms(project, hay, &terms, &current, pictures_only))
            .map(|(project, _)| project)
            .collect();
        let column = self.page.column_w;

        let chips = std::iter::once(String::new())
            .chain(categories)
            .map(|category| {
                let active = current == category || (category.is_empty() && current.is_empty());
                let label = if category.is_empty() {
                    t("All").to_string()
                } else {
                    category.clone()
                };
                let chosen = category.clone();
                div()
                    .id(SharedString::from(format!("universe-cat-{label}")))
                    .h(px(CHIP_H_PX))
                    .px(px(SPACE_12_PX))
                    .rounded_full()
                    .row()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(TEXT_12_5_PX))
                    .when(active, |el| {
                        el.bg(p.surface_container_high.hsla())
                            .text_color(p.on_surface.hsla())
                    })
                    .when(!active, |el| {
                        el.text_color(p.on_surface_variant.hsla())
                            .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_6).hsla()))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.universe.category = chosen.clone();
                        cx.notify();
                    }))
            });

        let header = div()
            .clipped_card_surface(RADIUS_20_PX, Fill(p.surface_container, None), Vec::new(), p)
            .p(px(SPACE_16_PX))
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .child(icon("globe", ICON_22_PX, p.primary))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(DIM_220_PX))
                            .row()
                            .flex_col()
                            .gap(px(SPACE_3_PX))
                            .child(
                                div()
                                    .text_size(px(TEXT_18_PX))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("GPUI Universe")),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_12_5_PX))
                                    .text_color(p.on_surface_variant.hsla())
                                    .child(t("Apps and libraries built with GPUI")),
                            ),
                    )
                    .child(
                        store_page::pill(
                            "universe-source",
                            Some("github"),
                            t("Open the awesome GPUI list"),
                            Tone::Glass,
                            ButtonSize::Small,
                            p,
                        )
                        .on_click(|_, _, _| {
                            open_url("https://github.com/zed-industries/awesome-gpui".into());
                        }),
                    ),
            )
            .child(
                div()
                    .h(px(SEARCH_H_PX))
                    .px(px(SPACE_12_PX))
                    .rounded(px(RADIUS_14_PX))
                    .bg(p.on_surface.with_alpha(ALPHA_5).hsla())
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(icon("search", ICON_14_PX, p.on_surface_variant))
                    .child(search),
            )
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .gap(px(SPACE_6_PX))
                    .child(
                        div()
                            .id("universe-with-picture")
                            .h(px(CHIP_H_PX))
                            .px(px(SPACE_12_PX))
                            .rounded_full()
                            .row()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(TEXT_12_5_PX))
                            .when(pictures_only, |el| {
                                el.bg(p.surface_container_high.hsla())
                                    .text_color(p.on_surface.hsla())
                            })
                            .when(!pictures_only, |el| {
                                el.text_color(p.on_surface_variant.hsla())
                                    .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_6).hsla()))
                            })
                            .child(t("With a picture"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.universe.with_picture = !this.universe.with_picture;
                                cx.notify();
                            })),
                    )
                    .children(chips),
            );

        let body = if self.universe.loading && self.universe.projects.is_empty() {
            div()
                .text_size(px(TEXT_13_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(t("Loading GPUI projects…"))
                .into_any_element()
        } else if self.universe.projects.is_empty() {
            let message = self
                .universe
                .error
                .clone()
                .unwrap_or_else(|| t("Couldn't load GPUI projects").into());
            div()
                .row()
                .items_center()
                .gap(px(SPACE_12_PX))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(TEXT_13_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .child(message),
                )
                .child(
                    store_page::pill(
                        "universe-retry",
                        Some("refresh"),
                        t("Retry"),
                        Tone::Glass,
                        ButtonSize::Small,
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.universe.started = false;
                        this.universe_prime(cx);
                        cx.notify();
                    })),
                )
                .into_any_element()
        } else if shown.is_empty() {
            div()
                .text_size(px(TEXT_13_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(if pictures_only {
                    t("No projects with a picture match this search")
                } else {
                    t("No projects match this search")
                })
                .into_any_element()
        } else {
            let fit = grid::fit(column, CARD_GRID);
            let cols = fit.cols.max(1);
            let rows = shown.len().div_ceil(cols);
            let row_h = card_height(fit.card_w) + fit.gap;
            let grid_h = (rows as f32 * row_h - fit.gap).max(0.0);
            let scroll = &self.content_scroll;
            let viewport_h = f32::from(scroll.bounds().size.height);
            let scrolled = -f32::from(scroll.offset().y);
            let range = visible_rows(
                self.universe.grid_top.get(),
                scrolled,
                viewport_h,
                row_h,
                grid_h,
                rows,
            );
            let (first, last) = item_span(&range, cols, shown.len());
            // Only the rows on screen (and a few either side) are built:
            // every card is the same height, so the rest is empty space.
            let cards = shown[first..last]
                .iter()
                .enumerate()
                .map(|(offset, project)| project_card(first + offset, project, fit.card_w, p));
            let measured = self.universe.grid_top.clone();
            let handle = self.content_scroll.clone();
            let view = cx.entity().downgrade();
            // The rows above were picked from the scroll offset before this
            // frame's layout. When layout moved the grid or clamped the
            // offset (a filter shortened the page), the rows built are not
            // the rows on screen: build them again next frame. Notifying
            // during prepaint is ignored, so it waits for the frame's end.
            let picked = (range.clone(), scrolled, viewport_h);
            let measure = canvas(
                move |bounds, window, _| {
                    let top = grid_top(
                        f32::from(bounds.origin.y),
                        f32::from(handle.bounds().origin.y),
                        f32::from(handle.offset().y),
                    );
                    let moved = measured.get().is_none_or(|old| (old - top).abs() > MEASURE_EPSILON_PX);
                    if moved {
                        measured.set(Some(top));
                    }
                    let now_scrolled = -f32::from(handle.offset().y);
                    let now_viewport = f32::from(handle.bounds().size.height);
                    let (range, scrolled, viewport_h) = &picked;
                    let resized = (now_viewport - viewport_h).abs() > MEASURE_EPSILON_PX;
                    let clamped = (now_scrolled - scrolled).abs() > MEASURE_EPSILON_PX
                        && visible_rows(Some(top), now_scrolled, now_viewport, row_h, grid_h, rows) != *range;
                    let stale = moved || resized || clamped;
                    if stale {
                        let view = view.clone();
                        window.on_next_frame(move |_, cx| {
                            let _ = view.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full();
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_12_PX))
                .child(
                    div()
                        .text_size(px(TEXT_12_5_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .font_features(mandara_ui::fonts::tabular_nums())
                        .child(tf(
                            "{count} projects",
                            &[("count", &shown.len().to_string())],
                        )),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(grid_h))
                        .pt(px(range.start as f32 * row_h))
                        .child(fit.render(cards))
                        .child(measure),
                )
                .into_any_element()
        };

        div()
            .row()
            .flex_col()
            .gap(px(SPACE_20_PX))
            .child(header)
            .child(body)
            .into_any_element()
    }
}

fn project_card(
    index: usize,
    project: &UniverseProject,
    width: f32,
    p: &MandaraPalette,
) -> AnyElement {
    let banner_h = banner_height(width);
    let card_h = card_height(width);
    // The screenshot, else (missing, or failing to load) the icon.
    let banner_urls = [project.screenshot.as_str(), project.icon.as_str()];
    let repo = project.repo_url.clone();
    let site = project.website_url.clone();
    let issues = studio_feed::issues_url(&project.repo_url);
    let mut buttons = Vec::new();
    if repo.starts_with("https://") {
        let href = repo.clone();
        buttons.push(
            action_button(
                SharedString::from(format!("universe-repo-{index}")),
                "github",
                t("Visit repository"),
                p,
            )
            .on_click(move |_, _, _| open_url(href.clone()))
            .into_any_element(),
        );
    }
    if let Some(href) = issues {
        buttons.push(
            action_button(
                SharedString::from(format!("universe-issue-{index}")),
                "alert",
                t("File an issue"),
                p,
            )
            .on_click(move |_, _, _| open_url(href.clone()))
            .into_any_element(),
        );
    }
    if site.starts_with("https://") {
        let href = site.clone();
        buttons.push(
            action_button(
                SharedString::from(format!("universe-site-{index}")),
                "external",
                t("Visit website"),
                p,
            )
            .on_click(move |_, _, _| open_url(href.clone()))
            .into_any_element(),
        );
    }
    let actions = action_rows(buttons);
    div()
        .w(px(width))
        .h(px(card_h))
        .flex_none()
        .overflow_hidden()
        .clipped_card_surface(RADIUS_20_PX, Fill(p.surface_container, None), Vec::new(), p)
        .row()
        .flex_col()
        .child(picture(
            &banner_urls,
            width,
            banner_h,
            BANNER_DECODE_PX,
            p,
            &project.name,
        ))
        .child(
            div()
                .h(px(CARD_BODY_H_PX))
                .p(px(SPACE_14_PX))
                .row()
                .flex_col()
                .gap(px(SPACE_8_PX))
                .overflow_hidden()
                .child(
                    div()
                        .h(px(ICON_PX))
                        .flex_none()
                        .overflow_hidden()
                        .row()
                        .items_center()
                        .gap(px(SPACE_10_PX))
                        .child(picture(
                            &[project.icon.as_str()],
                            ICON_PX,
                            ICON_PX,
                            72,
                            p,
                            &project.name,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .row()
                                .flex_col()
                                .gap(px(SPACE_3_PX))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_14_PX))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(project.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_11_5_PX))
                                        .text_color(p.primary.hsla())
                                        .child(project.category.clone()),
                                ),
                        ),
                )
                .child(
                    div()
                        .h(px(LEADING_19_PX * DESCRIPTION_LINES as f32))
                        .flex_none()
                        .overflow_hidden()
                        .text_size(px(TEXT_12_5_PX))
                        .line_height(px(LEADING_19_PX))
                        .text_color(p.on_surface.with_alpha(ALPHA_85).hsla())
                        .line_clamp(DESCRIPTION_LINES)
                        .text_ellipsis()
                        .child(mandara_ui::bidi::paragraph(project.description.clone())),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .h(px(ACTION_BLOCK_H_PX))
                        .w_full()
                        .flex_none()
                        .overflow_hidden()
                        .row()
                        .flex_col()
                        .justify_end()
                        .child(actions),
                ),
        )
        .into_any_element()
}

/// A card action that spans the card and keeps a long label inside the pill.
fn action_button(
    id: SharedString,
    glyph: &'static str,
    label: impl Into<SharedString>,
    p: &MandaraPalette,
) -> gpui::Stateful<gpui::Div> {
    store_page::pill(id, Some(glyph), label, Tone::Glass, ButtonSize::Small, p)
        .w_full()
        .min_w(px(0.0))
        .max_w_full()
        .overflow_hidden()
}

/// Each action takes its own full-width row, pinned to the bottom of the reserved block.
fn action_rows(buttons: Vec<AnyElement>) -> gpui::Div {
    let mut rows = div()
        .w_full()
        .row()
        .flex_col()
        .gap(px(SPACE_6_PX))
        .overflow_hidden();
    for button in buttons.into_iter().take(ACTION_ROWS) {
        rows = rows.child(
            div()
                .w_full()
                .min_w(px(0.0))
                .h(px(ACTION_ROW_H_PX))
                .flex_none()
                .overflow_hidden()
                .row()
                .child(button),
        );
    }
    rows
}

/// The first of `urls` that hasn't been given up on: a picture the card
/// can draw, or the one to ask for while the placeholder shows.
fn pick<'a>(urls: &[&'a str], decode_w: u32, now: Instant) -> Option<(&'a str, Option<Arc<RenderImage>>)> {
    ART.with(|art| {
        let art = art.borrow();
        urls.iter().map(|url| url.trim()).filter(|url| pictured(url)).find_map(|url| match art.shown(&art_key(url, decode_w), now) {
            Shown::Ready(image) => Some((url, Some(image))),
            Shown::Pending => Some((url, None)),
            Shown::Gone => None,
        })
    })
}

fn art_key(url: &str, decode_w: u32) -> String {
    format!("{url}|{decode_w}")
}

fn picture(urls: &[&str], w: f32, h: f32, decode_w: u32, p: &MandaraPalette, name: &str) -> AnyElement {
    let letter = name
        .chars()
        .next()
        .unwrap_or('G')
        .to_uppercase()
        .to_string();
    let fallback = div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(p.primary.with_alpha(ALPHA_12).hsla())
        .text_color(p.primary.hsla())
        .child(letter)
        .into_any_element();
    let Some((url, ready)) = pick(urls, decode_w, Instant::now()) else {
        return div()
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .child(fallback)
            .into_any_element();
    };
    let content = match ready {
        Some(image) => img(ImageSource::Render(image))
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => fallback,
    };
    let job = Job {
        key: art_key(url, decode_w),
        url: url.to_string(),
        w: decode_w,
        h: ((decode_w as f32) * (h / w.max(1.0))).round().max(1.0) as u32,
    };
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .child(content)
        .child(
            canvas(
                move |bounds, window, cx| want_art(job, bounds, window, cx),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

/// A picture is drawn: keep it fresh in the cache, and ask for it when it
/// is on screen and not loaded.
fn want_art(job: Job, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    if !bounds.intersects(&window.content_mask().bounds) {
        return;
    }
    let queued = ART.with(|art| art.borrow_mut().want(job, Instant::now()));
    if queued {
        pump(cx);
    }
}

/// Starts queued downloads while fewer than the limit run.
fn pump(cx: &mut App) {
    while let Some((job, visit)) = ART.with(|art| {
        let mut art = art.borrow_mut();
        let visit = art.visit;
        art.next_job().map(|job| (job, visit))
    }) {
        let Job { key, url, w, h } = job;
        let task = cx.background_executor().spawn(async move {
            match studio_feed::image_bytes(&url) {
                Err(_) => Outcome::Unreachable,
                Ok(bytes) => match mandara_ui::plugin_art::bytes_thumb(&bytes, w, h) {
                    Some(image) => {
                        let size = image.size(0);
                        let bytes = size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4;
                        Outcome::Decoded(image, bytes)
                    }
                    None => Outcome::Undecodable,
                },
            }
        });
        let view = UNIVERSE_VIEW.with(|view| view.borrow().clone());
        cx.spawn(async move |cx| {
            let outcome = task.await;
            let retry_at = cx.update(|cx| {
                let now = Instant::now();
                let (freed, retry_at) = ART.with(|art| {
                    let mut art = art.borrow_mut();
                    let freed = art.finish(&key, visit, outcome, now);
                    (freed, art.retry_at(&key, visit))
                });
                for image in freed {
                    cx.drop_image(image, None);
                }
                pump(cx);
                if let Some(view) = &view {
                    let _ = view.update(cx, |_, cx| cx.notify());
                }
                retry_at
            });
            // A failed picture is skipped while it waits for its next try,
            // so nothing on the page asks for it again: wake the page when
            // the wait ends. A visit released meanwhile skips the wake.
            let (Some(at), Some(view)) = (retry_at, view) else {
                return;
            };
            cx.background_executor()
                .timer(at.saturating_duration_since(Instant::now()))
                .await;
            cx.update(|cx| {
                if ART.with(|art| art.borrow().visit) == visit {
                    let _ = view.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
}

fn open_url(url: String) {
    std::thread::spawn(move || {
        if let Err(err) = mandara_services::session::open_uri(&url) {
            tracing::warn!("opening {url}: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> UniverseProject {
        UniverseProject {
            name: "GitComet".into(),
            category: "Apps".into(),
            repo_url: "https://github.com/Auto-Explore/GitComet".into(),
            website_url: String::new(),
            icon: String::new(),
            screenshot: String::new(),
            description: "Git interface".into(),
        }
    }

    #[test]
    fn search_matches_name_description_and_category() {
        let project = sample();
        assert!(matches(&project, "", "", false));
        assert!(matches(&project, "git", "Apps", false));
        assert!(matches(&project, "INTERFACE", "", false));
        assert!(!matches(&project, "git", "Libraries", false));
        assert!(!matches(&project, "weather", "", false));
        assert!(!matches(&project, "", "", true));
    }

    #[test]
    fn picture_filter_keeps_https_screenshots_and_icons() {
        let mut project = sample();
        assert!(!has_picture(&project));
        project.screenshot = " https://example.com/shot.png ".into();
        assert!(has_picture(&project));
        assert!(matches(&project, "", "", true));
        project.screenshot.clear();
        project.icon = "https://example.com/icon.png".into();
        assert!(has_picture(&project));
        project.icon = "http://example.com/icon.png".into();
        assert!(!has_picture(&project));
        project.icon = "https://example.com/icon.png".into();
        project.screenshot = "not-a-url".into();
        assert!(has_picture(&project));
    }

    #[test]
    fn only_rows_near_the_viewport_are_built() {
        let grid = |rows: usize| rows as f32 * 300.0;
        // Before the grid was measured: a screenful from the top.
        assert_eq!(visible_rows(None, 0.0, 800.0, 300.0, grid(40), 40), 0..FIRST_FRAME_ROWS);
        assert_eq!(visible_rows(None, 0.0, 800.0, 300.0, grid(2), 2), 0..2);
        // The grid starts 400 px down the page; rows are 300 px.
        assert_eq!(visible_rows(Some(400.0), 0.0, 800.0, 300.0, grid(40), 40), 0..4);
        // Scrolled to row 10: rows 10..13 are on screen, two more each side.
        assert_eq!(visible_rows(Some(400.0), 3400.0, 800.0, 300.0, grid(40), 40), 8..15);
        // Near the end the range stops at the last row.
        assert_eq!(visible_rows(Some(400.0), 11000.0, 800.0, 300.0, grid(40), 40), 33..40);
        // Past the furthest scroll (11,600 px): read as the furthest.
        assert_eq!(visible_rows(Some(400.0), 12000.0, 800.0, 300.0, grid(40), 40), 35..40);
    }

    #[test]
    fn a_filter_that_shortens_the_page_keeps_its_last_rows_built() {
        // Deep in a long list, a search leaves three rows (the offset is
        // clamped by GPUI only during this frame's layout).
        let range = visible_rows(Some(400.0), 50000.0, 800.0, 300.0, 900.0, 3);
        assert_eq!(range, 0..3, "the rows that will be on screen, not an empty range");
        // Five projects in two columns: the partly filled last row is kept.
        assert_eq!(item_span(&range, 2, 5), (0, 5));
        // Even a range past the list never makes an invalid slice.
        assert_eq!(item_span(&(3..3), 2, 5), (5, 5));
        assert_eq!(item_span(&(3..4), 2, 5), (5, 5));
        assert_eq!(item_span(&(1..3), 2, 5), (2, 5));
    }

    #[test]
    fn the_grid_keeps_its_place_in_the_content_while_scrolling() {
        // The scroll area starts 80 px down the window; the grid 400 px
        // into its content.
        assert_eq!(grid_top(480.0, 80.0, 0.0), 400.0);
        // Scrolled down 300 px: drawn 300 px higher, same place in the content.
        assert_eq!(grid_top(180.0, 80.0, -300.0), 400.0);
    }

    #[test]
    fn search_text_is_built_once_and_lowercased() {
        let project = sample();
        let hay = haystack(&project);
        assert_eq!(hay, hay.to_lowercase());
        assert!(matches_terms(&project, &hay, &terms("GIT Interface"), "", false));
        assert_eq!(categories(&[sample(), sample()]), vec!["Apps".to_string()]);
    }

    #[test]
    fn picture_filter_starts_on() {
        assert!(Universe::default().with_picture);
    }

    #[test]
    fn cards_share_one_height_at_a_given_width() {
        let narrow = card_height(260.0);
        let wide = card_height(380.0);
        assert_eq!(narrow, card_height(260.0));
        assert_eq!(wide, card_height(380.0));
        assert!(wide > narrow);
        assert_eq!(wide - narrow, banner_height(380.0) - banner_height(260.0));
        assert_eq!(card_height(260.0) - banner_height(260.0), CARD_BODY_H_PX);
    }

    #[test]
    fn action_block_holds_two_or_three_full_width_rows() {
        assert_eq!(ACTION_ROWS, 3);
        assert_eq!(ACTION_BLOCK_H_PX, ACTION_ROW_H_PX * 3.0 + SPACE_6_PX * 2.0);
    }
}
