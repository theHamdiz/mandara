//! Imported app templates and the user's own template document. The page
//! belongs to the App templates plugin: while it is off the page offers
//! it, loads no catalog and keeps no template state (released the moment
//! it goes off, `plugin_release`).

mod native;
mod review;
mod layout;

use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, FocusHandle, IntoElement, ParentElement,
    SharedString, InteractiveElement as _, StatefulInteractiveElement as _, Styled, Task, Window, div, px,
};
use mandara_config::ShellConfig;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk};
use mandara_services::app_themes::{catalog::Entry, jobs, manifest::Manifest, paths::Locations};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::StudioView;
use super::choice;
use crate::{text_field::TextField, tokens::*};

fn button(id: impl Into<SharedString>, icon: &'static str, label: impl Into<SharedString>, filled: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let focus = if filled { p.on_primary } else { p.primary }.hsla();
    super::compositor_page::button(id, icon, label, filled, p)
        .focusable()
        .tab_index(0)
        .focus(move |style| style.border_2().border_color(focus))
}

fn parse_shell_export(
    response: Result<serde_json::Value, crate::perf::QueryError>,
    nested_result: bool,
) -> Result<Option<Arc<mandara_services::app_themes::apply::Report>>, String> {
    match response {
        Ok(value) => {
            let payload = if nested_result {
                value.get("result").cloned().unwrap_or(value)
            } else {
                value
            };
            let report: mandara_services::app_themes::apply::Report =
                serde_json::from_value(payload).map_err(|error| error.to_string())?;
            Ok(Some(Arc::new(report)))
        }
        Err(crate::perf::QueryError::Unavailable(_)) => Ok(None),
        Err(crate::perf::QueryError::Failed(error)) => Err(error),
    }
}

