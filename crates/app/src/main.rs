//! Process entry point.
//!
//! Order of operations, following the fastframe app pattern:
//! 1. the self-update helper intercept (`--apply-update`) runs and exits on
//!    its own, before any lock or log file is touched;
//! 2. a second launch hands its `atlascommerce://` link to the running
//!    instance through the single-instance slot and exits;
//! 3. logging, folders and persisted state come up;
//! 4. the fastframe [`Shell`] owns the [`AtlasApp`] and recreates the
//!    eframe window whenever the tray asks for it after a hide-to-tray.

// Release builds on Windows are pure GUI programs: no console window opens
// alongside the app (debug builds keep it for logs). Same attribute as the
// Spotifast entry point.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod diagnostics;

use std::sync::{Arc, Mutex};

use atlas_core::session::load_session;
use atlas_core::{
    APP_ID, APP_NAME, AccountStore, AppPaths, DeviceIdentity, JobRunner, SLUG, ServerStore,
    Settings,
};
use atlas_ui::tray::TrayHandle;
use atlas_ui::{AtlasApp, EframeShell};
use clap::Parser;
use fastframe_autostart::{Autostart, State as AutostartState};
use fastframe_instance::{Claim, Slot};
use fastframe_notifications::App as NotificationApp;
use fastframe_shell::{Shell, Waker};
use fastframe_update::Launch;

/// Command line. The OS protocol handler launches the binary with the
/// `atlascommerce://…` URL as its sole positional argument.
#[derive(Debug, Parser)]
#[command(name = "atlas-commerce-desktop", version, about)]
struct Cli {
    /// A verify-link or QR deep link (`atlascommerce://…` or an https URL).
    #[arg(value_name = "LINK")]
    link: Option<String>,

    /// Open a route in a detached Atlas window (used by tab tear-off; no
    /// credentials or tokens are passed on the command line).
    #[arg(long = "detached-window", value_name = "PATH", hide = true)]
    detached_window: Option<String>,

    /// Start without a window, in the notification area. Used by the
    /// login item; mirrors `fastframe_autostart::START_HIDDEN`.
    #[arg(long = "start-hidden")]
    start_hidden: bool,

    /// Log more detail.
    #[arg(short, long)]
    verbose: bool,

    /// Force the egui/fastframe shell on Windows or macOS. The packaged
    /// default on those platforms is the local Wry WebView host; Linux always
    /// uses the egui fallback because its WebView host is compile-time gated.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[arg(long)]
    egui: bool,
}

