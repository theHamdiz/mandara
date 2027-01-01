//! Login & Lock Screens → Lock: read-only PAM stack hint.
//!
//! Mirrors [`super::keyrings_card`]: inspects the active lock PAM service
//! (`mandara-lock`, falling back to `login`) on a background thread using
//! [`mandara_ui::lock::pam_inspect`] and displays which biometric or
//! passwordless PAM modules are configured. Strictly read-only — Mandara
//! never modifies `/etc/pam.d/`.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use mandara_config::desktop::LockBiometricTrigger;
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;
use mandara_ui::lock::pam_inspect::{BiometricKind, DetectedModule, FINGERPRINT_SERVICE, LockPamReport, LockPamState, inspect_system};

use super::StudioView;
use crate::tokens::*;

/// Visual tone for one status row in the read-only PAM card.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Tone {
    Ok,
    Neutral,
    Warn,
    Error,
}

impl Tone {
    fn color(self, p: &MandaraPalette) -> Color {
        match self {
            Self::Ok => p.success_emerald,
            Self::Neutral => p.primary,
            Self::Warn => p.warning_amber,
            Self::Error => p.urgent_coral,
        }
    }
}

/// Formatted content for one status row (pure data so unit tests can verify
/// every report state and trigger mode without a GPUI window).
#[derive(Clone, Debug, PartialEq, Eq)]
struct RowCopy {
    icon: &'static str,
    title: String,
    subtitle: String,
    tone: Tone,
}

fn format_modules(modules: &[DetectedModule]) -> String {
    modules
        .iter()
        .map(|m| format!("{} ({})", m.kind.label(), m.module))
        .collect::<Vec<_>>()
        .join(", ")
}

fn describe_report(report: &LockPamReport, trigger: LockBiometricTrigger) -> Vec<RowCopy> {
    // `auto` leaves the password's own stack alone, as `off` does.
    let idle = matches!(trigger, LockBiometricTrigger::Off | LockBiometricTrigger::Auto);
    let service_row = match (&report.file, report.using_fallback, &report.state) {
        (Some(path), false, LockPamState::Unreadable { .. }) => RowCopy {
            icon: "shield",
            title: tf("PAM service: {service}", &[("service", &report.service)]),
            subtitle: tf("Dedicated service file at {path} (read-only check).", &[("path", path)]),
            tone: Tone::Warn,
        },
        (Some(path), false, _) => RowCopy {
            icon: "shield",
            title: tf("PAM service: {service}", &[("service", &report.service)]),
            subtitle: tf("Using dedicated service file {path} (read-only check).", &[("path", path)]),
            tone: Tone::Ok,
        },
        (Some(path), true, LockPamState::Unreadable { .. }) => RowCopy {
            icon: "shield",
            title: tf("PAM service: {service} (fallback)", &[("service", &report.service)]),
            subtitle: tf("No mandara-lock file found; using {path} (read-only check).", &[("path", path)]),
            tone: Tone::Warn,
        },
        (Some(path), true, _) => RowCopy {
            icon: "shield",
            title: tf("PAM service: {service} (fallback)", &[("service", &report.service)]),
            subtitle: tf("No mandara-lock file found; falling back to {path}.", &[("path", path)]),
            tone: Tone::Neutral,
        },
        (None, _, _) => RowCopy {
            icon: "alert",
            title: tf("PAM service: {service}", &[("service", &report.service)]),
            subtitle: t("Neither /etc/pam.d/mandara-lock nor a login PAM file was found.").to_string(),
            tone: Tone::Error,
        },
    };

    let stack_row = match &report.state {
        LockPamState::BiometricReady { modules } => {
            let summary = format_modules(modules);
            let hint = if idle {
                tf("Detected {modules}. Choose On Enter or On wake above to use it on the lock screen.", &[("modules", &summary)])
            } else {
                tf("Detected {modules}. Mandara Lock never modifies /etc/pam.d/.", &[("modules", &summary)])
            };
            RowCopy {
                icon: "check",
                title: t("Biometric or passwordless PAM module detected").to_string(),
                subtitle: hint,
                tone: Tone::Ok,
            }
        }
        LockPamState::PasswordOnly => {
            let subtitle = if idle {
                t("No biometric or security-key PAM module was found. Configure /etc/pam.d/mandara-lock (or your login stack) if you want fingerprint, face or security-key unlock.").to_string()
            } else {
                t("No biometric or security-key PAM module was found. Passwordless attempts will fall through to your password until a module such as pam_fprintd, pam_u2f, pam_howdy or pam_gaze is configured in /etc/pam.d/mandara-lock.").to_string()
            };
            RowCopy {
                icon: "key",
                title: t("Password-only PAM stack").to_string(),
                subtitle,
                tone: if idle { Tone::Neutral } else { Tone::Warn },
            }
        }
        LockPamState::Unreadable { error } => RowCopy {
            icon: "alert",
            title: t("Could not read the active PAM file").to_string(),
            subtitle: tf("Read-only inspection failed ({error}). Mandara Lock still authenticates through libpam as normal.", &[("error", error)]),
            tone: Tone::Warn,
        },
        LockPamState::Missing => RowCopy {
            icon: "alert",
            title: t("No lock PAM configuration found").to_string(),
            subtitle: t("Expected /etc/pam.d/mandara-lock, /usr/lib/pam.d/mandara-lock or a login PAM service file. Mandara never writes to /etc/pam.d/.").to_string(),
            tone: Tone::Error,
        },
    };

    match fingerprint_row(report, trigger) {
        // The fingerprint has its own service: that the password's has no
        // such module is how it should be.
        Some(row) if trigger != LockBiometricTrigger::Off && report.fingerprint.is_some() && report.state == LockPamState::PasswordOnly => vec![service_row, row],
        Some(row) => vec![service_row, stack_row, row],
        None => vec![service_row, stack_row],
    }
}