fn format_report_errors(report: &mandara_services::app_themes::apply::Report) -> Option<String> {
    (!report.errors.is_empty()).then(|| {
        report
            .errors
            .iter()
            .map(|(id, error)| format!("{id}: {error}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub(super) async fn request_shell_export(
    query: Option<crate::perf::ShellQuery>,
    arguments: Vec<String>,
    nested_result: bool,
) -> Result<Option<Arc<mandara_services::app_themes::apply::Report>>, String> {
    let Some(query) = query else {
        return Ok(None);
    };
    let response = mandara_services::runtime::unblock(move || (query.0)(arguments)).await;
    parse_shell_export(response, nested_result)
}

/// Waits for the edits made just now to reach the running shell, which
/// applies its own settings. `None` once it has turned one down: Studio
/// then exports with the settings it has, as it does when no shell runs.
pub(super) async fn shell_with_edits(query: Option<crate::perf::ShellQuery>, cx: &mut gpui::AsyncApp) -> Option<crate::perf::ShellQuery> {
    let taken = cx.update(mandara_ui::state::edits_delivered).await;
    query.filter(|_| taken)
}

struct Job {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// One catalog entry and everything its card shows, worked out once when the
/// catalog loads so drawing and scrolling the grid computes no text.
struct Row {
    entry: Arc<Entry>,
    qualified: String,
    search: String,
    name: SharedString,
    aliases: SharedString,
    /// The source and category line.
    meta: SharedString,
    /// The category chip it belongs to (empty: Other).
    category: String,
    /// [`normalized_id`] of the id and of the name.
    local_keys: [String; 2],
    switch_id: SharedString,
    update_id: SharedString,
    review_id: SharedString,
}

impl Row {
    fn new(entry: Entry) -> Self {
        let aliases = entry.aliases.join(" · ");
        let search = format!("{} {} {} {} {aliases}", entry.name, entry.id, entry.source, entry.category).to_lowercase();
        let qualified = entry.qualified_id();
        Self {
            search,
            name: entry.name.clone().into(),
            aliases: aliases.into(),
            meta: format!("{} · {}", entry.source, entry.category).into(),
            category: entry.category.trim().to_string(),
            local_keys: [normalized_id(&entry.id), normalized_id(&entry.name)],
            switch_id: format!("app-template-switch-{qualified}").into(),
            update_id: format!("app-template-update-{qualified}").into(),
            review_id: format!("app-template-review-{qualified}").into(),
            qualified,
            entry: Arc::new(entry),
        }
    }
}

/// Keep catalog cards aligned with Studio's compact app tiles.
const TEMPLATE_CARD_MIN_PX: f32 = 200.0;
const TEMPLATE_CARD_MAX_PX: f32 = 320.0;
/// The catalog grid's gap between cards.
const TEMPLATE_CARD_GAP_PX: f32 = SPACE_8_PX;
/// Padding inside a catalog card.
const CARD_PAD_PX: f32 = SPACE_12_PX;
/// The name line, as tall as the switch beside it.
const CARD_HEAD_H_PX: f32 = DIM_24_PX;
/// The apps line and the source line under the name.
const CARD_LINE_H_PX: f32 = LEADING_16_PX;
/// Room for a one-pixel border on either side, the same on every card.
const CARD_EDGE_PX: f32 = 2.0;
/// Every catalog card is this tall, whatever its text: one line each for
/// the name, the apps it themes and its source (longer text ends in an
/// ellipsis), then the action. Equal cards keep the rows straight and let
/// the grid build only the rows on screen.
const TEMPLATE_CARD_H_PX: f32 = CARD_PAD_PX * 2.0
    + CARD_HEAD_H_PX
    + (SPACE_8_PX + CARD_LINE_H_PX) * 2.0
    + SPACE_8_PX
    + DIM_34_PX
    + CARD_EDGE_PX;

fn category_label(category: &str) -> SharedString {
    let mut chars = category.chars();
    match chars.next() {
        Some(first) => SharedString::from(format!("{}{}", first.to_uppercase(), chars.as_str())),
        None => t("Other").into(),
    }
}

fn normalized_id(value: &str) -> String {
    value.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// A catalog entry already provided by a disabled user template has no remote
/// files to install; opening it there is the only sensible action. An enabled
/// catalog entry keeps its own disable and update controls. `locals` are the
/// user templates' [`normalized_id`]s.
fn has_local_template(enabled: &[String], locals: &[String], row: &Row) -> bool {
    !enabled.contains(&row.qualified) && locals.iter().any(|local| row.local_keys.contains(local))
}

/// The catalog as filtered for the page: which rows have a card, and the
/// category chips, worked out when the catalog, the search, the chosen
/// category or the user's templates change, not on every frame. It holds
/// row numbers only: the rows stay owned by [`Templates`].
#[derive(Default)]
struct Shown {
    /// The catalog it was worked out from (its address and length, never a
    /// reference to it), so replaced rows are never read through old row
    /// numbers.
    catalog: (usize, usize),
    /// The language, enabled templates and user template names it was
    /// worked out for.
    lang: mandara_i18n::Lang,
    enabled: Vec<String>,
    user: Vec<String>,
    /// Rows with a card, in catalog order.
    cards: Rc<[usize]>,
    /// Each category of the rows offered (search aside): its key (empty:
    /// Other), its chip's id and label, sorted with Other last.
    categories: Rc<[(SharedString, SharedString, SharedString)]>,
}

impl Shown {
    fn build(rows: &Arc<[Row]>, app: &mandara_config::app_themes::AppThemesConfig, terms: &[String], category: Option<&str>) -> Self {
        let locals: Vec<String> = app.user.keys().map(|key| normalized_id(key)).collect();
        let offered = || rows.iter().enumerate().filter(|(_, row)| !has_local_template(&app.enabled, &locals, row));
        let mut categories: Vec<&str> = offered().map(|(_, row)| row.category.as_str()).collect();
        categories.sort_unstable_by(|a, b| (a.is_empty(), a).cmp(&(b.is_empty(), b)));
        categories.dedup();
        Self {
            catalog: identity(rows),
            lang: mandara_i18n::language(),
            enabled: app.enabled.clone(),
            user: app.user.keys().cloned().collect(),
            cards: offered()
                .filter(|(_, row)| matches(row, terms) && category.is_none_or(|selected| row.category == selected))
                .map(|(i, _)| i)
                .collect(),
            categories: categories
                .into_iter()
                .map(|key| (SharedString::from(key.to_string()), format!("app-template-category-{key}").into(), category_label(key)))
                .collect(),
        }
    }

    /// Whether it was worked out for this catalog, language, these enabled
    /// templates and user templates (compared in place: nothing is
    /// allocated per frame).
    fn fits(&self, rows: &Arc<[Row]>, app: &mandara_config::app_themes::AppThemesConfig) -> bool {
        self.catalog == identity(rows) && self.lang == mandara_i18n::language() && self.enabled == app.enabled && self.user.iter().eq(app.user.keys())
    }
}

/// A catalog's address and length: which rows a [`Shown`] numbers.
fn identity(rows: &Arc<[Row]>) -> (usize, usize) {
    (Arc::as_ptr(rows).cast::<Row>() as usize, rows.len())
}

/// The four views of the Templates page. They share one toolbar, so a
/// document is never hidden below a long catalog.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum TemplatesPanel {
    #[default]
    Catalog,
    Native,
    Own,
    Sources,
}

impl TemplatesPanel {
    const ALL: [TemplatesPanel; 4] = [TemplatesPanel::Native, TemplatesPanel::Catalog, TemplatesPanel::Own, TemplatesPanel::Sources];

    fn slug(self) -> &'static str {
        match self {
            TemplatesPanel::Catalog => "catalog",
            TemplatesPanel::Native => "native",
            TemplatesPanel::Own => "own",
            TemplatesPanel::Sources => "sources",
        }
    }

    /// Translation key; [`PageTab::label`] translates it at display time.
    fn title(self) -> &'static str {
        match self {
            TemplatesPanel::Catalog => tk("Browse app templates"),
            TemplatesPanel::Native => tk("Mandara apps"),
            TemplatesPanel::Own => tk("Your templates"),
            TemplatesPanel::Sources => tk("Template sources"),
        }
    }
}

impl super::page_tabs::PageTab for TemplatesPanel {
    fn slug(self) -> &'static str {
        TemplatesPanel::slug(self)
    }
    fn label(self) -> &'static str {
        t(self.title())
    }
    fn icon(self) -> &'static str {
        match self {
            TemplatesPanel::Catalog => "grid",
            TemplatesPanel::Native => "window",
            TemplatesPanel::Own => "note",
            TemplatesPanel::Sources => "globe",
        }
    }
}

#[derive(Default)]
pub(super) struct Templates {
    panel: TemplatesPanel,
    rows: Arc<[Row]>,
    terms: Vec<String>,
    search: Option<Entity<TextField>>,
    editor: Option<Entity<TextField>>,
    sources: Option<Entity<TextField>>,
    job: Option<Job>,
    busy: bool,
    error: Option<String>,
    review: Option<review::Pending>,
    review_focus: Option<FocusHandle>,
    /// The chosen category chip's key (empty: Other).
    category: Option<String>,
    loaded: bool,
    /// The filtered catalog, worked out again only when what it depends on
    /// changes (`None` until then).
    shown: Option<Shown>,
    /// Where the card grid starts in the page's scrolled content, as last
    /// measured (`None` until it has been drawn once).
    grid_top: Rc<std::cell::Cell<Option<f32>>>,
    /// The cards' keyboard focus: handles for the built cards only.
    grid_focus: super::grid::GridFocus,
}

impl Templates {
    /// The cards and category chips for `app`, worked out again only when
    /// the catalog, search, category, language or user templates changed.
    fn shown(&mut self, app: &mandara_config::app_themes::AppThemesConfig) -> &Shown {
        if !self.shown.as_ref().is_some_and(|shown| shown.fits(&self.rows, app)) {
            self.shown = Some(Shown::build(&self.rows, app, &self.terms, self.category.as_deref()));
        }
        self.shown.get_or_insert_with(Shown::default)
    }
}

fn matches(row: &Row, terms: &[String]) -> bool {
    terms.iter().all(|term| row.search.contains(term))
}

