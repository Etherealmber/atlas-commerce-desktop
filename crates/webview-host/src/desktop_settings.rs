//! Desktop-owned settings for update delivery and login-item registration.
//!
//! The WebView document is not allowed to write arbitrary command lines or
//! paths. It only sends these closed, typed actions to the local host. Update
//! downloads use the same signed/checksummed `fastframe-update` pipeline as
//! the egui shell; installation is silent and only starts after a verified
//! package is ready.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use atlas_core::settings::UpdateChannel;
use atlas_core::{APP_NAME, SLUG, Settings};
use fastframe_autostart::{Autostart, Start, State as AutostartState};
use fastframe_update::Release;
use serde::{Deserialize, Serialize};

/// Closed set of actions understood by the local settings endpoint.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DesktopSettingsCommand {
    GetState,
    CheckForUpdate,
    InstallUpdate,
    SetAutoDownload { enabled: bool },
    SetAutoSilent { enabled: bool },
    SetAutostart { enabled: bool },
    SetCloseToTray { enabled: bool },
    SetOfflineMode { enabled: bool },
    SetCacheLimitMb { limit_mb: u32 },
    SetStorageLimitMb { limit_mb: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdatePhase {
    Idle,
    Checking,
    Available,
    Downloading,
    Ready,
    Installing,
    UpToDate,
    Error,
}

impl UpdatePhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::Available => "available",
            Self::Downloading => "downloading",
            Self::Ready => "ready",
            Self::Installing => "installing",
            Self::UpToDate => "up_to_date",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettingsView {
    pub current_version: &'static str,
    pub channel: &'static str,
    pub autostart: bool,
    pub autostart_state: &'static str,
    pub auto_download: bool,
    pub auto_silent: bool,
    pub close_to_tray: bool,
    pub offline_mode: bool,
    pub local_db_enabled: bool,
    pub cache_limit_mb: u32,
    pub storage_limit_mb: u32,
    pub local_diagnostics: bool,
    pub phase: &'static str,
    pub available_version: Option<String>,
    pub downloaded_version: Option<String>,
    pub progress_received: Option<u64>,
    pub progress_total: Option<u64>,
    pub message: Option<String>,
    pub can_check: bool,
    pub can_install: bool,
}

struct Inner {
    settings: Settings,
    exit_requested: Arc<AtomicBool>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    phase: UpdatePhase,
    release: Option<Release>,
    downloaded_version: Option<String>,
    progress: Option<(u64, u64)>,
    message: Option<String>,
}

/// Owns the host-side state shared by the settings HTTP endpoint and its
/// background update workers.
pub struct DesktopSettings {
    shared: Arc<Mutex<Inner>>,
    settings_path: PathBuf,
    network_updates: bool,
}

impl DesktopSettings {
    /// Loads the same `settings.json` the egui shell uses. `auto_check` is
    /// updates disabled by the disposable smoke profile so tests never reach
    /// GitHub or launch an installer.
    pub fn new(
        settings_path: PathBuf,
        exit_requested: Arc<AtomicBool>,
        network_updates: bool,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let settings = Settings::load(&settings_path);
        let controller = Self {
            shared: Arc::new(Mutex::new(Inner {
                settings,
                exit_requested,
                wake,
                phase: UpdatePhase::Idle,
                release: None,
                downloaded_version: None,
                progress: None,
                message: None,
            })),
            settings_path,
            network_updates,
        };
        if network_updates && controller.automatic_updates_enabled() {
            controller.check_for_update();
        }
        controller
    }

    pub fn execute(&self, command: DesktopSettingsCommand) -> DesktopSettingsView {
        match command {
            DesktopSettingsCommand::GetState => {}
            DesktopSettingsCommand::CheckForUpdate => self.check_for_update(),
            DesktopSettingsCommand::InstallUpdate => self.install_update(),
            DesktopSettingsCommand::SetAutoDownload { enabled } => {
                self.set_update_preference(|settings| settings.update_auto_download = enabled);
                if enabled {
                    self.maybe_start_automatic_download();
                }
            }
            DesktopSettingsCommand::SetAutoSilent { enabled } => {
                self.set_update_preference(|settings| {
                    settings.update_auto_silent = enabled;
                    if enabled {
                        settings.update_auto_download = true;
                    }
                });
                if enabled {
                    self.maybe_start_automatic_download();
                }
            }
            DesktopSettingsCommand::SetAutostart { enabled } => self.set_autostart(enabled),
            DesktopSettingsCommand::SetCloseToTray { enabled } => {
                self.set_update_preference(|settings| settings.close_to_tray = enabled);
            }
            DesktopSettingsCommand::SetOfflineMode { enabled } => {
                self.set_update_preference(|settings| settings.offline_mode = enabled);
            }
            DesktopSettingsCommand::SetCacheLimitMb { limit_mb } => {
                let limit_mb = limit_mb.clamp(16, 2048);
                self.set_update_preference(|settings| settings.cache_limit_mb = limit_mb);
            }
            DesktopSettingsCommand::SetStorageLimitMb { limit_mb } => {
                let limit_mb = limit_mb.clamp(32, 4096);
                self.set_update_preference(|settings| settings.storage_limit_mb = limit_mb);
            }
        }
        self.view()
    }

    pub fn view(&self) -> DesktopSettingsView {
        let (settings, phase, available, downloaded, progress, message) = {
            let state = lock(&self.shared);
            (
                state.settings.clone(),
                state.phase,
                state
                    .release
                    .as_ref()
                    .map(|release| release.version.clone()),
                state.downloaded_version.clone(),
                state.progress,
                state.message.clone(),
            )
        };
        let (autostart_state, autostart) = autostart_view();
        DesktopSettingsView {
            current_version: env!("CARGO_PKG_VERSION"),
            channel: match settings.update_channel {
                UpdateChannel::Stable => "stable",
                UpdateChannel::Prerelease => "prerelease",
            },
            autostart,
            autostart_state,
            auto_download: settings.update_auto_download,
            auto_silent: settings.update_auto_silent,
            close_to_tray: settings.close_to_tray,
            offline_mode: settings.offline_mode,
            local_db_enabled: !settings.offline_mode,
            cache_limit_mb: settings.cache_limit_mb,
            storage_limit_mb: settings.storage_limit_mb,
            local_diagnostics: true,
            phase: phase.as_str(),
            available_version: available,
            downloaded_version: downloaded,
            progress_received: progress.map(|(received, _)| received),
            progress_total: progress.map(|(_, total)| total),
            message,
            can_check: matches!(
                phase,
                UpdatePhase::Idle
                    | UpdatePhase::Available
                    | UpdatePhase::Ready
                    | UpdatePhase::UpToDate
                    | UpdatePhase::Error
            ),
            can_install: matches!(
                phase,
                UpdatePhase::Available | UpdatePhase::Ready | UpdatePhase::Error
            ),
        }
    }

    fn automatic_updates_enabled(&self) -> bool {
        let state = lock(&self.shared);
        state.settings.update_auto_download || state.settings.update_auto_silent
    }

    pub fn close_to_tray(&self) -> bool {
        lock(&self.shared).settings.close_to_tray
    }

    fn set_update_preference(&self, change: impl FnOnce(&mut Settings)) {
        let changed = {
            let mut state = lock(&self.shared);
            let before = state.settings.clone();
            change(&mut state.settings);
            if state.settings == before {
                None
            } else {
                Some(state.settings.clone())
            }
        };
        if let Some(settings) = changed
            && let Err(error) = settings.save(&self.settings_path)
        {
            let mut state = lock(&self.shared);
            state.message = Some(format!("Réglages non enregistrés : {error}"));
        }
    }

    fn set_autostart(&self, enabled: bool) {
        let start_hidden = {
            let state = lock(&self.shared);
            state.settings.start_hidden
        };
        let autostart = make_autostart();
        let target = autostart_target(enabled, start_hidden);
        match autostart.set(target) {
            Ok(state) => {
                let mut inner = lock(&self.shared);
                inner.settings.autostart = state.start().is_some();
                if let Err(error) = inner.settings.save(&self.settings_path) {
                    inner.message = Some(format!("Démarrage automatique non enregistré : {error}"));
                } else {
                    inner.message = Some(match state {
                        AutostartState::NeedsApproval(_) => {
                            "Autorisez Atlas Commerce dans les éléments de session macOS."
                                .to_owned()
                        }
                        _ if enabled => "Démarrage automatique activé.".to_owned(),
                        _ => "Démarrage automatique désactivé.".to_owned(),
                    });
                }
            }
            Err(error) => {
                let mut inner = lock(&self.shared);
                inner.message = Some(format!("Démarrage automatique indisponible : {error}"));
            }
        }
    }

    fn check_for_update(&self) {
        if !self.network_updates {
            let mut state = lock(&self.shared);
            state.message = Some("Mises à jour réseau désactivées dans ce profil.".to_owned());
            return;
        }
        let shared = Arc::clone(&self.shared);
        {
            let mut state = lock(&shared);
            if matches!(
                state.phase,
                UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
            ) {
                return;
            }
            state.phase = UpdatePhase::Checking;
            state.message = Some("Recherche d’une mise à jour…".to_owned());
        }
        let _ = std::thread::Builder::new()
            .name("atlas-update-check".to_owned())
            .spawn(move || {
                let result = atlas_ui::update::blocking_check();
                match result {
                    Ok(Some(release)) => {
                        let (auto_download, auto_silent) = {
                            let mut state = lock(&shared);
                            state.phase = UpdatePhase::Available;
                            state.release = Some(release.clone());
                            state.message =
                                Some(format!("Mise à jour {} disponible.", release.version));
                            (
                                state.settings.update_auto_download
                                    || state.settings.update_auto_silent,
                                state.settings.update_auto_silent,
                            )
                        };
                        if auto_download {
                            spawn_download(Arc::clone(&shared), release, auto_silent);
                        }
                    }
                    Ok(None) => {
                        let mut state = lock(&shared);
                        state.phase = UpdatePhase::UpToDate;
                        state.message = Some("Atlas Commerce est à jour.".to_owned());
                    }
                    Err(error) => {
                        let mut state = lock(&shared);
                        state.phase = UpdatePhase::Error;
                        state.message = Some(format!("Vérification impossible : {error}"));
                    }
                }
            });
    }

    fn maybe_start_automatic_download(&self) {
        if !self.network_updates {
            return;
        }
        let (release, auto_silent) = {
            let state = lock(&self.shared);
            if matches!(state.phase, UpdatePhase::Idle | UpdatePhase::UpToDate) {
                drop(state);
                self.check_for_update();
                return;
            }
            if !matches!(state.phase, UpdatePhase::Available | UpdatePhase::Error) {
                return;
            }
            let Some(release) = state.release.clone() else {
                return;
            };
            (release, state.settings.update_auto_silent)
        };
        spawn_download(Arc::clone(&self.shared), release, auto_silent);
    }

    fn install_update(&self) {
        if !self.network_updates {
            let mut state = lock(&self.shared);
            state.message = Some("Mises à jour réseau désactivées dans ce profil.".to_owned());
            return;
        }
        let (phase, release) = {
            let state = lock(&self.shared);
            (state.phase, state.release.clone())
        };
        match phase {
            UpdatePhase::Available | UpdatePhase::Error => {
                if let Some(release) = release {
                    spawn_download(Arc::clone(&self.shared), release, true);
                } else {
                    let mut state = lock(&self.shared);
                    state.message = Some("Vérifiez d’abord les mises à jour.".to_owned());
                }
            }
            UpdatePhase::Ready => {
                let shared = Arc::clone(&self.shared);
                {
                    let mut state = lock(&shared);
                    state.phase = UpdatePhase::Installing;
                    state.message = Some("Installation silencieuse en préparation…".to_owned());
                }
                let _ = std::thread::Builder::new()
                    .name("atlas-update-install".to_owned())
                    .spawn(move || {
                        let result = (|| -> Result<(), String> {
                            let updater = atlas_ui::update::build_updater()
                                .map_err(|error| error.to_string())?;
                            let prepared = updater
                                .kept()
                                .map_err(|error| error.to_string())?
                                .ok_or_else(|| "Aucune mise à jour téléchargée.".to_owned())?;
                            updater
                                .handoff(prepared, Vec::new())
                                .map_err(|error| error.to_string())
                        })();
                        let mut state = lock(&shared);
                        match result {
                            Ok(()) => {
                                state.phase = UpdatePhase::Installing;
                                state.message =
                                    Some("Mise à jour silencieuse en cours…".to_owned());
                                state.exit_requested.store(true, Ordering::SeqCst);
                                if let Some(wake) = &state.wake {
                                    wake();
                                }
                            }
                            Err(error) => {
                                state.phase = UpdatePhase::Error;
                                state.message = Some(format!("Installation impossible : {error}"));
                            }
                        }
                    });
            }
            _ => {
                let mut state = lock(&self.shared);
                state.message = Some("Téléchargement ou installation déjà en cours.".to_owned());
            }
        }
    }
}

fn spawn_download(shared: Arc<Mutex<Inner>>, release: Release, auto_install: bool) {
    {
        let mut state = lock(&shared);
        if matches!(
            state.phase,
            UpdatePhase::Downloading | UpdatePhase::Installing
        ) {
            return;
        }
        state.phase = UpdatePhase::Downloading;
        state.progress = Some((0, 0));
        state.downloaded_version = None;
        state.message = Some(format!("Téléchargement de la version {}…", release.version));
    }
    let _ = std::thread::Builder::new()
        .name("atlas-update-download".to_owned())
        .spawn(move || {
            let updater = match atlas_ui::update::build_updater() {
                Ok(updater) => updater,
                Err(error) => {
                    fail_update(&shared, format!("Téléchargement impossible : {error}"));
                    return;
                }
            };
            let progress_shared = Arc::clone(&shared);
            let prepared = updater.download(&release, move |received, total| {
                let mut state = lock(&progress_shared);
                state.progress = Some((received, total));
            });
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    fail_update(&shared, format!("Téléchargement impossible : {error}"));
                    return;
                }
            };
            let ready_version = prepared.version().to_owned();
            if auto_install {
                let mut state = lock(&shared);
                state.phase = UpdatePhase::Installing;
                state.message = Some("Lançement de l’installation silencieuse…".to_owned());
                drop(state);
                match updater.handoff(prepared, Vec::new()) {
                    Ok(()) => {
                        let mut state = lock(&shared);
                        state.message = Some("Mise à jour silencieuse en cours…".to_owned());
                        state.exit_requested.store(true, Ordering::SeqCst);
                        if let Some(wake) = &state.wake {
                            wake();
                        }
                    }
                    Err(error) => {
                        fail_update(&shared, format!("Installation impossible : {error}"))
                    }
                }
            } else {
                let mut state = lock(&shared);
                state.phase = UpdatePhase::Ready;
                state.progress = None;
                state.downloaded_version = Some(ready_version.clone());
                state.message = Some(format!(
                    "Mise à jour {ready_version} téléchargée. Elle sera installée silencieusement."
                ));
            }
        });
}

