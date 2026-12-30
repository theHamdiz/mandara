use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, IntoElement, ParentElement, Pixels, RenderImage, Styled, Task,
    Window, point, prelude::FluentBuilder as _, px, size,
};
use mandara_config::ShellConfig;
use mandara_config::backdrop::{FrostDemand, PanelBackdrop};
use mandara_core::{DrawerFill, Edge, ToGpui};
use mandara_theme::Color;

use super::{ShellView, place};

const FROST_RETRY: Duration = Duration::from_millis(150);

struct ShownFrost {
    wall: PathBuf,
    path: PathBuf,
    image: Arc<RenderImage>,
    range: (f32, f32),
}

#[derive(Clone)]
pub(super) struct ReadyFrost {
    pub(super) image: Arc<RenderImage>,
    range: (f32, f32),
}

impl ReadyFrost {
    pub(super) fn worst_behind(&self, is_dark: bool) -> gpui::Rgba {
        let gray = if is_dark { self.range.1 } else { self.range.0 };
        gpui::Rgba {
            r: gray,
            g: gray,
            b: gray,
            a: 1.0,
        }
    }
}

#[derive(Default)]
pub(super) struct FrostCache {
    shown: Option<ShownFrost>,
    retry: Option<Task<()>>,
}

impl FrostCache {
    pub(super) fn sync(&mut self, demand: FrostDemand, window: &mut Window, cx: &mut Context<ShellView>) {
        if !demand.any_texture() {
            self.retry = None;
            if let Some(old) = self.shown.take() {
                crate::image_cache::evict_path(&old.path, window, cx);
            }
        }
    }

    pub(super) fn acquire(
        &mut self,
        needed_now: bool,
        cfg: &ShellConfig,
        monitor: &str,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) -> Option<ReadyFrost> {
        if !needed_now {
            return None;
        }
        let wall = mandara_config::desktop::effective_wallpaper(
            cfg.wallpaper.path.as_ref(),
            &cfg.wallpaper.variants,
            Some(monitor),
            cfg.theme.mode.is_dark(),
        )?;
        match crate::wallpaper::frosted(&wall, cfg.panels.glass_blur()) {
            crate::wallpaper::Frost::Ready(path) => match window
                .use_asset::<gpui::ImgResourceLoader>(&gpui::Resource::Path(path.as_path().into()), cx)
            {
                Some(Ok(image)) => {
                    if let Some(prev) = &self.shown
                        && prev.wall == wall
                        && prev.path == path
                        && Arc::ptr_eq(&prev.image, &image)
                    {
                        return Some(ReadyFrost {
                            image,
                            range: prev.range,
                        });
                    }
                    let range = match &self.shown {
                        Some(prev) if Arc::ptr_eq(&prev.image, &image) => prev.range,
                        _ => gray_range(&image),
                    };
                    let shown = ShownFrost {
                        wall,
                        path: path.clone(),
                        image: image.clone(),
                        range,
                    };
                    if let Some(old) = self.shown.replace(shown).filter(|old| old.path != path) {
                        crate::image_cache::evict_path(&old.path, window, cx);
                    }
                    Some(ReadyFrost { image, range })
                }
                Some(Err(_)) => {
                    if !path.is_file() {
                        crate::image_cache::forget_failed(&path, cx);
                    }
                    self.cached_for(&wall)
                }
                None => self.cached_for(&wall),
            },
            crate::wallpaper::Frost::Making => {
                if self.retry.is_none() {
                    self.retry = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(FROST_RETRY).await;
                        let _ = this.update(cx, |this, cx| {
                            this.frost.retry = None;
                            cx.notify();
                        });
                    }));
                }
                self.cached_for(&wall)
            }
            crate::wallpaper::Frost::Unavailable => None,
        }
    }

    fn cached_for(&self, wall: &std::path::Path) -> Option<ReadyFrost> {
        self.shown
            .as_ref()
            .filter(|frost| frost.wall == wall)
            .map(|frost| ReadyFrost {
                image: frost.image.clone(),
                range: frost.range,
            })
    }
}