/// The fingerprint's own service, or what a shared one costs. That the
/// password's service still asks the reader outweighs a second one.
fn fingerprint_row(report: &LockPamReport, trigger: LockBiometricTrigger) -> Option<RowCopy> {
    let shared = matches!(&report.state, LockPamState::BiometricReady { modules } if modules.iter().any(|m| m.kind == BiometricKind::Fingerprint));
    if let Some(path) = report.fingerprint.as_ref().filter(|_| !shared) {
        if trigger == LockBiometricTrigger::Off {
            return Some(RowCopy {
                icon: "key",
                title: tf("Fingerprint service: {service}", &[("service", &FINGERPRINT_SERVICE)]),
                subtitle: tf("Installed at {path}, but not used while Unlock above is off.", &[("path", path)]),
                tone: Tone::Neutral,
            });
        }
        return Some(RowCopy {
            icon: "check",
            title: tf("Fingerprint service: {service}", &[("service", &FINGERPRINT_SERVICE)]),
            subtitle: tf("Fingerprints are checked through {path}, so a typed password never waits for the reader.", &[("path", path)]),
            tone: Tone::Ok,
        });
    }
    shared.then(|| RowCopy {
        icon: "alert",
        title: t("The fingerprint reader shares the password's service").to_string(),
        subtitle: t("A typed password waits until the reader gives up. Move pam_fprintd to a file of its own, /etc/pam.d/mandara-lock-fingerprint.").to_string(),
        tone: Tone::Warn,
    })
}

pub(super) struct LockPamCard {
    report: Option<LockPamReport>,
    detecting: bool,
    trigger: LockBiometricTrigger,
}

struct CardHandle(Entity<LockPamCard>);

impl Global for CardHandle {}

/// Read-only PAM stack hint card for Login & Lock Screens → Lock (one entity
/// per Studio process).
pub(super) fn element(trigger: LockBiometricTrigger, cx: &mut Context<StudioView>) -> AnyElement {
    let card = match cx.try_global::<CardHandle>() {
        Some(h) => h.0.clone(),
        None => {
            let card = cx.new(|cx| LockPamCard::new(trigger, cx));
            cx.set_global(CardHandle(card.clone()));
            card
        }
    };
    card.update(cx, |card, _| {
        card.trigger = trigger;
    });
    card.into_any_element()
}