/// Your templates and Template sources focus their editor only on click,
/// Enter or Space — never when arrows move onto the tab.
fn focuses_template_field(panel: TemplatesPanel, how: super::page_tabs::TabActivation) -> bool {
    matches!(
        (panel, how),
        (
            TemplatesPanel::Own | TemplatesPanel::Sources,
            super::page_tabs::TabActivation::Activate
        )
    )
}

fn editor_document(cfg: mandara_config::app_themes::AppThemesConfig) -> anyhow::Result<String> {
    let mut document = Manifest {
        templates: cfg.user,
        config: mandara_services::app_themes::manifest::Options {
            custom_colors: cfg.custom_colors,
        },
        ..Default::default()
    };
    if document.templates.is_empty() {
        document.templates = Manifest::parse_user("[templates.example]\nenabled = false\noutput_path = '~/.config/example/colors.css'\ncontent = '''\n:root { --accent: {{ colors.primary.default.hex }}; }\n'''\n")?.templates;
    }
    Ok(toml::to_string_pretty(&document)?)
}

impl StudioView {
    /// App templates was switched off or removed: drop the catalog, its
    /// filtered cards, the editors and any job (dropping it cancels it), and
    /// hand a dropped catalog's pages back to the system. Nothing loads
    /// again while it is off.
    pub(super) fn release_app_templates(&mut self, cx: &mut Context<Self>) {
        let had_catalog = !self.app_templates.rows.is_empty();
        self.app_templates = Default::default();
        // An Apply already sent stops writing too.
        mandara_ui::state::stop_app_theme_exports(cx);
        if had_catalog {
            mandara_services::memory::request_trim();
        }
    }

    /// Entering the Templates page opens the catalog straight away, so there
    /// is no browse step left to discover.
    pub(super) fn enter_templates(&mut self, cx: &mut Context<Self>) {
        let plugins = &mandara_ui::state::config(cx).read(cx).get().plugins;
        if !mandara_ui::plugins::app_templates::on_in(plugins, cx) {
            return;
        }
        if !self.app_templates.loaded {
            self.load_app_templates(false, cx);
        }
        cx.notify();
    }

    fn set_template_panel(
        &mut self,
        panel: TemplatesPanel,
        how: super::page_tabs::TabActivation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.app_templates.panel != panel {
            match panel {
                TemplatesPanel::Native => {}
                TemplatesPanel::Own => {
                    if self.app_templates.editor.is_none() {
                        self.open_template_editor(cx);
                    }
                }
                TemplatesPanel::Sources => {
                    if self.app_templates.sources.is_none() {
                        self.open_template_sources(cx);
                    }
                }
                TemplatesPanel::Catalog => {
                    if !self.app_templates.loaded && !self.app_templates.busy {
                        self.load_app_templates(false, cx);
                    }
                }
            }
            self.app_templates.panel = panel;
        }
        // Outside the change guard so Enter / Space / click on an already-
        // selected Own or Sources tab (after arrowing onto it) still focus.
        self.focus_template_field(panel, how, window, cx);
        cx.notify();
    }

    fn focus_template_field(
        &mut self,
        panel: TemplatesPanel,
        how: super::page_tabs::TabActivation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !focuses_template_field(panel, how) {
            return;
        }
        match panel {
            TemplatesPanel::Own => {
                if self.app_templates.editor.is_none() {
                    self.open_template_editor(cx);
                }
                if let Some(editor) = self.app_templates.editor.clone() {
                    editor.update(cx, |field, cx| field.focus(window, cx));
                }
            }
            TemplatesPanel::Sources => {
                if self.app_templates.sources.is_none() {
                    self.open_template_sources(cx);
                }
                if let Some(field) = self.app_templates.sources.clone() {
                    field.update(cx, |field, cx| field.focus(window, cx));
                }
            }
            TemplatesPanel::Native | TemplatesPanel::Catalog => {}
        }
    }

    /// The page's four views as Studio's underlined page tabs (same bar as
    /// Themes, Desktop and Login screen).
    fn template_panel_bar(&mut self, current: TemplatesPanel, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        super::page_tabs::bar(
            "templates-tabs",
            &TemplatesPanel::ALL,
            current,
            p,
            |view, panel, how, window, cx| view.set_template_panel(panel, how, window, cx),
            window,
            cx,
        )
    }

