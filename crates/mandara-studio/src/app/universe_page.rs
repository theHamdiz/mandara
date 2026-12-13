//! Studio → GPUI Universe: apps and libraries from awesome-gpui, laid out
//! like the plugin store. The catalog and every picture load off the UI
//! thread, and pictures decode at the size they are drawn.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, FontWeight, ImageSource,
    InteractiveElement, IntoElement, ObjectFit, ParentElement, Pixels, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, WeakEntity, Window, canvas, div, img, px,
};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::studio_feed::{self, UniverseProject};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::surfaces::{CardSurface as _, Fill};
use mandara_ui::icons::icon;

use super::store_page::{self, ButtonSize, Tone};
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
/// Decoded pictures kept while the page is open.
const ART_BUDGET_BYTES: usize = 16 * 1024 * 1024;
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

/// Page state, kept only while Studio is open.
pub(super) struct Universe {
    pub projects: Vec<UniverseProject>,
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

enum Art {
    Loading,
    Ready(Arc<RenderImage>),
    Missing,
}

thread_local! {
    static ART: RefCell<HashMap<String, Art>> = RefCell::default();
    static ART_BYTES: RefCell<usize> = const { RefCell::new(0) };
    static UNIVERSE_VIEW: RefCell<Option<WeakEntity<StudioView>>> = const { RefCell::new(None) };
    static ART_VISIT: RefCell<u64> = const { RefCell::new(0) };
}

/// Drops decoded pictures when the page is left.
pub(super) fn release(cx: &mut App) {
    let images: Vec<Arc<RenderImage>> = ART.with(|art| {
        art.borrow_mut()
            .drain()
            .filter_map(|(_, slot)| match slot {
                Art::Ready(image) => Some(image),
                Art::Loading | Art::Missing => None,
            })
            .collect()
    });
    ART_BYTES.with(|bytes| *bytes.borrow_mut() = 0);
    ART_VISIT.with(|visit| {
        let mut visit = visit.borrow_mut();
        *visit = visit.wrapping_add(1);
    });
    for image in images {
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

/// Whether a project matches every search term, the category chip, and the picture filter.
pub(super) fn matches(
    project: &UniverseProject,
    query: &str,
    category: &str,
    pictures_only: bool,
) -> bool {
    if pictures_only && !has_picture(project) {
        return false;
    }
    if !category.is_empty() && !project.category.eq_ignore_ascii_case(category) {
        return false;
    }
    let hay = format!(
        "{} {} {} {}",
        project.name, project.description, project.category, project.repo_url
    )
    .to_lowercase();
    query
        .split_whitespace()
        .all(|term| hay.contains(&term.to_lowercase()))
}

impl StudioView {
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

    /// The GPUI Universe catalog.
    pub(super) fn universe_page(
        &mut self,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.universe_prime(cx);
        let search = self.universe_search(cx);
        let mut categories: Vec<String> = self
            .universe
            .projects
            .iter()
            .map(|project| project.category.clone())
            .collect();
        categories.sort_by_key(|name| name.to_lowercase());
        categories.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let current = self.universe.category.clone();
        let query = self.universe.query.clone();
        let pictures_only = self.universe.with_picture;
        let shown: Vec<&UniverseProject> = self
            .universe
            .projects
            .iter()
            .filter(|project| matches(project, &query, &current, pictures_only))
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
            let cards = shown
                .iter()
                .enumerate()
                .map(|(index, project)| project_card(index, project, fit.card_w, p));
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
                .child(fit.render(cards))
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
    let banner_url = if project.screenshot.is_empty() {
        project.icon.clone()
    } else {
        project.screenshot.clone()
    };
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
            &banner_url,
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
                            &project.icon,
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

fn picture(url: &str, w: f32, h: f32, decode_w: u32, p: &MandaraPalette, name: &str) -> AnyElement {
    let url = url.trim();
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
    if !url.starts_with("https://") {
        return div()
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .child(fallback)
            .into_any_element();
    }
    let key = format!("{url}|{decode_w}");
    let ready = ART.with(|art| match art.borrow().get(&key) {
        Some(Art::Ready(image)) => Some(image.clone()),
        _ => None,
    });
    let content = match ready {
        Some(image) => img(ImageSource::Render(image))
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => fallback,
    };
    let request = url.to_string();
    let slot = key.clone();
    let decode_h = ((decode_w as f32) * (h / w.max(1.0))).round().max(1.0) as u32;
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .child(content)
        .child(
            canvas(
                move |bounds, window, cx| {
                    want_art(
                        slot.clone(),
                        request.clone(),
                        decode_w,
                        decode_h,
                        bounds,
                        window,
                        cx,
                    )
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

fn want_art(
    key: String,
    url: String,
    w: u32,
    h: u32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if !bounds.intersects(&window.content_mask().bounds) {
        return;
    }
    let fresh = ART.with(|art| {
        let mut art = art.borrow_mut();
        if art.contains_key(&key) {
            false
        } else {
            art.insert(key.clone(), Art::Loading);
            true
        }
    });
    if !fresh {
        return;
    }
    let task = cx.background_executor().spawn(async move {
        let bytes = studio_feed::image_bytes(&url).ok()?;
        mandara_ui::plugin_art::bytes_thumb(&bytes, w, h)
    });
    let view = UNIVERSE_VIEW.with(|view| view.borrow().clone());
    let visit = ART_VISIT.with(|visit| *visit.borrow());
    cx.spawn(async move |cx| {
        let image = task.await;
        if ART_VISIT.with(|current| *current.borrow()) != visit {
            return;
        }
        ART.with(|art| {
            let mut art = art.borrow_mut();
            if !art.contains_key(&key) {
                return;
            }
            let bytes = image.as_ref().map_or(0, |img| {
                let size = img.size(0);
                size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
            });
            let over = ART_BYTES.with(|total| {
                let mut total = total.borrow_mut();
                *total = total.saturating_add(bytes);
                *total > ART_BUDGET_BYTES
            });
            art.insert(
                key,
                if over {
                    Art::Missing
                } else {
                    image.map_or(Art::Missing, Art::Ready)
                },
            );
        });
        if let Some(view) = view {
            let _ = view.update(cx, |_, cx| cx.notify());
        }
    })
    .detach();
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
