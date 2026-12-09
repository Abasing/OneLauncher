use freya::animation::{AnimNum, Ease, Function, OnCreation, OnFinish, use_animation};
use freya::{prelude::*, router::*};

use crate::AppAssets;
use crate::Route;
use crate::components::{Button, progress_track};
use crate::hooks::use_dispatch;
use crate::hooks::{
    terms_document, terms_is_loading, use_launcher, use_notifications_snapshot,
    use_settings_snapshot, use_splash, use_terms,
};
use crate::i18n::{t, tf};
use crate::theme::{colors, rounded, text_size};

/// Startup is a sequence of boolean gates, not measurable work, so the bar steps
/// once per gate the launcher clears instead of tracking bytes
const STARTUP_STEPS: u8 = 3;

#[derive(PartialEq)]
struct RecoveryActions {
    snapshots: usize,
    in_onedrive: bool,
}

impl Component for RecoveryActions {
    fn render(&self) -> impl IntoElement {
        let actions = use_dispatch();
        let snapshots = self.snapshots;

        let restore = actions.clone();
        let rescue = actions.clone();

        let mut row = rect()
            .horizontal()
            .cross_align(Alignment::Center)
            .spacing(8.)
            .child(
                Button::new()
                    .secondary()
                    .small()
                    .on_press(|_| crate::recovery::open_data_folder())
                    .text(t("oneclient.startup.recovery.open_data_folder")),
            );

        if self.in_onedrive {
            row = row.child(
                Button::new()
                    .primary()
                    .small()
                    .on_press(move |_| {
                        rescue.rescue_data_dir();
                        let _ = RouterContext::get().replace(Route::Relocating {});
                    })
                    .text(t("oneclient.startup.recovery.leave_onedrive")),
            );
        }

        if snapshots > 0 {
            row = row.child(
                Button::new()
                    .primary()
                    .small()
                    .on_press(move |_| crate::recovery::restore_latest(&restore))
                    .text(t("oneclient.startup.recovery.restore_backup")),
            );
        }

        row.child(
            Button::new()
                .danger()
                .small()
                .on_press(move |_| crate::recovery::reset(&actions))
                .text(t("oneclient.startup.recovery.reset_database")),
        )
    }
}

#[derive(PartialEq)]
pub struct Startup;