    /// Clickable category filters keep a large catalog to one short list.
    /// `categories` come from [`Shown`], so drawing them formats nothing.
    fn template_category_bar(&self, categories: &[(SharedString, SharedString, SharedString)], p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let mut items = Vec::with_capacity(categories.len() + 1);
        items.push(choice::ChoiceItem::new(
            SharedString::from("app-template-category-all"),
            t("All"),
            self.app_templates.category.is_none(),
            {
                let view = view.clone();
                move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.app_templates.category = None;
                        this.app_templates.shown = None;
                        cx.notify();
                    });
                }
            },
        ));
        for (key, id, label) in categories {
            let active = self.app_templates.category.as_deref() == Some(key.as_ref());
            let selected = key.clone();
            let view = view.clone();
            items.push(choice::ChoiceItem::new(id.clone(), label.clone(), active, move |_, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.app_templates.category = Some(selected.to_string());
                    this.app_templates.shown = None;
                    cx.notify();
                });
            }));
        }
        choice::segmented(
            choice::Room::beside(self.page.column_w),
            &choice::WIDGET_CHOICE,
            items,
            p,
        )
    }

    pub(super) fn app_templates(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !mandara_ui::plugins::app_templates::on_in(&cfg.plugins, cx) {
            // Off: the page keeps no catalog, editors or jobs (released
            // when it went off); the apps keep the colours already written.
            return self.plugin_gate(mandara_ui::plugins::app_templates::ID, &TEMPLATES_GATE, p, window, cx);
        }
        let panel = self.app_templates.panel;
        let tabs = self.template_panel_bar(panel, p, window, cx);
        let mut content = div().flex().flex_col().gap(px(SPACE_12_PX));
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        // The page's own controls: one grouped inset, hairline between.
        // The whole row is the switch: its title flips it too, one tab stop.
        let hooks_on = cfg.integrations.app_themes.run_hooks;
        let hooks = super::keyboard::key_target(super::keyboard::switch_role(div().id("app-templates-hooks"), t("Run template setup commands"), hooks_on), p)
            .w_full()
            .cursor_pointer()
            .child(
                super::grouped::row(Some("terminal"), t("Run template setup commands"))
                    .caption(t("Imported templates can run app setup commands. Check their instructions before switching them on."))
                    .wrap()
                    .trailing(div().flex_none().child(mandara_ui::plugins::network::switch(hooks_on, p)))
                    .render(self.stack_rows, mono.clone(), p),
            )
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                update_config(cx, |config| {
                    config.integrations.app_themes.run_hooks = !config.integrations.app_themes.run_hooks
                });
            }))
            .into_any_element();
        content = content.child(super::grouped::group(vec![hooks, super::grouped::row(Some("palette"), t("Apply app themes now"))
            .caption(t("Theme changes use installed files without downloading again."))
            .wrap()
            .trailing(
                    button(
                        "app-templates-apply",
                        "check",
                        t("Apply"),
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if this.app_templates.busy {
                            return;
                        }
                        let query = cx.try_global::<crate::perf::ShellQuery>().cloned();
                        let cancel = Arc::new(AtomicBool::new(false));
                        let token = cancel.clone();
                        this.app_templates.busy = true;
                        let task = cx.spawn(async move |view, cx| {
                            let query = shell_with_edits(query, cx).await;
                            let remote = request_shell_export(
                                query,
                                vec!["theme".into(), "export".into()],
                                false,
                            )
                            .await;
                            let error = match remote {
                                Ok(Some(report)) => format_report_errors(&report),
                                Ok(None) => {
                                    let report = cx.update(mandara_ui::state::refresh_app_themes).await;
                                    format_report_errors(&report)
                                }
                                Err(error) => Some(error),
                            };
                            let _ = view.update(cx, |this, cx| {
                                if token.load(Ordering::Acquire) {
                                    return;
                                }
                                this.app_templates.error = error;
                                this.app_templates.busy = false;
                                cx.notify();
                            });
                        });
                        this.app_templates.job = Some(Job {
                            cancel,
                            _task: task,
                        });
                        cx.notify();
                    })),
                )
            .render(self.stack_rows, mono, p)], false, p));
        let status = mandara_ui::state::app_theme_status(cx);
        let automatic_error = (!status.errors.is_empty()).then(|| {
            status
                .errors
                .iter()
                .map(|(id, error)| format!("{id}: {error}"))
                .collect::<Vec<_>>()
                .join("\n")
        });
        if let Some(error) = self
            .app_templates
            .error
            .as_ref()
            .or(automatic_error.as_ref())
        {
            content = content.child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.urgent_coral.hsla())
                    .child(error.clone()),
            );
        }
        match panel {
            TemplatesPanel::Catalog => {
                if !self.app_templates.loaded && !self.app_templates.busy {
                    self.load_app_templates(false, cx);
                }
                if self.app_templates.search.is_none() {
                    let view = cx.entity().downgrade();
                    self.app_templates.search = Some(cx.new(|cx| {
                        TextField::new(
                            String::new(),
                            t("Search app templates"),
                            true,
                            Rc::new(move |query, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.app_templates.terms =
                                        query.split_whitespace().map(str::to_lowercase).collect();
                                    this.app_templates.shown = None;
                                    cx.notify();
                                });
                            }),
                            cx,
                        )
                    }));
                }
                content = content.child(
                    layout::controls_row()
                        .child(
                            div()
                                .flex_1()
                                .child(self.app_templates.search.as_ref().unwrap().clone()),
                        )
                        .child(
                            button("app-templates-refresh", "refresh", t("Refresh"), false, p)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.load_app_templates(true, cx)
                                })),
                        ),
                );
                let shown = self.app_templates.shown(&cfg.integrations.app_themes);
                let (cards, categories) = (shown.cards.clone(), shown.categories.clone());
                content = content.child(self.template_category_bar(&categories, p, cx));
                // The setup-commands caption above says what the old note here did.
                if self.app_templates.busy {
                    content = content.child(div().text_size(px(TEXT_12_PX)).child(t("Loading…")));
                }
                let fit = super::grid::fit(
                    self.page.column_w,
                    CardGrid {
                        min_w: TEMPLATE_CARD_MIN_PX,
                        max_w: TEMPLATE_CARD_MAX_PX,
                        gap: TEMPLATE_CARD_GAP_PX,
                    },
                );
                // Only the rows on screen (and a few either side) are built:
                // every card is the same height, so the rest is empty space.
                let visible = fit.virtual_rows(
                    cards.len(),
                    TEMPLATE_CARD_H_PX,
                    self.app_templates.grid_top.get(),
                    &self.content_scroll,
                    &self.app_templates.grid_focus,
                    window,
                );
                let rows = self.app_templates.rows.clone();
                let focus = self.app_templates.grid_focus.clone();
                let enabled = &cfg.integrations.app_themes.enabled;
                let mut card = |at: usize| {
                    let row = rows.get(*cards.get(at)?)?;
                    Some(template_card(row, enabled.contains(&row.qualified), [focus.handle(at, 0, cx), focus.handle(at, 1, cx)], p, cx))
                };
                let built: Vec<AnyElement> = (visible.first..visible.last).filter_map(&mut card).collect();
                let kept: Vec<(usize, AnyElement)> = visible.kept.clone().filter_map(|at| Some((at, card(at)?))).collect();
                let view = cx.entity().downgrade();
                content = content.child(visible.render(
                    &fit,
                    built,
                    kept,
                    self.app_templates.grid_top.clone(),
                    self.content_scroll.clone(),
                    view,
                ));
            }
            TemplatesPanel::Native => {
                content = content.child(self.native_app_section(cfg, p, cx));
            }
            TemplatesPanel::Own => {
                if let Some(editor) = &self.app_templates.editor {
                    content = content
                        .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(t(
                            "Write or paste a template document. Use content for an inline template, or input_path for a file. Set enabled = true to apply it. Save with Ctrl+Enter.",
                        )))
                        .child(editor.clone());
                }
            }
            TemplatesPanel::Sources => {
                if let Some(field) = &self.app_templates.sources {
                    content = content
                        .child(
                            div()
                                .text_size(px(TEXT_12_PX))
                                .text_color(p.on_surface_variant.hsla())
                                .child(mandara_ui::bidi::paragraph(t("The built-in catalogs ship with Mandara; catalogs you add use HTTPS. Edit their names and URLs, then save with Ctrl+Enter."))),
                        )
                        .child(field.clone());
                }
            }
        }
        div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).child(tabs).child(content).into_any_element()
    }

    fn load_app_templates(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if self.app_templates.busy {
            return;
        }
        let locations = match Locations::current() {
            Ok(value) => value,
            Err(error) => {
                // Mark loaded so Catalog / enter_templates stop retrying every
                // frame; Refresh still calls this with busy clear and retries.
                self.app_templates.error = Some(error.to_string());
                self.app_templates.loaded = true;
                cx.notify();
                return;
            }
        };
        let sources = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .sources
            .clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        // Checked again once the catalogs are read: a page left meanwhile
        // (its job dropped) keeps nothing of them.
        let left = cancel.clone();
        self.app_templates.busy = true;
        self.app_templates.error = None;
        let task = cx.spawn(async move |view, cx| {
            let result = jobs::discover(sources, locations.catalogs(), refresh, token).await;
            let _ = view.update(cx, |this, cx| {
                if left.load(Ordering::Acquire) {
                    return;
                }
                this.app_templates.shown = None;
                this.app_templates.rows = result
                    .entries
                    .into_iter()
                    .map(Row::new)
                    .collect();
                this.app_templates.error =
                    (!result.errors.is_empty()).then(|| result.errors.join("\n"));
                this.app_templates.loaded = true;
                this.app_templates.busy = false;
                cx.notify();
            });
        });
        self.app_templates.job = Some(Job {
            cancel,
            _task: task,
        });
        cx.notify();
    }

    fn enable_app_template(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let source = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .sources
            .iter()
            .find(|source| source.id == entry.source)
            .cloned();
        let Some(source) = source else {
            self.app_templates.error = Some(tf("Could not install app template: {error}", &[("error", &format!("no source for {}", entry.qualified_id()))]));
            return;
        };
        let locations = match Locations::current() {
            Ok(value) => value,
            Err(error) => {
                self.app_templates.error = Some(error.to_string());
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.app_templates.busy = true;
        self.app_templates.error = None;
        let task = cx.spawn(async move |view, cx| {
            let result = jobs::install_review(source, entry, locations, token).await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(review) if review.shared_palette => {
                        this.app_templates.review = Some(review::Pending::for_approval(review));
                        this.app_templates.review_focus = None;
                        this.app_templates.busy = false;
                        cx.notify();
                    }
                    Ok(review) => this.approve_review(review.into(), cx),
                    Err(error) => {
                        this.app_templates.error = Some(tf("Could not install app template: {error}", &[("error", &format!("{error:#}"))]));
                        this.app_templates.busy = false;
                        cx.notify();
                    }
                }
            });
        });
        self.app_templates.job = Some(Job {
            cancel,
            _task: task,
        });
        cx.notify();
    }

    fn install_app_template(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let source = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .sources
            .iter()
            .find(|source| source.id == entry.source)
            .cloned();
        let Some(source) = source else { return };
        let locations = match Locations::current() {
            Ok(value) => value,
            Err(error) => {
                self.app_templates.error = Some(error.to_string());
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.app_templates.busy = true;
        self.app_templates.error = None;
        self.app_templates.review = None;
        self.app_templates.review_focus = None;
        let task = cx.spawn(async move |view, cx| {
            let result = jobs::install_review(source, entry, locations, token).await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(review) if review.shared_palette => {
                        this.app_templates.review = Some(review::Pending::for_approval(review));
                        this.app_templates.review_focus = None;
                    }
                    Ok(review) => this.app_templates.review = Some(review.into()),
                    Err(error) => this.app_templates.error = Some(tf("Could not install app template: {error}", &[("error", &format!("{error:#}"))])),
                }
                this.app_templates.busy = false;
                cx.notify();
            });
        });
        self.app_templates.job = Some(Job { cancel, _task: task });
        cx.notify();
    }

    fn open_template_sources(&mut self, cx: &mut Context<Self>) {
        #[derive(serde::Deserialize)]
        struct Sources {
            sources: Vec<mandara_config::app_themes::CatalogSource>,
        }
        // The built-in catalogs as `kind = "builtin"`, not the form the
        // config file keeps for older versions.
        let document = mandara_config::app_themes::sources_document(
            &mandara_ui::state::config(cx).read(cx).get().integrations.app_themes.sources,
        )
        .unwrap_or_default();
        let view = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                document,
                t("Catalog sources"),
                false,
                Rc::new(move |text, _, cx| {
                    let result = toml::from_str::<Sources>(&text)
                        .map_err(anyhow::Error::from)
                        .and_then(|sources| {
                            let mut config = mandara_ui::state::config(cx)
                                .read(cx)
                                .get()
                                .integrations
                                .app_themes
                                .clone();
                            config.sources = sources.sources;
                            config.validate()?;
                            update_config(cx, |current| {
                                current.integrations.app_themes.sources = config.sources
                            });
                            Ok(())
                        });
                    let _ = view.update(cx, |this, cx| {
                        let saved = result.is_ok();
                        this.app_templates.error = result.err().map(|error| {
                            tf(
                                "Could not save app templates: {error}",
                                &[("error", &error.to_string())],
                            )
                        });
                        if saved {
                            this.app_templates.job = None;
                            this.app_templates.rows = Arc::default();
                            this.app_templates.shown = None;
                            this.app_templates.loaded = false;
                            this.app_templates.busy = false;
                            if this.app_templates.panel == TemplatesPanel::Catalog {
                                this.load_app_templates(false, cx);
                            }
                        }
                        cx.notify();
                    });
                }),
                cx,
            )
            .multiline()
        });
        self.app_templates.sources = Some(field);
    }

    fn open_template_editor(&mut self, cx: &mut Context<Self>) {
        let cfg = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .clone();
        let document = match editor_document(cfg) {
            Ok(document) => document,
            Err(error) => {
                self.app_templates.error = Some(error.to_string());
                return;
            }
        };
        let view = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                document,
                t("Template document"),
                false,
                Rc::new(move |text, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        match Manifest::parse_user(&text) {
                            Ok(document) => {
                                let mut next = mandara_ui::state::config(cx)
                                    .read(cx)
                                    .get()
                                    .integrations
                                    .app_themes
                                    .clone();
                                next.user = document.templates;
                                next.custom_colors = document.config.custom_colors;
                                match next.validate() {
                                    Ok(()) => {
                                        update_config(cx, |config| {
                                            config.integrations.app_themes = next
                                        });
                                        this.app_templates.error = None;
                                    }
                                    Err(error) => {
                                        this.app_templates.error = Some(tf(
                                            "Could not save app templates: {error}",
                                            &[("error", &error.to_string())],
                                        ))
                                    }
                                }
                            }
                            Err(error) => {
                                this.app_templates.error = Some(tf(
                                    "Could not save app templates: {error}",
                                    &[("error", &error.to_string())],
                                ))
                            }
                        }
                        cx.notify();
                    });
                }),
                cx,
            )
            .multiline()
        });
        self.app_templates.editor = Some(field);
    }
}