fn fail_update(shared: &Arc<Mutex<Inner>>, message: String) {
    let mut state = lock(shared);
    state.phase = UpdatePhase::Error;
    state.progress = None;
    state.message = Some(message);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn make_autostart() -> Autostart {
    Autostart::new(SLUG, APP_NAME).hidden_argument("--start-hidden")
}

fn autostart_target(enabled: bool, start_hidden: bool) -> Option<Start> {
    enabled.then_some(if start_hidden {
        Start::Hidden
    } else {
        Start::Window
    })
}

fn autostart_view() -> (&'static str, bool) {
    match make_autostart().state() {
        AutostartState::On(_) => ("enabled", true),
        AutostartState::NeedsApproval(_) => ("needs_approval", true),
        AutostartState::Off => ("disabled", false),
        AutostartState::Unsupported => ("unsupported", false),
        _ => ("unknown", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_targets_window_or_hidden_and_none_disables() {
        assert_eq!(autostart_target(false, true), None);
        assert_eq!(autostart_target(true, true), Some(Start::Hidden));
        assert_eq!(autostart_target(true, false), Some(Start::Window));
    }

    #[test]
    fn host_settings_toggle_and_persist_without_touching_credentials() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "atlas-desktop-settings-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        let controller =
            DesktopSettings::new(path.clone(), Arc::new(AtomicBool::new(false)), false, None);
        let before = controller.view();
        assert!(!before.auto_download);
        assert!(!before.auto_silent);
        assert_eq!(before.current_version, env!("CARGO_PKG_VERSION"));

        let enabled = controller.execute(DesktopSettingsCommand::SetAutoSilent { enabled: true });
        assert!(enabled.auto_silent);
        assert!(enabled.auto_download);
        let saved = Settings::load(&path);
        assert!(saved.update_auto_silent);
        assert!(saved.update_auto_download);

        let download_only =
            controller.execute(DesktopSettingsCommand::SetAutoSilent { enabled: false });
        assert!(!download_only.auto_silent);
        let disabled =
            controller.execute(DesktopSettingsCommand::SetAutoDownload { enabled: false });
        assert!(!disabled.auto_download);
        assert!(!Settings::load(&path).update_auto_download);

        let offline = controller.execute(DesktopSettingsCommand::SetOfflineMode { enabled: true });
        assert!(offline.offline_mode);
        assert!(!offline.local_db_enabled);
        assert!(offline.local_diagnostics);
        let cache = controller.execute(DesktopSettingsCommand::SetCacheLimitMb { limit_mb: 512 });
        assert_eq!(cache.cache_limit_mb, 512);
        let storage =
            controller.execute(DesktopSettingsCommand::SetStorageLimitMb { limit_mb: 1024 });
        assert_eq!(storage.storage_limit_mb, 1024);
        let clamped = controller.execute(DesktopSettingsCommand::SetCacheLimitMb { limit_mb: 1 });
        assert_eq!(clamped.cache_limit_mb, 16);
        let persisted = Settings::load(&path);
        assert!(persisted.offline_mode);
        assert_eq!(persisted.storage_limit_mb, 1024);
        let _ = std::fs::remove_dir_all(root);
    }
}