/// Conditions where the Windows/macOS Wry default intentionally defers to the
/// existing egui shell instead of dropping a deep link or tray launch.
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupHandoffFallback {
    DeepLink,
    StartHidden,
    MissingHttpsServer,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl StartupHandoffFallback {
    fn message(self) -> &'static str {
        match self {
            Self::DeepLink => "deep-link handoff is not wired into the WebView shell yet",
            Self::StartHidden => "hidden tray launch is not wired into the WebView shell yet",
            Self::MissingHttpsServer => {
                "no configured HTTPS server is available for the WebView bridge"
            }
        }
    }

    fn log_line(self) -> String {
        format!("using egui fallback for this launch: {}", self.message())
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn startup_handoff_fallback(
    has_deep_link: bool,
    start_hidden: bool,
    has_https_server: bool,
) -> Option<StartupHandoffFallback> {
    if has_deep_link {
        Some(StartupHandoffFallback::DeepLink)
    } else if start_hidden {
        Some(StartupHandoffFallback::StartHidden)
    } else if !has_https_server {
        Some(StartupHandoffFallback::MissingHttpsServer)
    } else {
        None
    }
}

fn main() -> eframe::Result<()> {
    // The installer uses the packaged binary before installation. This path
    // exits before logging, user data, vault or the single-instance slot.
    let mut args = std::env::args_os();
    let _executable = args.next();
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--installer-probe")) {
        let origin = args.next();
        let ok = args.next().is_none()
            && origin
                .and_then(|value| value.into_string().ok())
                .is_some_and(|origin| atlas_ui::server_probe::installer_check(&origin));
        std::process::exit(if ok { 0 } else { 1 });
    }
    // 1. Update helper first: it may install a downloaded release and exit.
    let launch: Launch = fastframe_update::intercept(&atlas_ui::update::CONFIG);
    let cli = Cli::parse_from(&launch.arguments);
    let fastframe_update::Launch {
        arguments: _,
        receipt,
        error: launch_error,
        // The helper's diagnostic can contain local paths; do not log it.
        failure: _,
    } = launch;

    // 2. Single instance. The running copy serves this slot on its own
    //    thread; a second launch only hands a request over and leaves. The
    //    waker must exist before the claim: the slot handler runs on another
    //    thread and has to wake a hidden instance out of its headless wait.
    let incoming = Arc::new(Mutex::new(Vec::<String>::new()));
    let queue = Arc::clone(&incoming);
    let waker = Waker::default();
    let handler_waker = waker.clone();
    let slot = Slot::new(APP_ID);
    let request = match cli.link.as_deref() {
        Some(link) => format!("open-link:{link}"),
        None => "show".to_owned(),
    };
    let _guard = if cli.detached_window.is_some() {
        None
    } else {
        Some(
            match slot.claim(&request, move |request| {
                if let Some(link) = request.strip_prefix("open-link:")
                    && let Ok(mut queue) = queue.lock()
                {
                    queue.push(link.to_owned());
                } else if request == "show"
                    && let Ok(mut queue) = queue.lock()
                {
                    // Plain second launch: ask the running instance to unhide.
                    log::info!("Received request to show the running instance");
                    queue.push(atlas_ui::SHOW_REQUEST.to_owned());
                }
                // Always wake the running instance; it decides what the request means.
                handler_waker.wake();
                Some("ok".to_owned())
            }) {
                Claim::First(guard) => guard,
                Claim::Running(_) | Claim::Declined | Claim::Unanswered => {
                    log::info!("Atlas Commerce Desktop is already running");
                    return Ok(());
                }
                _ => {
                    eprintln!("Unknown single-instance claim result; refusing to start");
                    std::process::exit(1);
                }
            },
        )
    };

    // 3. Folders and logging.
    let paths = AppPaths::discover();
    if let Err(error) = paths.ensure() {
        eprintln!("unable to create application folders: {error}");
    }
    let filter = if cli.verbose {
        "debug,atlas=debug,reqwest=info"
    } else {
        "warn,atlas=info,fastframe_fonts=info"
    };
    if let Err(error) = fastframe_log::Logging::new(SLUG, env!("CARGO_PKG_VERSION"))
        .filter(filter)
        .file(paths.log_file())
        .panic_log(paths.panic_log())
        .panic_message(fastframe_log::PanicMessage::Redacted(
            fastframe_log::redact::links,
        ))
        .init()
    {
        eprintln!("logging unavailable: {error}");
    }
    log::info!(
        "starting {} v{} on {}-{}",
        APP_NAME,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );

    diagnostics::log_environment();

    // 4. Persisted state. No password is ever read here — only the token.
    let mut settings = Settings::load(&paths.settings_file());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    if settings.observe_version(env!("CARGO_PKG_VERSION"), now)
        && let Err(error) = settings.save(&paths.settings_file())
    {
        log::warn!("unable to save version history: {error}");
    }
    let locale = atlas_ui::i18n::Locale::from_tag(&settings.language);
    let mut servers = ServerStore::load(&paths.servers_file());
    // The Windows installer writes `server.json` beside the executable. It is
    // imported once, locks the installation to that server, and is deleted.
    // Setups without an installer prompt lock their first choice instead.
    if let Ok(executable) = std::env::current_exe()
        && let Some(folder) = executable.parent()
        && servers
            .import_install_file(&folder.join("server.json"))
            .is_some()
    {
        if let Err(error) = servers.save(&paths.servers_file()) {
            eprintln!("unable to save the installer's server choice: {error}");
        }
        log::info!("server fixed by the installer");
    }
    // Managed Linux/macOS deployments have no installer page: an
    // environment variable provisioned by the package or MDM tooling fixes
    // the address before first launch, exactly like the Windows wizard.
    if servers.selected_url().is_none()
        && let Ok(url) = std::env::var("ATLAS_SERVER_URL")
        && servers.apply_install_choice(&url, "").is_some()
    {
        if let Err(error) = servers.save(&paths.servers_file()) {
            eprintln!("unable to save ATLAS_SERVER_URL: {error}");
        }
        log::info!("server fixed by ATLAS_SERVER_URL");
    }
    // Existing installations retain their configured server and no longer
    // expose a server switch. Reprovisioning is an installer operation.
    if !servers.is_locked() && servers.lock_current() {
        if let Err(error) = servers.save(&paths.servers_file()) {
            eprintln!("unable to lock the existing server: {error}");
        }
        log::info!("existing installation locked to its saved server");
    }
    let identity = DeviceIdentity::load_or_create(&paths.device_file());

    // The packaged Windows/macOS entry point is the local Wry WebView shell.
    // It needs a configured HTTPS server and the bundled verified web-dist
    // produced from the external web core. If any prerequisite is absent,
    // report the explicit reason and continue into the egui fallback rather
    // than pretending that a WebView was mounted.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    if !cli.egui {
        let https_server = servers
            .selected_url()
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned);
        if let Some(fallback) =
            startup_handoff_fallback(cli.link.is_some(), cli.start_hidden, https_server.is_some())
        {
            let line = fallback.log_line();
            log::warn!("{line}");
            eprintln!("{line}");
        } else if let Some(server) = https_server.as_deref() {
            if let Some(path) = cli.detached_window.as_deref() {
                // Route only; DesktopBridge reads the session from the OS vault.
                unsafe { std::env::set_var("ATLAS_DETACHED_PATH", path) };
            }
            match atlas_webview_host::bundled_web_dist_dir() {
                Ok(dist) => {
                    log::info!("Startup: launching the default Wry WebView shell");
                    match atlas_webview_host::native::run(
                        &dist,
                        server,
                        identity.fingerprint(),
                        false,
                    ) {
                        Ok(()) => return Ok(()),
                        Err(error) => {
                            log::error!(
                                "Wry WebView shell unavailable; continuing with egui fallback: {error}"
                            );
                            eprintln!(
                                "Wry WebView shell unavailable; continuing with egui fallback: {error}"
                            );
                        }
                    }
                }
                Err(error) => {
                    log::error!(
                        "bundled web-dist unavailable; continuing with egui fallback: {error}"
                    );
                    eprintln!(
                        "bundled web-dist unavailable; continuing with egui fallback: {error}"
                    );
                }
            }
        }
    } else {
        log::info!("--egui requested; using the egui/fastframe shell");
    }

    let accounts = AccountStore::load(&paths.accounts_file());
    let restore_mode = servers
        .selected_url()
        .filter(|_| !servers.requires_verification)
        .map(|base| {
            atlas_core::vault_authority::restore_mode(&paths.legacy_authority_file(), base)
        });
    let session = if matches!(
        restore_mode,
        Some(atlas_core::vault_authority::RestoreMode::Legacy)
    ) {
        servers
            .selected_url()
            .and_then(|base| load_session(&paths.session_file(), base))
    } else {
        None
    };

    // 5. Process-wide services. The waker was created before the single-
    //    instance claim so the slot handler shares this exact instance.
    let runner = JobRunner::new();
    // Kept for the shell: the app receives one clone (moved in below), and
    // every clone shares the same context slot and headless alarm.
    let shell_waker = waker.clone();
    let power = fastframe_power::Power::spawn({
        let waker = waker.clone();
        move || waker.wake()
    });
    // The handle moves into the app, which drains it on the UI thread; on
    // macOS the status item is created/attached by the shell lifecycle.
    let tray = TrayHandle::spawn(locale, {
        let waker = waker.clone();
        move || waker.wake()
    });
    // On Linux a panel may register the item a moment later, so the mere
    // existence of a tray host decides whether close may hide to it.
    let tray_available = tray.is_some();

    let notifications = NotificationApp::new(APP_ID, APP_NAME)
        .desktop_entry(SLUG)
        .icon(SLUG);
    let notifications = fastframe_notifications::Client::new(notifications).ok();

    // Registry / file-system call: off the thread that will become the UI.
    let autostart = Autostart::new(SLUG, APP_NAME).hidden_argument("--start-hidden");
    let autostart_state = std::thread::scope(|scope| scope.spawn(|| autostart.state()).join())
        .unwrap_or(AutostartState::Off);

    // A link given to the first instance travels the same queue as handoffs.
    if let Some(link) = cli.link.clone()
        && let Ok(mut queue) = incoming.lock()
    {
        queue.push(link);
    }

    // Restore only a token bound to the selected server; expired tokens are
    // rejected by the server and cleared by the normal session guard.
    let mut app = AtlasApp::new(
        paths, runner, identity, settings, servers, session, accounts, waker, power, incoming, tray,
    );
    if matches!(
        restore_mode,
        Some(atlas_core::vault_authority::RestoreMode::Vault)
    ) && let Some(server) = app.server_store.selected_url().map(str::to_owned)
    {
        app.begin_vault_restore(server);
    }
    app.tray_available = tray_available;
    app.autostart_state = autostart_state;
    app.notifications = notifications;
    // The receipt lives on the app (Spotifast's pattern): it is taken once
    // by the first window's first frame, surviving hide-to-tray recreations.
    app.update_receipt = receipt;
    if let Some(message) = launch_error {
        app.notice(format!("Mise à jour : {message}"));
    }
    // Restore the authenticated client before the splash gate decides where
    // to go. A dead token is caught later by the session-binding guard.
    app.rebuild_client();

    // Custom title bar: init reads the platform button layout, then the
    // user's setting decides whether the OS frame is removed.
    fastframe_titlebar::init();
    let titlebar_enabled = app.settings.custom_titlebar;
    fastframe_titlebar::set_enabled(titlebar_enabled);

    let start_hidden = cli.start_hidden && cli.link.is_none() && tray_available;
    // The shell pumps AppKit during headless sleep on macOS.
    let shell = Shell::new(app, &shell_waker).start_hidden(start_hidden);

    log::info!("Startup: entering desktop shell (start hidden: {start_hidden})");
    shell.run(move |lease| {
        let custom_titlebar = lease.peek(|app| app.settings.custom_titlebar);
        let options = native_options(custom_titlebar);
        log::info!("Startup: creating native window");
        eframe::run_native(
            APP_NAME,
            options,
            Box::new(move |cc| Ok(Box::new(EframeShell::new(lease, &cc.egui_ctx)))),
        )
    })
}