const TEMPLATES_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        tk("Keeps GTK, Qt, terminals and the apps you choose in your palette as it changes"),
        tk("Lets you browse and review app templates, write your own and edit their sources"),
    ],
    wont: &[tk("Undo the colours apps already have, or forget the templates you chose")],
};

/// A catalog card's frame and text, [`TEMPLATE_CARD_H_PX`] tall whatever
/// the text: the name beside its `switch`, a line of the apps it themes (when
/// it names any) and a line of its source and category, each ending in an
/// ellipsis when too long, and the `action` pinned to the bottom.
fn card_frame(row: &Row, on: bool, switch: gpui::Stateful<gpui::Div>, action: gpui::Stateful<gpui::Div>, p: &MandaraPalette) -> gpui::Div {
    let line = |text: &SharedString| {
        div()
            .h(px(CARD_LINE_H_PX))
            .line_height(px(CARD_LINE_H_PX))
            .text_size(px(TEXT_11_5_PX))
            .text_color(p.on_surface_variant.hsla())
            .truncate()
            .child(text.clone())
    };
    let card = super::compositor_page::card(p)
        .h(px(TEMPLATE_CARD_H_PX))
        .flex_none()
        .overflow_hidden()
        .p(px(CARD_PAD_PX))
        .gap(px(SPACE_8_PX))
        .child(
            div()
                .row()
                .items_center()
                .gap(px(SPACE_8_PX))
                .h(px(CARD_HEAD_H_PX))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(LEADING_16_PX))
                        .text_size(px(TEXT_13_5_PX))
                        .truncate()
                        .child(row.name.clone()),
                )
                .child(switch),
        )
        .when(!row.aliases.is_empty(), |card| card.child(line(&row.aliases)))
        .child(line(&row.meta))
        .child(action.mt_auto());
    if on {
        card.bg(p.primary.with_alpha(ALPHA_8).hsla())
            .border_1()
            .border_color(p.primary.with_alpha(ALPHA_35).hsla())
    } else {
        card
    }
}