impl Component for Startup {
    fn render(&self) -> impl IntoElement {
        let launcher = use_launcher();
        let settings = use_settings_snapshot();
        let notifications = use_notifications_snapshot();
        let terms = use_terms();
        let splash = use_splash();

        let intro = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            AnimNum::new(0., 1.)
                .time(620)
                .ease(Ease::Out)
                .function(Function::Cubic)
        });

        let pulse = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(0.82, 1.0)
                .time(1600)
                .ease(Ease::InOut)
                .function(Function::Sine)
        });

        let logo = use_memo(|| AppAssets::get_bytes("logo.svg").unwrap_or_default());

        if launcher.needs_location {
            let _ = RouterContext::get().replace(Route::OnboardingWelcome {});
            return rect().into_element();
        }

        if launcher.ready && !terms_is_loading(&terms) {
            let document = terms_document(&terms);
            let required_terms = document.as_ref().map(|doc| doc.version).unwrap_or(1);
            let required_privacy = document
                .as_ref()
                .map(|doc| doc.privacy_version())
                .unwrap_or(1);

            let stale = settings.settings.accepted_tos_version < required_terms
                || settings.settings.accepted_privacy_version < required_privacy;

            let destination = if !settings.settings.seen_onboarding {
                Route::OnboardingWelcome {}
            } else if settings.settings.declined_tos {
                Route::Home {}
            } else if stale {
                Route::OnboardingTerms {}
            } else {
                Route::Home {}
            };

            let heading_to_onboarding = matches!(destination, Route::OnboardingWelcome { .. });
            let heading_to_terms = matches!(destination, Route::OnboardingTerms { .. });
            if !heading_to_onboarding || !launcher.fetching {
                // Raise the splash curtain so the hard route swap is hidden until Home settles onboarding animates itself
                if !heading_to_onboarding && !heading_to_terms {
                    #[cfg(test)]
                    boot_repro_tests::mark_curtain_raised();
                    let mut active = splash.active;
                    let mut home_ready = splash.home_ready;
                    home_ready.set(false);
                    active.set(true);
                }
                let _ = RouterContext::get().replace(destination);
                return rect().into_element();
            }
        }

        let active = notifications.inbox.iter().find(|entry| entry.is_loading);

        let (message, detail, step): (String, Option<String>, u8) =
            if let Some(err) = launcher.error.as_deref() {
                let step = if launcher.ready { 2 } else { 1 };
                (
                    t("oneclient.startup.error").to_string(),
                    Some(err.to_string()),
                    step,
                )
            } else if let Some(entry) = active {
                let detail = entry
                    .tasks
                    .iter()
                    .find(|t| t.total == 0 || t.current < t.total)
                    .map(|t| t.label.clone())
                    .or_else(|| entry.progress.map(|(c, t)| format!("{c} / {t}")));
                (entry.title.clone(), detail, 3)
            } else if launcher.ready {
                (t("oneclient.startup.fetching").to_string(), None, 2)
            } else {
                (t("oneclient.startup.starting").to_string(), None, 1)
            };

        let is_error = launcher.error.is_some();

        let appear = intro.get().value();
        let rise = (1.0 - appear) * 16.;
        let breath = pulse.read().value();

        let dot_color = if is_error {
            colors::danger()
        } else {
            colors::brand()
        };

        let filled = f32::from(step) / f32::from(STARTUP_STEPS + 1) * 100.;

        let progress = rect().width(Size::px(288.)).child(progress_track(
            filled,
            4.,
            dot_color,
            colors::fg_primary().with_a(30),
        ));

        let loading_row = rect()
            .horizontal()
            .cross_align(Alignment::Center)
            .spacing(9.)
            .child(
                rect()
                    .width(Size::px(8.))
                    .height(Size::px(8.))
                    .corner_radius(rounded(4.))
                    .background(dot_color),
            )
            .child(
                label()
                    .text(message)
                    .font_size(text_size(14.))
                    .color(colors::fg_primary().with_a(180)),
            );

        let mut content = rect()
            .center()
            .vertical()
            .spacing(14.)
            .child(
                SvgViewer::new(("logo.svg", logo.read().cloned()))
                    .show_loader(false)
                    .width(Size::px(288.))
                    .height(Size::px(60.))
                    .color(colors::fg_primary()),
            )
            .child(
                label()
                    .text(t("oneclient.startup.tagline"))
                    .font_size(text_size(15.))
                    .color(colors::fg_primary().with_a(140)),
            )
            .child(rect().height(Size::px(14.)))
            .child(loading_row)
            .child(progress);

        if let Some(detail) = detail {
            content = content.child(
                label()
                    .text(detail)
                    .font_size(text_size(12.))
                    .max_lines(if is_error { 4 } else { 1 })
                    .color(colors::fg_secondary().with_a(180)),
            );
        }

        if is_error {
            if launcher.in_onedrive {
                content = content.child(
                    label()
                        .text(t("oneclient.startup.recovery.onedrive"))
                        .width(Size::px(420.))
                        .text_align(TextAlign::Center)
                        .font_size(text_size(12.))
                        .max_lines(4)
                        .color(colors::code_warn()),
                );
            }

            content = content
                .child(rect().height(Size::px(6.)))
                .child(RecoveryActions {
                    snapshots: launcher.snapshots,
                    in_onedrive: launcher.in_onedrive,
                })
                .child(
                    label()
                        .text(tf("oneclient.startup.data_safe", &[&launcher.data_dir]))
                        .font_size(text_size(11.))
                        .max_lines(2)
                        .color(colors::fg_secondary().with_a(130)),
                );
        }

        let content = content
            .position(Position::new_absolute())
            .width(Size::fill())
            .height(Size::fill())
            .center()
            .opacity(appear * breath)
            .margin(Gaps::new(rise, 0., 0., 0.));

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(colors::page())
            .window_drag()
            .child(content)
            .into_element()
    }
}