impl LockPamCard {
    fn new(trigger: LockBiometricTrigger, cx: &mut Context<Self>) -> Self {
        let mut card = Self { report: None, detecting: false, trigger };
        card.detect(cx);
        card
    }

    /// Reads the lock PAM configuration on a background thread (read-only).
    fn detect(&mut self, cx: &mut Context<Self>) {
        if self.detecting {
            return;
        }
        self.detecting = true;
        let task = cx.background_executor().spawn(async move { inspect_system() });
        cx.spawn(async move |this, cx| {
            let report = task.await;
            let _ = this.update(cx, |this, cx| {
                this.report = Some(report);
                this.detecting = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh_button(p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
        use mandara_ui::components::buttons::{Ink, designed};
        let ink = Ink { bg: Some(p.surface_container_high), hover: p.surface_container, outline: None };
        let id = gpui::ElementId::from("lock-pam-refresh");
        let el = super::keyboard::key_target(div().id(id.clone()), p).h(px(DIM_32_PX)).px(px(SPACE_12_PX)).flex_none();
        designed(el, id, DIM_32_PX, false, ink, Some(p), |el| {
            el.rounded(px(RADIUS_11_PX))
                .bg(p.surface_container_high.hsla())
                .hover(|s| s.bg(p.surface_container.hsla()))
        })
        .row()
        .items_center()
        .gap(px(SPACE_7_PX))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(t("Refresh"))
        .text_size(px(TEXT_12_5_PX))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.on_surface.hsla())
        .child(icon("refresh", ICON_15_PX, p.on_surface))
        .child(t("Refresh"))
    }

    fn entry(p: &MandaraPalette, row: RowCopy) -> AnyElement {
        div()
            .min_h(px(DIM_52_PX))
            .px(px(SPACE_14_PX))
            .py(px(SPACE_8_PX))
            .row()
            .items_center()
            .gap(px(SPACE_12_PX))
            .child(
                crate::app::grouped::mark(row.icon, row.tone.color(p)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .row()
                    .flex_col()
                    .gap(px(SPACE_3_PX))
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(p.on_surface.hsla()).child(mandara_ui::bidi::paragraph(row.title)))
                    .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(row.subtitle))),
            )
            .into_any_element()
    }
}

impl Render for LockPamCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = mandara_ui::glass::surface_palette(window, cx);
        let rows: Vec<AnyElement> = match &self.report {
            None => vec![Self::entry(
                &p,
                RowCopy {
                    icon: "shield",
                    title: t("Lock PAM stack").to_string(),
                    subtitle: t("Checking…").to_string(),
                    tone: Tone::Neutral,
                },
            )],
            Some(report) => describe_report(report, self.trigger)
                .into_iter()
                .map(|row| Self::entry(&p, row))
                .collect(),
        };
        let refresh = Self::refresh_button(&p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.detect(cx)));
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_6_PX))
            .child(
                div()
                    .px(px(SPACE_6_PX))
                    .row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_12_PX))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.on_surface_variant.hsla())
                            .child(t("Lock PAM stack")),
                    )
                    .child(refresh),
            )
            .child(
                div()
                    .row()
                    .flex_col()
                    .py(px(SPACE_4_PX))
                    .rounded(px(RADIUS_18_PX))
                    .bg(p.surface_container.hsla())
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_ui::lock::pam_inspect::{FALLBACK_SERVICE, LOCK_SERVICE};

    #[test]
    fn describes_biometric_ready_dedicated_service() {
        let report = LockPamReport {
            service: LOCK_SERVICE,
            file: Some("/etc/pam.d/mandara-lock".into()),
            using_fallback: false,
            fingerprint: None,
            state: LockPamState::BiometricReady {
                modules: vec![DetectedModule {
                    module: "pam_fprintd.so".into(),
                    kind: BiometricKind::Fingerprint,
                    file: "/etc/pam.d/mandara-lock".into(),
                }],
            },
        };
        let off = describe_report(&report, LockBiometricTrigger::Off);
        // The reader in the password's own service: a third row says so.
        assert_eq!(off.len(), 3);
        assert_eq!(off[2].tone, Tone::Warn);
        assert_eq!(off[0].tone, Tone::Ok);
        assert_eq!(off[1].tone, Tone::Ok);
        assert!(off[1].subtitle.contains("pam_fprintd.so"));
        assert!(off[1].subtitle.contains("On Enter"));

        let wake = describe_report(&report, LockBiometricTrigger::OnWake);
        assert!(wake[1].subtitle.contains("/etc/pam.d/"));
    }

    #[test]
    fn a_fingerprint_service_of_its_own_needs_no_warning() {
        let report = LockPamReport {
            service: LOCK_SERVICE,
            file: Some("/etc/pam.d/mandara-lock".into()),
            using_fallback: false,
            fingerprint: Some("/etc/pam.d/mandara-lock-fingerprint".into()),
            state: LockPamState::PasswordOnly,
        };
        for trigger in [LockBiometricTrigger::Auto, LockBiometricTrigger::OnWake] {
            let rows = describe_report(&report, trigger);
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|row| row.tone == Tone::Ok));
            assert!(rows[1].title.contains("mandara-lock-fingerprint"));
        }
        // Installed isn't in use.
        let off = describe_report(&report, LockBiometricTrigger::Off);
        assert_eq!(off.len(), 3);
        assert_eq!(off[2].tone, Tone::Neutral);
        assert!(off[2].subtitle.contains("not used"));
    }

    #[test]
    fn a_reader_left_in_the_passwords_service_keeps_its_warning() {
        let report = LockPamReport {
            service: LOCK_SERVICE,
            file: Some("/etc/pam.d/mandara-lock".into()),
            using_fallback: false,
            fingerprint: Some("/etc/pam.d/mandara-lock-fingerprint".into()),
            state: LockPamState::BiometricReady {
                modules: vec![DetectedModule { module: "pam_fprintd.so".into(), kind: BiometricKind::Fingerprint, file: "/etc/pam.d/mandara-lock".into() }],
            },
        };
        let rows = describe_report(&report, LockBiometricTrigger::Auto);
        assert_eq!(rows.last().map(|row| row.tone), Some(Tone::Warn));
    }

    #[test]
    fn password_only_warns_only_when_trigger_is_enabled() {
        let report = LockPamReport {
            service: FALLBACK_SERVICE,
            file: Some("/etc/pam.d/login".into()),
            using_fallback: true,
            fingerprint: None,
            state: LockPamState::PasswordOnly,
        };
        let off = describe_report(&report, LockBiometricTrigger::Off);
        assert_eq!(off[0].tone, Tone::Neutral);
        assert_eq!(off[1].tone, Tone::Neutral);
        let on_enter = describe_report(&report, LockBiometricTrigger::OnEnter);
        assert_eq!(on_enter[1].tone, Tone::Warn);
        assert!(on_enter[1].subtitle.contains("pam_fprintd"));
    }

    #[test]
    fn missing_and_unreadable_states_surface_clear_tones() {
        let missing = LockPamReport {
            service: FALLBACK_SERVICE,
            file: None,
            using_fallback: true,
            fingerprint: None,
            state: LockPamState::Missing,
        };
        let rows = describe_report(&missing, LockBiometricTrigger::Off);
        assert_eq!(rows[0].tone, Tone::Error);
        assert_eq!(rows[1].tone, Tone::Error);

        let unreadable = LockPamReport {
            service: LOCK_SERVICE,
            file: Some("/etc/pam.d/mandara-lock".into()),
            using_fallback: false,
            fingerprint: None,
            state: LockPamState::Unreadable { error: "permission denied".into() },
        };
        let rows = describe_report(&unreadable, LockBiometricTrigger::OnWake);
        assert_eq!(rows[0].tone, Tone::Warn);
        assert_eq!(rows[1].tone, Tone::Warn);
        assert!(rows[1].subtitle.contains("permission denied"));
    }
}