/// Builds the main window's viewport: dark-safe defaults, a minimum size for
/// the two-column shell, and no native frame when the app draws its own.
fn native_options(custom_titlebar: bool) -> eframe::NativeOptions {
    #[cfg(target_os = "linux")]
    let app_id = fastframe_desktop::desktop_entry(SLUG);
    #[cfg(not(target_os = "linux"))]
    let app_id = SLUG;

    let viewport = egui::ViewportBuilder::default()
        // Pre-login base title; the app promotes it to
        // "Atlas Commerce — <serveur>" once a server is selected.
        .with_title("Atlas Commerce")
        .with_app_id(app_id)
        // Default 1280×800 keeps the rail above its 1180 px collapse
        // breakpoint at first launch. The compact rail and wrapping content
        // also permit a smaller desktop window without horizontal scrolling.
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([720.0, 520.0])
        .with_decorations(!custom_titlebar)
        // Request a visible window. Eframe's native integration already
        // creates it hidden until the first rendered frame; marking the
        // viewport itself hidden can leave Windows waiting for a repaint of
        // a window that the compositor considers occluded.
        .with_visible(true);
    // Alpha-capable surface is required for DWM material to be visible. The
    // shell still paints an opaque fallback unless the effect is applied.
    #[cfg(target_os = "windows")]
    let viewport = viewport.with_transparent(true);
    // Runtime window/taskbar icon (Linux window managers and any Windows
    // shell path that ignores the embedded resource). macOS takes its Dock
    // icon from the bundle, so setting one there would only flatten it.
    #[cfg(not(target_os = "macos"))]
    let viewport = viewport.with_icon(atlas_ui::tray::window_icon());
    // With a drawn title bar the content runs to the top edge; the shell
    // leaves room for the platform's caption buttons itself. Keep the native
    // frame untouched when the user disabled the custom title bar.
    let viewport = if custom_titlebar {
        viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
    } else {
        viewport
    };

    eframe::NativeOptions {
        viewport,
        ..Default::default()
    }
}