#[cfg(test)]
mod boot_repro_tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use freya::prelude::*;
    use freya::radio::{RadioStation, use_radio};
    use freya_testing::prelude::*;

    use crate::state::{AppChannel, AppState};

    use crate::{
        ConfirmLinkOverlay, DisableConfirmState, DisableDependentsOverlay, EssentialConfirmOverlay,
        EssentialGuardState, EventPump, LinkConfirmState, SplashState, StartMaximizedState, theme,
        translations, use_provide_actions, use_provide_disable_confirm, use_provide_essential_guard,
        use_provide_link_confirm, use_provide_start_maximized, use_provide_station,
        use_settings_snapshot,
    };
    use crate::{router as app_router, Actions};

    /// Mirrors the production root (`OneClientApp` in main.rs): the event pump
    /// and the real `start_launcher` pipeline run, so queries, signals and
    /// radio writes behave exactly like a real boot
    fn test_root() -> impl IntoElement {
        let station = use_provide_station(AppState::default);
        STATION_SINK.with(|cell| *cell.borrow_mut() = Some(station));

        let (signals_tx, signals_rx) = tokio::sync::mpsc::unbounded_channel();
        let (events_bus, events_rx) = oneclient_events::EventBus::channel();
        let actions = use_hook(move || {
            let actions = Actions::new(station, signals_tx, events_bus.clone());

            spawn_global(
                EventPump {
                    events: events_rx,
                    signals: signals_rx,
                    station,
                    actions: actions.clone(),
                }
                .run(),
            );

            let startup = actions.clone();
            spawn_global(async move {
                match crate::events::start_launcher(station, events_bus).await {
                    Ok(()) => {
                        startup.sync_bundles();
                        startup.start_cloud_sync();
                        Actions::check_sessions();
                    }
                    Err(err) => {
                        crate::events::report_startup_failure(&station, &err);
                    }
                }
            });

            actions
        });
        use_provide_actions(&actions);

        let link_confirm = use_state(|| None::<String>);
        use_provide_link_confirm(LinkConfirmState(link_confirm));

        let disable_confirm = use_state(|| None);
        use_provide_disable_confirm(DisableConfirmState(disable_confirm));

        let essential_guard = use_state(|| None);
        use_provide_essential_guard(EssentialGuardState(essential_guard));

        use_provide_start_maximized(StartMaximizedState(false));

        let mut palette_revision = use_state(|| 0u32);
        theme::colors::bind_revision(palette_revision);
        let appearance = use_settings_snapshot().settings;
        let theme_id = theme::system_aware(&appearance.theme, false);
        theme::colors::apply(&theme_id, appearance.accent_color.as_deref());
        theme::set_scale_factor(1.0);
        let deps = (theme_id, appearance.accent_color.clone(), 1.0f32.to_bits());
        use_side_effect_with_deps(&deps, move |_| {
            *palette_revision.write() += 1;
        });

        let mut language_revision = use_state(|| 0u32);
        translations::bind_revision(language_revision);
        use_hook(move || {
            let mut rx = translations::subscribe();
            spawn(async move {
                while rx.changed().await.is_ok() {
                    *language_revision.write() += 1;
                }
            });
        });
        use_side_effect_with_deps(&appearance.language, |language| {
            translations::select(language.clone());
        });

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .font_family(theme::font())
            .font_size(theme::text_size(16.))
            .child(ConfirmLinkOverlay)
            .child(DisableDependentsOverlay)
            .child(EssentialConfirmOverlay)
            .child(app_router())
            .child(RouteProbe)
    }

    /// Reports what the boot observed so the test can assert the splash handed
    /// over to Home. Outside the router subtree the router context is not
    /// reachable, so the curtain raise Startup performs right before
    /// navigating is the observed handover signal
    #[derive(PartialEq)]
    struct RouteProbe;

    impl Component for RouteProbe {
        fn render(&self) -> impl IntoElement {
            let launcher = use_radio(AppChannel::Launcher).read().launcher.clone();
            PROBE_SINK.with(|cell| {
                if let Some(sink) = cell.borrow().as_ref() {
                    let mut guard = sink.lock().unwrap();
                    guard.last = format!(
                        "ready={} fetching={} syncing={}",
                        launcher.ready, launcher.fetching, launcher.syncing_bundles
                    );
                    if let Some(splash) = try_consume_root_context::<SplashState>()
                        && *splash.active.peek()
                    {
                        guard.ever_handover = true;
                    }
                }
            });
            rect()
        }
    }

    #[derive(Clone, Debug, Default)]
    struct ProbeState {
        last: String,
        ever_handover: bool,
    }

    thread_local! {
        static PROBE_SINK: std::cell::RefCell<Option<Arc<Mutex<ProbeState>>>> =
            const { std::cell::RefCell::new(None) };
        static STATION_SINK: std::cell::RefCell<Option<RadioStation<AppState, AppChannel>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Called by the splash when it raises the curtain right before handing over
    /// to the destination route. The probe component only re-renders on
    /// Launcher-channel writes, and the only write that used to come after the
    /// handover was the bundle sync finishing, so the observation waited on
    /// network I/O unrelated to what this test checks and went stale whenever
    /// that sync was slow or unreachable.
    pub(super) fn mark_curtain_raised() {
        PROBE_SINK.with(|cell| {
            if let Some(sink) = cell.borrow().as_ref() {
                sink.lock().unwrap().ever_handover = true;
            }
        });
    }

    fn station_ready() -> bool {
        STATION_SINK.with(|cell| {
            cell.borrow()
                .as_ref()
                .is_some_and(|station| station.peek().launcher.ready)
        })
    }

    /// A full production boot of an existing install: the real `start_launcher`
    /// pipeline runs, a signed-in offline account and provisioned clusters
    /// exist, and the splash must hand over to a fully rendered Home without
    /// panicking. Regression guard for the startup hook panic reported on
    /// Windows.
    #[test]
    fn booting_a_provisioned_install_reaches_home_without_panicking() {
        // Isolated data dir so the test never touches a real install
        let temp: PathBuf =
            std::env::temp_dir().join(format!("oneclient-boot-repro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        oneclient_common::paths::set_launcher_dir(temp.clone());

        // A signed-in Microsoft-kind account (future expiry so no renewal is attempted) before the launcher boots, so the very first
        // queries see it just like an existing install does
        std::fs::write(
            temp.join("auth.json"),
            r#"{
                "users": {
                    "11111111-1111-4111-8111-111111111111": {
                        "id": "11111111-1111-4111-8111-111111111111",
                        "username": "Abasing",
                        "access_token": "offline-token",
                        "refresh_token": "offline-refresh",
                        "expires": "2030-01-01T00:00:00Z",
                        "kind": "Microsoft"
                    }
                },
                "default_user": "11111111-1111-4111-8111-111111111111"
            }"#,
        )
        .unwrap();

        // Production boots freya inside a multi-thread tokio runtime; UI code
        // freely tokio::spawns, so the repro needs the same ambient reactor
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .expect("test tokio runtime");
        let _runtime = runtime.enter();

        let sink = Arc::new(Mutex::new(ProbeState::default()));
        PROBE_SINK.with(|cell| *cell.borrow_mut() = Some(Arc::clone(&sink)));
        STATION_SINK.with(|cell| *cell.borrow_mut() = None);

        std::fs::create_dir_all("/tmp/oneclient-boot-probe").unwrap();

        let mut runner = TestingRunner::new(test_root, Size2D::new(1280., 800.), |_| {}, 1.0).0;

        // Boot until the real start_launcher reports ready
        let mut ready = false;
        for _ in 0..400 {
            runner.poll_n(Duration::from_millis(16), 1);
            if station_ready() {
                ready = true;
                break;
            }
        }
        runner.render_to_file("/tmp/oneclient-boot-probe/real-boot.png");
        eprintln!("[boot] ready={ready} probe={:?}", sink.lock().unwrap().last);

        // Provision exactly like the first ever run of the launcher did
        runtime.block_on(async {
            let Ok(state) = crate::launcher::state() else {
                eprintln!("[boot] launcher state missing, start_launcher likely failed");
                return;
            };
            let _ = state.auth.add_offline_account("Abasing".to_string()).await;
            let global = state.settings.read().global_game_settings.clone();
            for name in ["Fresh 1.8.9", "Fresh 1.21.1"] {
                let options = oneclient_core::clusters::CreateClusterOptions::new(
                    name,
                    "1.8.9",
                    oneclient_common::domain::GameLoader::Fabric,
                );
                if let Err(err) = state.clusters.create(&global, options).await {
                    eprintln!("[boot] cluster create failed: {err:#}");
                }
            }
            crate::hooks::invalidate_profile_queries().await;
            state
                .services
                .events
                .signal(oneclient_events::Signal::ClustersChanged);
        });

        // Complete onboarding the way an existing install has it
        STATION_SINK.with(|cell| {
            let mut station = cell.borrow().expect("station must be provided");
            let mut guard = station.write_channel(AppChannel::Settings);
            guard.settings.settings.seen_onboarding = true;
            guard.settings.settings.accepted_tos_version = u32::MAX;
            guard.settings.settings.accepted_privacy_version = u32::MAX;
            guard.settings.status = crate::state::AsyncStatus::Ready;
        });

        // Give the splash the time to hand over to Home
        runner.poll_n(Duration::from_millis(16), 500);
        runner.render_to_file("/tmp/oneclient-boot-probe/real-home.png");

        let probe = sink.lock().unwrap().clone();
        PROBE_SINK.with(|cell| *cell.borrow_mut() = None);
        STATION_SINK.with(|cell| *cell.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&temp);
        eprintln!("[boot] final probe={probe:?}");
        assert!(
            probe.ever_handover,
            "the splash must hand over to Home, last observed: {:?}",
            probe.last
        );
    }
}