pub(super) struct PanelBackdropSurface {
    pub(super) resolved: PanelBackdrop,
    pub(super) body_color: Color,
    pub(super) flare_color: Color,
    pub(super) tab_color: Color,
    pub(super) behind: Option<gpui::Rgba>,
}

impl PanelBackdropSurface {
    pub(super) fn new(
        resolved: PanelBackdrop,
        panel_base: Color,
        bar_alpha: f32,
        frost: Option<&ReadyFrost>,
        is_dark: bool,
    ) -> Self {
        let body_color = panel_base.with_alpha(resolved.body_alpha);
        let flare_color = panel_base.with_alpha(resolved.flare_alpha(bar_alpha));
        let tab_color = panel_base.with_alpha(resolved.tab_alpha);
        let behind = resolved
            .uses_frost()
            .then(|| frost.map(|ready| ready.worst_behind(is_dark)))
            .flatten();
        Self {
            resolved,
            body_color,
            flare_color,
            tab_color,
            behind,
        }
    }

    pub(super) fn drawer_fill(&self) -> DrawerFill {
        DrawerFill::split(self.body_color.hsla(), self.flare_color.hsla())
    }
}

pub(super) struct FrostUnderlay {
    pub(super) rect: (f32, f32, f32, f32),
    pub(super) attached_edge: Option<Edge>,
    pub(super) radius: Pixels,
    pub(super) fade: f32,
    pub(super) scale: f32,
    pub(super) output: (f32, f32),
    pub(super) surface_y_offset: f32,
}

pub(super) fn frost_wallpaper_image(
    frost: Arc<RenderImage>,
    offset: (f32, f32),
    output: (f32, f32),
) -> gpui::Img {
    gpui::StyledImage::object_fit(
        gpui::img(gpui::ImageSource::Render(frost)),
        gpui::ObjectFit::Cover,
    )
    .absolute()
    .left(px(-offset.0))
    .top(px(-offset.1))
    .w(px(output.0))
    .h(px(output.1))
}

pub(super) fn frost_underlay(frost: Arc<RenderImage>, spec: FrostUnderlay) -> AnyElement {
    let (x, y, w, h) = spec.rect;
    let (sx, sy, sw, sh) = if spec.attached_edge.is_some() {
        mandara_core::frame::snap_rect(x, y, w, h, spec.scale)
    } else {
        (x, y, w, h)
    };
    let bounds = Bounds {
        origin: point(px(sx), px(sy)),
        size: size(px(sw), px(sh)),
    };
    place(bounds)
        .overflow_hidden()
        .opacity(spec.fade)
        .when(spec.attached_edge == Some(Edge::Left), |el| {
            el.rounded_r(spec.radius)
        })
        .when(spec.attached_edge == Some(Edge::Right), |el| {
            el.rounded_l(spec.radius)
        })
        .when(spec.attached_edge == Some(Edge::Top), |el| {
            el.rounded_b(spec.radius)
        })
        .when(spec.attached_edge == Some(Edge::Bottom), |el| {
            el.rounded_t(spec.radius)
        })
        .when(spec.attached_edge.is_none(), |el| el.rounded(spec.radius))
        .child(frost_wallpaper_image(
            frost,
            (sx, sy + spec.surface_y_offset),
            spec.output,
        ))
        .into_any_element()
}

fn gray_range(image: &RenderImage) -> (f32, f32) {
    const WEIGHTS: [f32; 3] = [0.0722, 0.7152, 0.2126];
    let bytes = image.as_bytes(0).unwrap_or_default();
    let (low, high) = bytes.as_chunks::<4>().0.iter().fold((f32::MAX, f32::MIN), |(low, high), px| {
        let gray = px.iter().zip(WEIGHTS).map(|(v, w)| f32::from(*v) * w).sum::<f32>() / 255.0;
        (low.min(gray), high.max(gray))
    });
    if low > high { (0.0, 1.0) } else { (low, high) }
}