#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
mod startup_handoff_tests {
    use super::*;

    #[test]
    fn deep_link_and_start_hidden_keep_the_explicit_logged_egui_fallback() {
        let deep_link = startup_handoff_fallback(true, false, true).unwrap();
        assert_eq!(deep_link, StartupHandoffFallback::DeepLink);
        assert!(
            deep_link
                .log_line()
                .contains("deep-link handoff is not wired")
        );
        assert!(
            deep_link
                .log_line()
                .starts_with("using egui fallback for this launch:")
        );

        let start_hidden = startup_handoff_fallback(false, true, true).unwrap();
        assert_eq!(start_hidden, StartupHandoffFallback::StartHidden);
        assert!(
            start_hidden
                .log_line()
                .contains("hidden tray launch is not wired")
        );
        assert!(
            start_hidden
                .log_line()
                .starts_with("using egui fallback for this launch:")
        );

        let missing_server = startup_handoff_fallback(false, false, false).unwrap();
        assert_eq!(missing_server, StartupHandoffFallback::MissingHttpsServer);
        assert!(
            missing_server
                .log_line()
                .contains("no configured HTTPS server")
        );

        // A link still wins over the hidden flag, matching the launch order.
        assert_eq!(
            startup_handoff_fallback(true, true, true),
            Some(StartupHandoffFallback::DeepLink)
        );
        assert_eq!(startup_handoff_fallback(false, false, true), None);
    }
}
