use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use crate::sunshine_service::StartType;
use tauri::AppHandle;
#[cfg(debug_assertions)]
use tauri::Manager;

const SETTINGS_FILE: &str = "desktop-settings.json";
const RUN_VALUE_NAME: &str = "Sunshine GUI Desktop";
const REMOVE_AUTO_START_ARG: &str = "--remove-autostart";
static DESKTOP_SETTINGS_LOCK: Mutex<()> = Mutex::new(());

fn lock_desktop_settings() -> MutexGuard<'static, ()> {
    DESKTOP_SETTINGS_LOCK.lock().unwrap()
}

pub fn try_remove_auto_start_from_args() -> bool {
    if !std::env::args().any(|arg| arg == REMOVE_AUTO_START_ARG) {
        return false;
    }

    #[cfg(target_os = "windows")]
    {
        use winreg::RegKey;
        use winreg::enums::*;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(run_key) = hkcu.open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            KEY_SET_VALUE,
        ) {
            let _ = run_key.delete_value(RUN_VALUE_NAME);
        }
    }
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettings {
    pub auto_start: bool,
    pub start_minimized: bool,
    pub auto_start_sunshine: bool,
    pub file_mapping_menu_enabled: bool,
    pub notifications: bool,
    pub connection_notify: bool,
    pub update_notify: bool,
    pub dev_mode: bool,
    pub log_level: String,
    pub toolbar_shortcut_enabled: bool,
    pub text_context_enabled: bool,
    /// Files copied in Explorer (and "send to client") are offered to streaming clients for pasting.
    pub clipboard_files_enabled: bool,
    pub clipboard_sync_enabled: bool,
    /// A change of the monitor's scale gives the window its size in DIPs back (a virtual display that follows the client's resolution changes the scale; the window kept its pixels and shrank in DIPs). Off by default.
    pub keep_window_size_on_dpi_change: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            auto_start: true,
            start_minimized: true,
            auto_start_sunshine: true,
            file_mapping_menu_enabled: true,
            notifications: true,
            connection_notify: true,
            update_notify: true,
            dev_mode: false,
            log_level: "info".to_string(),
            toolbar_shortcut_enabled: true,
            text_context_enabled: true,
            clipboard_files_enabled: true,
            clipboard_sync_enabled: true,
            keep_window_size_on_dpi_change: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettingsStatus {
    pub auto_start_registered: bool,
    #[cfg(target_os = "windows")]
    pub file_mapping_menu_registered: Option<bool>,
    pub settings_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettingsResponse {
    pub settings: DesktopSettings,
    pub status: DesktopSettingsStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolbarShortcutStatus {
    pub enabled: bool,
    pub registered: bool,
}

fn settings_dir() -> Result<PathBuf, String> {
    crate::test_isolation::config_dir()
        .map(|dir| dir.join("Sunshine GUI"))
        .ok_or_else(|| "Cannot resolve user config directory".to_string())
}

fn settings_path() -> Result<PathBuf, String> {
    Ok(settings_dir()?.join(SETTINGS_FILE))
}

fn normalize(settings: &mut DesktopSettings) {
    let level = settings.log_level.trim().to_ascii_lowercase();
    settings.log_level = match level.as_str() {
        "error" | "warn" | "info" | "debug" | "trace" => level,
        _ => "info".to_string(),
    };
}

pub fn load_desktop_settings_from_disk() -> DesktopSettings {
    let Ok(path) = settings_path() else {
        return DesktopSettings::default();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return DesktopSettings::default();
    };
    let mut settings = serde_json::from_str::<DesktopSettings>(&text).unwrap_or_default();
    normalize(&mut settings);
    settings
}

fn save_desktop_settings_to_disk(settings: &DesktopSettings) -> Result<(), String> {
    let dir = settings_dir()?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(dir.join(SETTINGS_FILE), text).map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
pub fn set_file_mapping_menu_enabled(enabled: bool) -> Result<(), String> {
    let _settings_guard = lock_desktop_settings();
    let mut settings = load_desktop_settings_from_disk();
    let previous = settings.file_mapping_menu_enabled;
    settings.file_mapping_menu_enabled = enabled;
    // Persist first: a failed settings write must leave even a partially registered menu intact.
    save_desktop_settings_to_disk(&settings)?;
    if let Err(error) = crate::shell_context_menu::apply_file_mapping_menu(enabled) {
        if previous != enabled {
            settings.file_mapping_menu_enabled = previous;
            if let Err(rollback) = save_desktop_settings_to_disk(&settings) {
                return Err(format!("{error}; failed to restore menu preference: {rollback}"));
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn startup_command(start_minimized: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mode = if start_minimized {
        "--hidden"
    } else {
        "--desktop"
    };
    Ok(format!("\"{}\" {}", exe.display(), mode))
}

#[cfg(target_os = "windows")]
fn write_run_entry(
    root: &winreg::RegKey,
    subkey_path: &str,
    value_name: &str,
    command: Option<&str>,
) -> Result<(), String> {
    use winreg::enums::*;

    match command {
        Some(cmd) => {
            let (run_key, _) = root
                .create_subkey_with_flags(subkey_path, KEY_SET_VALUE)
                .map_err(|e| e.to_string())?;
            run_key
                .set_value(value_name, &cmd)
                .map_err(|e| e.to_string())?;
        }
        None => {
            match root.open_subkey_with_flags(subkey_path, KEY_SET_VALUE) {
                Ok(run_key) => match run_key.delete_value(value_name) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn apply_auto_start(settings: &DesktopSettings) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::*;

    let managed_service_mode = if settings.auto_start {
        managed_service_start_mode()?
    } else {
        None
    };
    let register_gui = should_register_gui_auto_start(settings.auto_start, managed_service_mode);
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let command = if register_gui {
        Some(startup_command(settings.start_minimized)?)
    } else {
        None
    };
    write_run_entry(
        &hkcu,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        RUN_VALUE_NAME,
        command.as_deref(),
    )?;
    if !register_gui && settings.auto_start && managed_service_mode.is_some() {
        log::debug!("Sunshine service owns GUI agent startup; removed legacy Run entry");
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn apply_auto_start(_settings: &DesktopSettings) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn is_auto_start_registered() -> bool {
    use winreg::RegKey;
    use winreg::enums::*;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
        .and_then(|key| key.get_value::<String, _>(RUN_VALUE_NAME))
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
pub fn is_auto_start_registered() -> bool {
    false
}

/// The start type of SunshineService when it is the service of this install.
/// Read from the SCM (QueryServiceConfigW / QueryServiceConfig2W).
#[cfg(target_os = "windows")]
fn managed_service_start_mode() -> Result<Option<StartType>, String> {
    let install_dir = crate::sunshine::install_dir();
    Ok(crate::sunshine_service::registered_service()?
        .filter(|service| {
            crate::sunshine_service::service_binary_matches_install(
                &service.binary_path,
                &install_dir.to_string_lossy(),
            )
        })
        .map(|service| service.start_type))
}

#[cfg(target_os = "windows")]
pub(crate) fn sunshine_service_matches_install(install_dir: &Path) -> Result<bool, String> {
    Ok(crate::sunshine_service::registered_service()?.is_some_and(|service| {
        crate::sunshine_service::service_binary_matches_install(
            &service.binary_path,
            &install_dir.to_string_lossy(),
        )
    }))
}

#[cfg(target_os = "windows")]
fn should_register_gui_auto_start(requested: bool, managed_service_mode: Option<StartType>) -> bool {
    requested && managed_service_mode.is_none()
}

#[cfg(target_os = "windows")]
fn combined_auto_start_ready(managed_service_mode: Option<StartType>, gui_registered: bool) -> bool {
    match managed_service_mode {
        Some(mode) => mode.starts_at_boot(),
        None => gui_registered,
    }
}

#[cfg(target_os = "windows")]
pub fn is_combined_auto_start_enabled() -> bool {
    managed_service_start_mode()
        .map(|mode| combined_auto_start_ready(mode, is_auto_start_registered()))
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
pub fn is_combined_auto_start_enabled() -> bool {
    false
}

/// What the tray's start-up item changes: the SunshineService start type
/// when this install has the service (the service also starts the panel),
/// otherwise the panel's own Run entry, which starts Sunshine in user mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupOwner {
    Service(StartType),
    Panel,
}

#[cfg(target_os = "windows")]
pub fn startup_owner() -> Result<StartupOwner, String> {
    Ok(managed_service_start_mode()?.map_or(StartupOwner::Panel, StartupOwner::Service))
}

#[cfg(not(target_os = "windows"))]
pub fn startup_owner() -> Result<StartupOwner, String> {
    Ok(StartupOwner::Panel)
}

/// Turn start-up on or off. With the service, this sets its start type
/// through the shared service back end (Auto, or Manual, which needs
/// `acknowledge_unreachable_after_reboot`) and leaves the panel settings
/// alone. Without it, this registers the panel's Run entry and its
/// "make sure Sunshine runs" option.
pub fn set_combined_auto_start_enabled(
    enabled: bool,
    acknowledge_unreachable_after_reboot: bool,
) -> Result<(), String> {
    if let StartupOwner::Service(mode) = startup_owner()? {
        let target = if enabled { StartType::Auto } else { StartType::Manual };
        if mode.starts_at_boot() == enabled {
            return Ok(());
        }
        return crate::sunshine_service::set_start_type_blocking(
            target,
            acknowledge_unreachable_after_reboot,
        );
    }

    let _settings_guard = lock_desktop_settings();
    let previous = load_desktop_settings_from_disk();
    let mut settings = previous.clone();
    settings.auto_start = enabled;
    settings.auto_start_sunshine = enabled;

    save_desktop_settings_to_disk(&settings)?;
    if let Err(error) = apply_auto_start(&settings) {
        let _ = save_desktop_settings_to_disk(&previous);
        return Err(error);
    }
    Ok(())
}


fn status() -> DesktopSettingsStatus {
    DesktopSettingsStatus {
        auto_start_registered: is_auto_start_registered(),
        #[cfg(target_os = "windows")]
        file_mapping_menu_registered: crate::shell_context_menu::file_mapping_menu_registered(),
        settings_path: settings_path()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default(),
    }
}

#[tauri::command]
pub fn get_desktop_settings() -> DesktopSettingsResponse {
    DesktopSettingsResponse {
        settings: load_desktop_settings_from_disk(),
        status: status(),
    }
}

fn preserve_independent_settings(settings: &mut DesktopSettings, current: &DesktopSettings) {
    settings.toolbar_shortcut_enabled = current.toolbar_shortcut_enabled;
    settings.file_mapping_menu_enabled = current.file_mapping_menu_enabled;
}

fn restore_desktop_settings(mut previous: DesktopSettings) {
    let _settings_guard = lock_desktop_settings();
    preserve_independent_settings(&mut previous, &load_desktop_settings_from_disk());
    let _ = save_desktop_settings_to_disk(&previous);
}

#[tauri::command]
pub async fn save_desktop_settings(
    app: AppHandle,
    mut settings: DesktopSettings,
) -> Result<DesktopSettingsResponse, String> {
    let previous = {
        let _settings_guard = lock_desktop_settings();
        let previous = load_desktop_settings_from_disk();
        // 菜单和桌宠快捷键由各自的命令保存，普通设置页的快照可能已经过期。
        preserve_independent_settings(&mut settings, &previous);
        normalize(&mut settings);
        save_desktop_settings_to_disk(&settings)?;
        previous
    };
    if let Err(error) = apply_auto_start(&settings) {
        restore_desktop_settings(previous);
        return Err(error);
    }
    if !crate::test_isolation::active()
        && settings.clipboard_sync_enabled != previous.clipboard_sync_enabled
    {
        let result = crate::clipboard::set_enabled(settings.clipboard_sync_enabled);
        if let Err(error) = result {
            if let Err(rollback_error) = apply_auto_start(&previous) {
                log::warn!(
                    "Failed to restore auto-start after clipboard sync change failed: {rollback_error}"
                );
            }
            restore_desktop_settings(previous);
            return Err(error);
        }
    }
    #[cfg(target_os = "windows")]
    crate::text_context::set_enabled(settings.text_context_enabled);
    apply_clipboard_files(settings.clipboard_files_enabled);
    crate::tray::refresh_menu(&app);
    crate::logger::set_log_level(&settings.log_level);
    apply_dev_mode(&app, settings.dev_mode);

    #[cfg(target_os = "windows")]
    if settings.auto_start_sunshine && !previous.auto_start_sunshine {
        tauri::async_runtime::spawn_blocking(|| {
            if let Err(error) = crate::sunshine_service::plan_auto_start(true, false).and_then(start_sunshine) {
                log::warn!("Failed to auto-start Sunshine: {error}");
            }
        });
    }

    Ok(DesktopSettingsResponse {
        settings,
        status: status(),
    })
}

fn toolbar_shortcut_status(app: &AppHandle, enabled: bool) -> ToolbarShortcutStatus {
    ToolbarShortcutStatus {
        enabled,
        registered: crate::app::toolbar_shortcut_is_registered(app),
    }
}

/// 读取桌宠快捷键状态；若用户已启用，会顺便重试之前因冲突而失败的注册。
#[tauri::command]
pub fn load_toolbar_shortcut_status(app: AppHandle) -> ToolbarShortcutStatus {
    let _settings_guard = lock_desktop_settings();
    let settings = load_desktop_settings_from_disk();
    if let Err(error) = crate::app::sync_toolbar_shortcut(&app, settings.toolbar_shortcut_enabled) {
        log::warn!("Failed to synchronize toolbar shortcut while loading settings: {error}");
    }
    toolbar_shortcut_status(&app, settings.toolbar_shortcut_enabled)
}

#[tauri::command]
pub fn set_toolbar_shortcut_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<ToolbarShortcutStatus, String> {
    let _settings_guard = lock_desktop_settings();
    let previous = load_desktop_settings_from_disk();
    crate::app::sync_toolbar_shortcut(&app, enabled)?;

    let mut settings = previous.clone();
    settings.toolbar_shortcut_enabled = enabled;
    if let Err(error) = save_desktop_settings_to_disk(&settings) {
        if let Err(rollback_error) =
            crate::app::sync_toolbar_shortcut(&app, previous.toolbar_shortcut_enabled)
        {
            log::warn!("Failed to restore toolbar shortcut after save failure: {rollback_error}");
        }
        return Err(error);
    }

    Ok(toolbar_shortcut_status(&app, enabled))
}

/// 恢复 Panel 默认偏好: the pet shortcut goes back to its default too (the ordinary save keeps the stored value, so an old page cannot overwrite it). It is saved first and registered after: a
/// conflict at the registration is not a failure of the reset, the settings page tries it again when it is opened (`load_toolbar_shortcut_status`).
pub fn reset_toolbar_shortcut(app: &AppHandle) -> Result<(), String> {
    let _settings_guard = lock_desktop_settings();
    let mut settings = load_desktop_settings_from_disk();
    settings.toolbar_shortcut_enabled = DesktopSettings::default().toolbar_shortcut_enabled;
    save_desktop_settings_to_disk(&settings)?;
    if let Err(error) = crate::app::sync_toolbar_shortcut(app, settings.toolbar_shortcut_enabled) {
        log::warn!("Failed to register the toolbar shortcut after the reset: {error}");
    }
    Ok(())
}

pub fn apply_startup_settings(app: &AppHandle, settings: &DesktopSettings) {
    crate::logger::set_log_level(&settings.log_level);
    apply_dev_mode(app, settings.dev_mode);
    #[cfg(target_os = "windows")]
    crate::text_context::set_enabled(settings.text_context_enabled);
    apply_clipboard_files(settings.clipboard_files_enabled);
    if let Err(e) = apply_auto_start(settings) {
        log::warn!("Failed to reconcile GUI auto-start registration: {}", e);
    }
}

/// Offer copied files to clients or not, and keep Explorer's "send to client" entry in step.
fn apply_clipboard_files(enabled: bool) {
    crate::file_transfer::set_enabled(enabled);
    // A measurement instance leaves Explorer's menu alone (see test_isolation).
    #[cfg(target_os = "windows")]
    if !crate::test_isolation::active() {
        let result = if enabled {
            crate::shell_context_menu::install_file_transfer_menu()
        } else {
            crate::shell_context_menu::uninstall_file_transfer_menu()
        };
        if let Err(e) = result {
            log::warn!("Failed to update the send-to-client context menu: {e}");
        }
    }
}

fn apply_dev_mode(_app: &AppHandle, enabled: bool) {
    if !enabled {
        return;
    }

    #[cfg(debug_assertions)]
    {
        for label in ["main", "desktop"] {
            if let Some(window) = _app.get_webview_window(label) {
                window.open_devtools();
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn watch_sunshine_startup(
    enabled: bool,
    agent_only: bool,
    opens_host_url: bool,
) -> tauri::async_runtime::JoinHandle<crate::startup_port_error::PortErrorWatch> {
    use crate::startup_port_error::{self, PortErrorWatch};
    use crate::sunshine_service::{self, AutoStartPlan};

    tauri::async_runtime::spawn_blocking(move || {
        // Capture what was on disk before the Panel could issue a new start.
        let mut previous_attempt = startup_port_error::read_for_install();
        let plan = if opens_host_url {
            // The Sunshine shortcut has already asked the service to start.
            Ok(AutoStartPlan::Observe)
        } else {
            sunshine_service::plan_auto_start(enabled, agent_only)
        };
        match plan {
            Ok(AutoStartPlan::Observe) => previous_attempt = None,
            Ok(plan @ (AutoStartPlan::StartService | AutoStartPlan::StartProcess)) => {
                // Core may have finished an external start during the OS probes.
                let failure = startup_port_error::read_for_install();
                if failure.is_some() && failure != previous_attempt {
                    previous_attempt = None;
                } else if let Err(error) = start_sunshine(plan) {
                    log::warn!("Failed to auto-start Sunshine: {error}");
                }
            }
            Ok(AutoStartPlan::Idle) => {}
            Err(error) => log::warn!("Failed to determine whether to auto-start Sunshine: {error}"),
        }
        PortErrorWatch::for_install(previous_attempt)
    })
}

#[cfg(target_os = "windows")]
fn start_sunshine(plan: crate::sunshine_service::AutoStartPlan) -> Result<(), String> {
    use crate::sunshine_service::AutoStartPlan;
    use std::os::windows::process::CommandExt;

    if crate::exit_state::is_exiting() {
        return Ok(());
    }

    let install_dir = crate::sunshine::install_dir();
    match plan {
        AutoStartPlan::StartService => {
            let sunshine_exe = install_dir.join("sunshine.exe");
            if !sunshine_exe.exists() {
                return Err(format!("sunshine.exe not found: {}", sunshine_exe.display()));
            }
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", "Start-Service -Name 'SunshineService'"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|error| error.to_string())?;
            Ok(())
        }
        AutoStartPlan::StartProcess => crate::sunshine_service::start_install_process(&install_dir),
        AutoStartPlan::Observe | AutoStartPlan::Idle => Ok(()),
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn settings_save_preserves_disabled_folder_menu_from_disk() {
        let current = DesktopSettings { file_mapping_menu_enabled: false, ..Default::default() };
        let mut stale = DesktopSettings { notifications: false, ..Default::default() };
        preserve_independent_settings(&mut stale, &current);
        assert!(!stale.file_mapping_menu_enabled);
        assert!(!stale.notifications);
    }

    #[test]
    fn notification_preferences_are_enabled_by_default() {
        let settings = DesktopSettings::default();

        assert!(settings.notifications);
        assert!(settings.connection_notify);
        assert!(settings.update_notify);
    }

    #[test]
    fn missing_notification_preferences_migrate_to_enabled() {
        let settings: DesktopSettings = serde_json::from_str(r#"{"autoStart":false}"#)
            .expect("legacy desktop settings should deserialize");

        assert!(settings.notifications);
        assert!(settings.connection_notify);
        assert!(settings.update_notify);
    }

    #[test]
    fn toolbar_shortcut_is_enabled_by_default_and_for_legacy_settings() {
        assert!(DesktopSettings::default().toolbar_shortcut_enabled);

        let settings: DesktopSettings = serde_json::from_str(r#"{"autoStart":false}"#)
            .expect("legacy desktop settings should deserialize");
        assert!(settings.toolbar_shortcut_enabled);
    }

    #[test]
    fn toolbar_shortcut_can_be_disabled_explicitly() {
        let settings: DesktopSettings =
            serde_json::from_str(r#"{"toolbarShortcutEnabled":false}"#)
                .expect("toolbar shortcut setting should deserialize");

        assert!(!settings.toolbar_shortcut_enabled);
    }

    #[test]
    fn clipboard_files_are_enabled_by_default_and_migrate() {
        assert!(DesktopSettings::default().clipboard_files_enabled);

        let settings: DesktopSettings = serde_json::from_str(r#"{"autoStart":false}"#)
            .expect("legacy desktop settings should deserialize");
        assert!(settings.clipboard_files_enabled);

        let disabled: DesktopSettings =
            serde_json::from_str(r#"{"clipboardFilesEnabled":false}"#)
                .expect("clipboard files setting should deserialize");
        assert!(!disabled.clipboard_files_enabled);
    }

    #[test]
    fn text_context_observation_is_enabled_by_default_and_migrates() {
        assert!(DesktopSettings::default().text_context_enabled);

        let settings: DesktopSettings = serde_json::from_str(r#"{"autoStart":false}"#)
            .expect("legacy desktop settings should deserialize");
        assert!(settings.text_context_enabled);

        let disabled: DesktopSettings =
            serde_json::from_str(r#"{"textContextEnabled":false}"#)
                .expect("text context setting should deserialize");
        assert!(!disabled.text_context_enabled);
    }

    #[test]
    fn clipboard_sync_is_enabled_by_default_and_migrates() {
        assert!(DesktopSettings::default().clipboard_sync_enabled);

        let settings: DesktopSettings = serde_json::from_str(r#"{"autoStart":false}"#)
            .expect("legacy desktop settings should deserialize");
        assert!(settings.clipboard_sync_enabled);

        let disabled: DesktopSettings =
            serde_json::from_str(r#"{"clipboardSyncEnabled":false}"#)
                .expect("clipboard sync setting should deserialize");
        assert!(!disabled.clipboard_sync_enabled);
    }

    #[test]
    fn service_managed_startup_uses_service_mode_only() {
        assert!(combined_auto_start_ready(
            Some(StartType::Auto),
            false
        ));
        assert!(combined_auto_start_ready(
            Some(StartType::DelayedAuto),
            false
        ));
        assert!(!combined_auto_start_ready(
            Some(StartType::Manual),
            true
        ));
        assert!(!combined_auto_start_ready(
            Some(StartType::Disabled),
            true
        ));
    }

    #[test]
    fn service_free_startup_uses_gui_registration() {
        assert!(combined_auto_start_ready(None, true));
        assert!(!combined_auto_start_ready(None, false));
        assert!(should_register_gui_auto_start(true, None));
        assert!(!should_register_gui_auto_start(false, None));
    }

    #[test]
    fn service_managed_startup_does_not_duplicate_gui_registration() {
        assert!(!should_register_gui_auto_start(
            true,
            Some(StartType::Auto)
        ));
        assert!(!should_register_gui_auto_start(
            false,
            Some(StartType::Auto)
        ));
    }

    #[test]
    fn removing_run_entry_succeeds_even_when_key_or_value_is_absent() {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let id = uuid::Uuid::new_v4().to_string();
        let path = format!(r"Software\SunshineGuiAutoStartTests\{id}");
        assert!(write_run_entry(&hkcu, &path, RUN_VALUE_NAME, None).is_ok());
        assert!(write_run_entry(&hkcu, &path, RUN_VALUE_NAME, Some(r#""C:\App\panel.exe" --hidden"#)).is_ok());
        assert!(write_run_entry(&hkcu, &path, RUN_VALUE_NAME, None).is_ok());
        assert!(write_run_entry(&hkcu, &path, RUN_VALUE_NAME, None).is_ok());
        let _ = hkcu.delete_subkey_all(r"Software\SunshineGuiAutoStartTests");
    }
}