/// One catalog card with its switch and its Review or Update action. The
/// listeners hold the row's shared entry; ids and text come from the row.
fn template_card(row: &Row, on: bool, [switch_focus, action_focus]: [gpui::FocusHandle; 2], p: &MandaraPalette, cx: &mut Context<StudioView>) -> AnyElement {
    let focus = p.primary.hsla();
    let entry = row.entry.clone();
    let switch = super::keyboard::switch_role(div().id(row.switch_id.clone()), row.name.clone(), on)
        .cursor_pointer()
        .flex_none()
        .track_focus(&switch_focus)
        .focus(move |style| style.border_2().border_color(focus))
        .child(mandara_ui::plugins::network::switch(on, p))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.app_templates.busy {
                return;
            }
            if on {
                let id = entry.qualified_id();
                update_config(cx, |config| {
                    config.integrations.app_themes.disable_catalog(&id);
                });
            } else {
                this.enable_app_template((*entry).clone(), cx);
            }
            cx.notify();
        }));
    let entry = row.entry.clone();
    let action = if on {
        button(row.update_id.clone(), "refresh", t("Update template"), false, p)
    } else {
        button(row.review_id.clone(), "plus", t("Review"), false, p)
    }
    .track_focus(&action_focus)
    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        if this.app_templates.busy {
            return;
        }
        if on {
            this.enable_app_template((*entry).clone(), cx);
        } else {
            this.install_app_template((*entry).clone(), cx);
        }
    }));
    card_frame(row, on, switch, action, p).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_document_keeps_existing_custom_colours_when_saved() {
        let mut config = mandara_config::app_themes::AppThemesConfig::default();
        config.custom_colors.insert(
            "warning".into(),
            mandara_theme::templates::custom::CustomColor::Hex("#ff8800".into()),
        );
        let expected = config.custom_colors.clone();
        let saved = Manifest::parse_user(&editor_document(config).unwrap()).unwrap();
        assert_eq!(saved.config.custom_colors, expected);
        assert!(!saved.templates["example"].enabled);
        assert!(saved.templates["example"].content.is_some());
    }

    #[test]
    fn a_suffixed_user_template_does_not_hide_a_catalog_entry() {
        let row = Row::new(Entry {
            id: "rofi".into(),
            source: "community".into(),
            name: "Rofi".into(),
            aliases: Vec::new(),
            category: "launcher".into(),
            documentation_url: String::new(),
            files: Vec::new(),
            manifest: None,
            folder: "rofi".into(),
        });
        let mut config = ShellConfig::default();
        config.integrations.app_themes.user.insert(
            "rofi_backup".into(),
            mandara_theme::templates::custom::Template::default(),
        );
        assert!(!local(&config, &row));
        config.integrations.app_themes.user.insert(
            "rofi".into(),
            mandara_theme::templates::custom::Template::default(),
        );
        assert!(local(&config, &row));
        config
            .integrations
            .app_themes
            .enabled
            .push(row.qualified.clone());
        assert!(!local(&config, &row));
    }

    #[test]
    fn catalog_search_matches_all_terms_without_changing_app_identity() {
        let row = Row::new(Entry {
            id: "editor".into(),
            source: "community".into(),
            name: "Example Editor".into(),
            aliases: vec!["Helium".into()],
            category: "editor".into(),
            documentation_url: String::new(),
            files: Vec::new(),
            manifest: None,
            folder: "editor".into(),
        });
        assert!(matches(&row, &["editor".into(), "community".into()]));
        assert!(!matches(&row, &["terminal".into()]));
        assert!(matches(&row, &["helium".into()]));
        assert_eq!(row.aliases.as_ref(), "Helium");
        assert_eq!(row.entry.qualified_id(), "community:editor");
        assert_eq!(Templates::default().panel, TemplatesPanel::Catalog);
        assert!(
            Manifest::parse_user("[templates]")
                .unwrap()
                .templates
                .is_empty()
        );
    }

    #[test]
    fn templates_page_tabs_have_stable_slugs_and_icons() {
        use super::super::page_tabs::PageTab;
        let mut slugs = std::collections::BTreeSet::new();
        for tab in TemplatesPanel::ALL {
            assert!(slugs.insert(tab.slug()), "duplicate slug {}", tab.slug());
            assert!(!tab.label().is_empty());
            assert!(mandara_ui::icons::ICON_NAMES.contains(&tab.icon()), "unknown icon {}", tab.icon());
        }
        assert_eq!(slugs.len(), TemplatesPanel::ALL.len());
    }

    #[test]
    fn own_and_sources_focus_only_on_explicit_activation() {
        use super::super::page_tabs::TabActivation;
        assert!(focuses_template_field(TemplatesPanel::Own, TabActivation::Activate));
        assert!(focuses_template_field(TemplatesPanel::Sources, TabActivation::Activate));
        assert!(!focuses_template_field(TemplatesPanel::Own, TabActivation::Navigate));
        assert!(!focuses_template_field(TemplatesPanel::Sources, TabActivation::Navigate));
        assert!(!focuses_template_field(TemplatesPanel::Catalog, TabActivation::Activate));
        assert!(!focuses_template_field(TemplatesPanel::Native, TabActivation::Activate));
    }

    #[test]
    fn activate_after_navigate_on_the_same_panel_still_requests_focus() {
        use super::super::page_tabs::TabActivation;
        // Arrow onto Own (Navigate), then Enter (Activate): focus must still
        // run even though the panel did not change between the two calls.
        let panel = TemplatesPanel::Own;
        assert!(!focuses_template_field(panel, TabActivation::Navigate));
        assert!(focuses_template_field(panel, TabActivation::Activate));
        let panel = TemplatesPanel::Sources;
        assert!(!focuses_template_field(panel, TabActivation::Navigate));
        assert!(focuses_template_field(panel, TabActivation::Activate));
    }

    fn local(cfg: &ShellConfig, row: &Row) -> bool {
        let locals: Vec<String> = cfg.integrations.app_themes.user.keys().map(|key| normalized_id(key)).collect();
        has_local_template(&cfg.integrations.app_themes.enabled, &locals, row)
    }

    fn entry(id: &str, name: &str, aliases: &[&str], category: &str) -> Entry {
        Entry {
            id: id.into(),
            source: "community".into(),
            name: name.into(),
            aliases: aliases.iter().map(|alias| alias.to_string()).collect(),
            category: category.into(),
            documentation_url: String::new(),
            files: Vec::new(),
            manifest: None,
            folder: id.into(),
        }
    }

    /// A catalog the size of the built-in ones (148 templates).
    fn catalog() -> Arc<[Row]> {
        (0..148)
            .map(|i| Row::new(entry(&format!("app{i}"), &format!("App {i}"), &[], ["terminal", "editor", ""][i % 3])))
            .collect()
    }

    #[test]
    fn every_catalog_card_is_as_tall_whatever_its_text() {
        let cfg = ShellConfig::default();
        let p = mandara_theme::ThemeEngine::new(cfg.theme.source.clone(), cfg.theme.mode.is_dark(), cfg.theme.adjustments)
            .target()
            .clone();
        let short = Row::new(entry("bat", "bat", &[], "terminal"));
        let long = Row::new(entry(
            "chromium",
            "A template with a name far longer than any card is wide, in every language",
            &["Chromium", "Brave", "Vivaldi", "Opera", "Edge", "Thorium", "Helium", "Cromite"],
            "a category name that does not fit on one line either",
        ));
        let height = Some(gpui::Length::from(px(TEMPLATE_CARD_H_PX)));
        for row in [&short, &long] {
            for on in [false, true] {
                let mut card = card_frame(row, on, div().id("switch"), div().id("action"), &p);
                assert_eq!(card.style().size.height, height, "{} on={on}", row.name);
                assert_eq!(card.style().overflow.y, Some(gpui::Overflow::Hidden));
            }
        }
        // The tallest card (name, apps and source lines, the action) fits
        // inside, with a border on either side.
        let content = CARD_PAD_PX * 2.0
            + CARD_HEAD_H_PX
            + (SPACE_8_PX + CARD_LINE_H_PX) * 2.0
            + SPACE_8_PX
            + DIM_34_PX
            + 2.0;
        assert!(content <= TEMPLATE_CARD_H_PX, "{content} > {TEMPLATE_CARD_H_PX}");
    }

    #[test]
    fn only_cards_near_the_viewport_are_built() {
        let fit = super::super::grid::fit(
            900.0,
            CardGrid { min_w: TEMPLATE_CARD_MIN_PX, max_w: TEMPLATE_CARD_MAX_PX, gap: TEMPLATE_CARD_GAP_PX },
        );
        let row_h = TEMPLATE_CARD_H_PX + TEMPLATE_CARD_GAP_PX;
        let cols = fit.cols;
        assert!(cols > 1, "{fit:?}");
        let rows = 148usize.div_ceil(cols);
        // Before the grid was drawn: the first rows only.
        let first = fit.virtual_at(148, TEMPLATE_CARD_H_PX, None, 0.0, 800.0, None);
        assert_eq!((first.first, first.last), (0, super::super::grid::FIRST_FRAME_ROWS * cols));
        // At the top of an 800 px viewport, with the grid 300 px down the page.
        let top = fit.virtual_at(148, TEMPLATE_CARD_H_PX, Some(300.0), 0.0, 800.0, None);
        let on_screen = ((800.0 - 300.0) / row_h).ceil() as usize;
        assert_eq!(top.first, 0);
        assert_eq!(top.last, (on_screen + super::super::grid::OVERSCAN_ROWS) * cols);
        // Halfway down: a window of rows around the viewport, never the whole catalog.
        let scrolled = 300.0 + row_h * 15.0;
        let mid = fit.virtual_at(148, TEMPLATE_CARD_H_PX, Some(300.0), scrolled, 800.0, None);
        assert_eq!(mid.first, (15 - super::super::grid::OVERSCAN_ROWS) * cols);
        let built = mid.last - mid.first;
        let most = ((800.0 / row_h).ceil() as usize + 1 + 2 * super::super::grid::OVERSCAN_ROWS) * cols;
        assert!(built <= most && built < 148, "{built} cards built");
        // Past the end (a filter shortened the page): the last rows stay built.
        let end = fit.virtual_at(148, TEMPLATE_CARD_H_PX, Some(300.0), 1e6, 800.0, None);
        assert_eq!(end.last, 148);
        assert!(end.first > 0 && end.first < 148);
        assert_eq!(end.height(), rows as f32 * row_h - TEMPLATE_CARD_GAP_PX);
        // Nothing to show: nothing built.
        let none = fit.virtual_at(0, TEMPLATE_CARD_H_PX, Some(300.0), 0.0, 800.0, None);
        assert_eq!((none.first, none.last, none.height()), (0, 0, 0.0));
    }

    #[test]
    fn the_filtered_catalog_is_worked_out_once_and_holds_no_rows() {
        let mut page = Templates { rows: catalog(), ..Default::default() };
        let mut cfg = ShellConfig::default();
        let cards = page.shown(&cfg.integrations.app_themes).cards.clone();
        assert_eq!(cards.len(), 148);
        let chips: Vec<&str> = page.shown(&cfg.integrations.app_themes).categories.iter().map(|(key, _, _)| key.as_ref()).collect();
        assert_eq!(chips, ["editor", "terminal", ""], "sorted, Other last");
        // Drawing again reuses it.
        assert!(Rc::ptr_eq(&cards, &page.shown(&cfg.integrations.app_themes).cards));
        // A user template of the same name hides its catalog card.
        cfg.integrations.app_themes.user.insert("app0".into(), mandara_theme::templates::custom::Template::default());
        let fewer = page.shown(&cfg.integrations.app_themes).cards.clone();
        assert_eq!(fewer.len(), 147);
        assert!(!fewer.contains(&0));
        // A category, then a search, as the chips and the field set them.
        page.category = Some("terminal".into());
        page.shown = None;
        let terminals = page.shown(&cfg.integrations.app_themes).cards.clone();
        assert!(!terminals.is_empty() && terminals.iter().all(|&i| page.rows[i].category == "terminal"));
        page.terms = vec!["app1".into()];
        page.shown = None;
        let found: Vec<usize> = page.shown(&cfg.integrations.app_themes).cards.to_vec();
        assert!(!found.is_empty() && found.iter().all(|&i| page.rows[i].search.contains("app1")));
        // The cache keeps row numbers, never the rows.
        assert_eq!(Arc::strong_count(&page.rows), 1);
        // Saved sources empty the catalog until it reloads: no card numbers
        // outlive the rows they pointed at, even if the cache was kept.
        page.rows = Arc::default();
        assert!(page.shown(&cfg.integrations.app_themes).cards.is_empty());
        page.rows = catalog();
        assert!(!page.shown(&cfg.integrations.app_themes).cards.is_empty());
    }

    #[test]
    fn leaving_the_page_keeps_nothing_of_the_catalog() {
        let mut page = Templates { rows: catalog(), loaded: true, ..Default::default() };
        let cfg = ShellConfig::default();
        let _ = page.shown(&cfg.integrations.app_themes);
        page.grid_top.set(Some(320.0));
        let rows = Arc::downgrade(&page.rows);
        let shown = Rc::downgrade(&page.shown.as_ref().unwrap().cards);
        let entry = Arc::downgrade(&page.rows[0].entry);
        // What Studio does when the page is left, hidden or its plugin turned off.
        page = Templates::default();
        assert!(rows.upgrade().is_none() && shown.upgrade().is_none() && entry.upgrade().is_none());
        assert!(page.rows.is_empty() && page.shown.is_none() && page.grid_top.get().is_none() && !page.loaded);
    }

    #[test]
    fn shell_export_reply_parses_reports_and_falls_back_when_unavailable() {
        let direct = serde_json::json!({
            "files": ["/tmp/a.css"],
            "errors": {},
            "skipped": []
        });
        let report = parse_shell_export(Ok(direct), false).unwrap().unwrap();
        assert_eq!(report.files, [std::path::PathBuf::from("/tmp/a.css")]);
        assert!(format_report_errors(&report).is_none());

        let nested = serde_json::json!({
            "id": "community:bat",
            "result": {
                "files": [],
                "errors": { "community:bat/bat": "failed" },
                "skipped": []
            }
        });
        let report = parse_shell_export(Ok(nested), true).unwrap().unwrap();
        assert_eq!(
            format_report_errors(&report).as_deref(),
            Some("community:bat/bat: failed")
        );

        assert!(
            parse_shell_export(
                Err(crate::perf::QueryError::Unavailable("not running".into())),
                true
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(
            parse_shell_export(
                Err(crate::perf::QueryError::Failed("App templates is off".into())),
                true
            )
            .unwrap_err(),
            "App templates is off"
        );
    }
}
