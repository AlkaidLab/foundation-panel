use log::{debug, error, info, warn};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use crate::host_version::{FileStamp, is_plain_version_text, parse_version_output, replaced_since};
use std::sync::{Mutex, RwLock};
use url::Url;

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct SunshineConfig {
    pub port: Option<String>,
    pub adapter_name: Option<String>,
    pub resolutions: Option<String>,
    pub fps: Option<String>,
    pub locale: Option<String>,
    /// Where a pairing request asks for its PIN: `fullscreen` or `panel` (pin_prompt.rs).
    pub pin_prompt: Option<String>,
    pub client_fingerprint_remote_rules: Option<String>,
    pub client_fingerprint_rules_url: Option<String>,
    pub client_fingerprint_rules_refresh_hours: Option<String>,
}

// 缓存 Sunshine 路径，避免重复查找和记录日志
static SUNSHINE_PATH_CACHE: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));
static RUNTIME_SUNSHINE_URL: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));
// Local host requests carry the current credential. The client is rebuilt per
// request so direct callers observe a host-side credential rotation.
pub(crate) const TRAY_STATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const MAX_CONFIG_SAVE_RESPONSE_BYTES: usize = 64 * 1024;

pub const TRAY_PROTOCOL_VERSION: u32 = 1;
const CORE_COMPATIBILITY_CHECK_ARG: &str = "--check-core-compatibility";

pub fn try_run_core_compatibility_check_from_args() -> bool {
    if !std::env::args().any(|arg| arg == CORE_COMPATIBILITY_CHECK_ARG) {
        return false;
    }

    let compatible = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
        .and_then(|runtime| runtime.block_on(get_tray_state()).map(|_| ()));

    std::process::exit(if compatible.is_ok() { 0 } else { 2 });
}

fn get_sunshine_path() -> PathBuf {
    if let Some(path) = crate::test_isolation::path("host") {
        return path;
    }
    // 先检查缓存
    {
        let cache = SUNSHINE_PATH_CACHE.lock().unwrap();
        if let Some(ref cached_path) = *cache {
            return cached_path.clone();
        }
    }

    // 缓存未命中，查找路径
    let path = get_sunshine_path_internal();

    // 更新缓存
    {
        let mut cache = SUNSHINE_PATH_CACHE.lock().unwrap();
        *cache = Some(path.clone());
    }

    path
}

#[cfg(target_os = "windows")]
fn bundled_sunshine_root(gui_executable: &Path) -> Option<PathBuf> {
    let gui_dir = gui_executable.parent()?;
    // The update helper runs from a copy in `<install>\updates\updater-<id>\`: it serves the install
    // it sits in, not the one the registry names (another installation may be registered).
    if gui_dir
        .file_name()?
        .to_string_lossy()
        .to_ascii_lowercase()
        .starts_with("updater-")
    {
        let updates_dir = gui_dir.parent()?;
        if updates_dir
            .file_name()?
            .to_string_lossy()
            .eq_ignore_ascii_case("updates")
        {
            return Some(updates_dir.parent()?.to_path_buf());
        }
    }
    if !gui_dir
        .file_name()?
        .to_string_lossy()
        .eq_ignore_ascii_case("gui")
    {
        return None;
    }

    let assets_dir = gui_dir.parent()?;
    if !assets_dir
        .file_name()?
        .to_string_lossy()
        .eq_ignore_ascii_case("assets")
    {
        return None;
    }

    Some(assets_dir.parent()?.to_path_buf())
}

fn get_sunshine_path_internal() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        use winreg::RegKey;
        use winreg::enums::*;

        if let Ok(gui_executable) = std::env::current_exe()
            && let Some(root) = bundled_sunshine_root(&gui_executable)
            && root.join("sunshine.exe").is_file()
        {
            info!("Using bundled Sunshine path: {:?}", root);
            return root;
        }

        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

        // 尝试多个可能的注册表位置
        let registry_paths = [
            r"SOFTWARE\AlkaidLab\Sunshine",
            r"SOFTWARE\LizardByte\Sunshine",
            r"SOFTWARE\WOW6432Node\LizardByte\Sunshine",
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Sunshine",
        ];

        for reg_path in &registry_paths {
            if let Ok(sunshine_key) = hklm.open_subkey(reg_path) {
                // 尝试读取多个可能的键名
                for key_name in &["InstallDir", "InstallLocation", "InstallPath", "Path", ""] {
                    if let Ok(path) = sunshine_key.get_value::<String, _>(key_name) {
                        let install_path = PathBuf::from(path);
                        if install_path.exists() {
                            info!("✅ 从注册表读取到 Sunshine 路径: {:?}", install_path);
                            return install_path;
                        }
                    }
                }
            }
        }

        // 尝试默认安装路径
        let default_paths = [
            PathBuf::from(r"C:\Program Files\Sunshine"),
            PathBuf::from(r"C:\Program Files (x86)\Sunshine"),
        ];

        for path in &default_paths {
            if path.exists() {
                info!("✅ 使用默认 Sunshine 路径: {:?}", path);
                return path.clone();
            }
        }

        warn!("⚠️  无法找到 Sunshine 安装路径，使用默认路径");
        PathBuf::from(r"C:\Program Files\Sunshine")
    }

    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/usr/local/sunshine")
    }
}

#[cfg(all(test, target_os = "windows"))]
mod bundled_path_tests {
    use super::*;

    #[test]
    fn derives_root_from_packaged_gui_layout() {
        let executable = Path::new(r"C:\Sunshine\assets\gui\sunshine-gui.exe");

        assert_eq!(
            bundled_sunshine_root(executable),
            Some(PathBuf::from(r"C:\Sunshine"))
        );
    }

    #[test]
    fn the_update_helper_copy_serves_the_install_it_sits_in() {
        let executable = Path::new(r"C:\Sunshine\updates\updater-4242\sunshine-updater.exe");

        assert_eq!(
            bundled_sunshine_root(executable),
            Some(PathBuf::from(r"C:\Sunshine"))
        );
        assert_eq!(
            bundled_sunshine_root(Path::new(r"C:\Tools\updater-1\sunshine-updater.exe")),
            None
        );
    }

    #[test]
    fn rejects_unrelated_gui_locations() {
        let executable = Path::new(r"C:\Tools\sunshine-gui.exe");

        assert_eq!(bundled_sunshine_root(executable), None);
    }
}

/// 获取 Sunshine 安装路径（暴露给前端）
#[tauri::command]
pub fn get_sunshine_install_path() -> String {
    get_sunshine_path().to_string_lossy().to_string()
}

/// 获取 Sunshine 安装路径（内部使用，返回 PathBuf）
pub fn install_dir() -> PathBuf {
    get_sunshine_path()
}

/// 获取 config 目录（install_dir/config）
pub fn config_dir() -> PathBuf {
    get_sunshine_path().join("config")
}

/// 获取 covers 目录（config/covers）
pub fn covers_dir() -> PathBuf {
    config_dir().join("covers")
}

/// 获取 assets 目录（install_dir/assets）
pub fn assets_dir() -> PathBuf {
    get_sunshine_path().join("assets")
}

/// `sunshine.exe --version` starts the host program (60 ms); the version of an installed program stays the same while the panel runs.
static SUNSHINE_VERSION: crate::probe_cache::ProbeCache<String> =
    crate::probe_cache::ProbeCache::new("sunshine version", std::time::Duration::from_secs(600));

/// The panel outlives an update or a reinstall of the host: when sunshine.exe on disk is another file than the one the answers were read from,
/// the kept version and build identity are dropped (the panel showed the old version until it was restarted).
static SUNSHINE_EXE_SEEN: Mutex<Option<FileStamp>> = Mutex::new(None);

fn forget_probes_of_a_replaced_host() {
    let now = FileStamp::of(&get_sunshine_path().join("sunshine.exe"));
    let replaced = SUNSHINE_EXE_SEEN
        .lock()
        .map(|mut seen| replaced_since(&mut seen, now))
        .unwrap_or(false);
    if replaced {
        SUNSHINE_VERSION.invalidate();
        SUNSHINE_BUILD.invalidate();
    }
}

#[tauri::command]
pub async fn get_sunshine_version() -> Result<String, String> {
    forget_probes_of_a_replaced_host();
    SUNSHINE_VERSION
        .get(|| async {
            tokio::task::spawn_blocking(read_sunshine_version)
                .await
                .map_err(|e| e.to_string())?
        })
        .await
}

/// The build identity of sunshine.exe (crate::build_identity): the VERSIONINFO keys first (no process), then
/// `sunshine.exe --version --json`; `None` for a host that predates both. Cached like the version.
static SUNSHINE_BUILD: crate::probe_cache::ProbeCache<
    Option<crate::build_identity::BuildIdentity>,
> = crate::probe_cache::ProbeCache::new(
    "sunshine build identity",
    std::time::Duration::from_secs(600),
);

#[tauri::command]
pub async fn get_sunshine_build_info()
-> Result<Option<crate::build_identity::BuildIdentity>, String> {
    forget_probes_of_a_replaced_host();
    SUNSHINE_BUILD
        .get(|| async {
            tokio::task::spawn_blocking(read_sunshine_build_info)
                .await
                .map_err(|e| e.to_string())
        })
        .await
}

fn read_sunshine_build_info() -> Option<crate::build_identity::BuildIdentity> {
    let install_dir = get_sunshine_path();
    let sunshine_exe = install_dir.join("sunshine.exe");
    if !sunshine_exe.exists() {
        return None;
    }
    let has_uninstaller = std::fs::read_dir(&install_dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                crate::build_identity::is_inno_uninstaller(&entry.file_name().to_string_lossy())
            })
        })
        .unwrap_or(false);

    #[cfg(target_os = "windows")]
    if let Some(info) = crate::device_probe::file_version_strings(
        &sunshine_exe,
        &crate::build_identity::VERSIONINFO_KEYS,
    )
    .and_then(|strings| crate::build_identity::from_versioninfo(&strings, has_uninstaller))
    {
        return Some(info);
    }
    let _ = has_uninstaller;

    let mut command = Command::new(&sunshine_exe);
    command.args(["--version", "--json"]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let output = command.output().ok()?;
    let (stdout, _) = crate::text_encoding::decode_output(&output);
    crate::build_identity::from_version_json(&stdout)
}

/// A version text the version resource can supply safely: the .rc is compiled with the system code
/// page, so a non-ASCII suffix arrives misread ("杂鱼" is stored as its UTF-8 bytes shown as GBK
/// characters) and the resource cannot be trusted for it. The date stamp and an ASCII suffix
/// round-trip any code page.
#[cfg(any(target_os = "windows", test))]
fn resource_version_is_unambiguous(text: &str) -> bool {
    if text.is_empty() || text.chars().count() > 64 {
        // 64 is the bound host_version puts on a version text
        return false;
    }
    let body = text.strip_prefix(['v', 'V']).unwrap_or(text);
    let mut seen = 0;
    for part in body.split('.') {
        seen += 1;
        let well_formed = match seen {
            1..=3 => !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()),
            4 => !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+')),
            _ => false,
        };
        if !well_formed {
            return false;
        }
    }
    seen == 3 || seen == 4
}

/// Windows paths are case-insensitive, and a directory is the same with or without its trailing separator.
#[cfg(any(target_os = "windows", test))]
fn is_same_directory(recorded: &str, host_dir: &Path) -> bool {
    let normal = |text: &str| text.trim().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    normal(recorded) == normal(&host_dir.to_string_lossy())
}

/// Whether an uninstall record describes the exe beside it: both carry the same date stamp, and both
/// must actually carry one (a record or resource that parses to no version cannot confirm the other).
/// A host without a version resource leaves the directory match alone.
#[cfg(any(target_os = "windows", test))]
fn record_matches_exe(record: &str, resource: Option<&str>) -> bool {
    match resource {
        None => true,
        Some(text) => matches!(
            (crate::version_compare::version_key(record), crate::version_compare::version_key(text)),
            (Some(record_stamp), Some(resource_stamp)) if record_stamp == resource_stamp
        ),
    }
}

/// The whole version the installer recorded in its Inno uninstall key ("DisplayVersion"): written
/// as proper Unicode at install time, so no process is started and no compatibility layer on the
/// exe can interfere. Only a record whose InstallLocation is the given host directory answers: a
/// panel bundled with one tree must not report the version of another installation on the machine.
/// None for a portable tree or a record that does not match.
#[cfg(target_os = "windows")]
fn installed_display_version(host_dir: &Path) -> Option<String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let registry_paths = [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{B16E5C0D-7B8A-4E3B-9F1A-2D4C6E8F0A1B}_is1",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\{B16E5C0D-7B8A-4E3B-9F1A-2D4C6E8F0A1B}_is1",
    ];
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    registry_paths.iter().find_map(|registry_path| {
        let key = hklm.open_subkey(registry_path).ok()?;
        let install_location: String = key.get_value("InstallLocation").ok()?;
        if !is_same_directory(&install_location, host_dir) {
            return None;
        }
        let version: String = key.get_value("DisplayVersion").ok()?;
        let version = version.trim();
        is_plain_version_text(version).then(|| version.to_string())
    })
}

/// The reason code that follows CURRENT_VERSION_UNKNOWN_ERROR in the update check error when the host is set to run as
/// administrator: the renderer classifies it (updateCheckError.js) to name the setting to turn off in the language of the UI.
pub(crate) const HOST_ELEVATION_REQUIRED_ERROR: &str = "host_elevation_required";

/// CreateProcess of the host fails before it starts when the exe carries a "Run as administrator"
/// compatibility layer (the Program Compatibility Assistant stamps one after crashes): the bare OS
/// message would leave the update check with nothing to act on, so the reason code names the cause
/// and the text after it says what happened for the log.
fn describe_host_spawn_error(error: &std::io::Error) -> String {
    if error.raw_os_error() == Some(crate::sparxie_open::ERROR_ELEVATION_REQUIRED as i32) {
        format!("{HOST_ELEVATION_REQUIRED_ERROR}: Sunshine.exe 带有「以管理员身份运行」兼容性标记，非提权面板无法启动它读取版本 (os error 740)")
    } else {
        error.to_string()
    }
}

fn read_sunshine_version() -> Result<String, String> {
    let sunshine_exe = get_sunshine_path().join("sunshine.exe");

    if !sunshine_exe.exists() {
        return Ok("Unknown".to_string());
    }

    // The installer records the whole version in its uninstall key: proper Unicode, no process, and
    // independent of a "Run as administrator" compatibility layer on the exe (which refuses the
    #[cfg(target_os = "windows")]
    // process below with os error 740). The record is believed only while the exe carries the same date
    // stamp: a host copied over the installed one by hand is newer than its record, and the date part of
    // the version resource is ASCII whatever its suffix became.
    //
    // The version resource is read without a process, but only a version whose suffix is ASCII is
    // unambiguous there (see resource_version_is_unambiguous); a portable tree with a suffixed build
    // still reads the version from the host process below.
    #[cfg(target_os = "windows")]
    {
        let resource = crate::device_probe::file_version_string(&sunshine_exe);
        if let Some(version) = installed_display_version(&get_sunshine_path())
            .filter(|version| record_matches_exe(version, resource.as_deref()))
        {
            return Ok(version);
        }
        if let Some(version) = resource.filter(|text| resource_version_is_unambiguous(text)) {
            return Ok(version);
        }
    }

    // `--version --json` is the build record (src/build_info.h): its `version` is PROJECT_VER whole, whatever follows the date (.杂鱼, a commit).
    // A host that predates it ignores --json and prints "<name> version: <version>", read below.
    let mut command = Command::new(sunshine_exe);
    command.args(["--version", "--json"]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let output = command.output().map_err(|error| describe_host_spawn_error(&error))?;

    // stdout only: the version line is there, and the other stream carries log text (GBK on a Chinese system) that is not a version.
    let (stdout, _) = crate::text_encoding::decode_output(&output);
    if let Some(version) = parse_version_output(&stdout) {
        debug!("✅ 解析到版本号: {}", version);
        return Ok(version);
    }

    Ok("Unknown".to_string())
}

fn parse_sunshine_config_content(content: &str) -> SunshineConfig {
    let mut config = SunshineConfig::default();

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim();

            match key {
                "port" => config.port = Some(value.to_string()),
                "adapter_name" => config.adapter_name = Some(value.to_string()),
                "resolutions" => config.resolutions = Some(value.to_string()),
                "fps" => config.fps = Some(value.to_string()),
                "locale" => config.locale = Some(value.to_string()),
                "pin_prompt" => config.pin_prompt = Some(value.to_string()),
                "client_fingerprint_remote_rules" => {
                    config.client_fingerprint_remote_rules = Some(value.to_string())
                }
                "client_fingerprint_rules_url" => {
                    config.client_fingerprint_rules_url = Some(value.to_string())
                }
                "client_fingerprint_rules_refresh_hours" => {
                    config.client_fingerprint_rules_refresh_hours = Some(value.to_string())
                }
                _ => {}
            }
        }
    }

    config
}

pub(crate) fn parse_sunshine_config_sync() -> Result<SunshineConfig, String> {
    let config_path = get_sunshine_path().join("config").join("sunshine.conf");

    if !config_path.exists() {
        return Ok(SunshineConfig {
            port: Some("47989".to_string()),
            ..Default::default()
        });
    }

    let content = std::fs::read_to_string(config_path).map_err(|e| e.to_string())?;
    Ok(parse_sunshine_config_content(&content))
}

#[tauri::command]
pub async fn parse_sunshine_config() -> Result<SunshineConfig, String> {
    parse_sunshine_config_sync()
}

const DEFAULT_WEB_UI_PORT: u16 = 47990;

#[tauri::command]
pub async fn get_sunshine_url() -> Result<String, String> {
    // 开发模式下优先使用环境变量，和本地代理保持一致
    if let Ok(url) = std::env::var("WEBUI_DEV_TARGET") {
        if let Some(base) = parse_url_to_base(&url) {
            return Ok(base);
        }
        return Err(format!("Invalid WEBUI_DEV_TARGET: {}", url));
    }

    // 优先检查命令行参数
    if let Some(url) = get_runtime_sunshine_url() {
        return Ok(url);
    }

    if let Some(url) = get_command_line_url() {
        return parse_url_to_base(&url).ok_or(url);
    }

    // 从配置文件读取端口
    let config = parse_sunshine_config().await?;

    Ok(local_sunshine_url_from_config(&config))
}

/// Resolve the Core instance installed on this machine. Tray traffic must not
/// follow the remote target selected for the main window.
pub async fn get_local_sunshine_url() -> Result<String, String> {
    let config = parse_sunshine_config().await?;
    Ok(local_sunshine_url_from_config(&config))
}

fn local_sunshine_url_from_config(config: &SunshineConfig) -> String {
    let port = local_web_ui_port(config);
    format!("https://127.0.0.1:{port}")
}

fn local_web_ui_port(config: &SunshineConfig) -> u16 {
    config
        .port
        .as_deref()
        .and_then(|p| p.parse::<u16>().ok())
        .and_then(|port| port.checked_add(1))
        .unwrap_or(DEFAULT_WEB_UI_PORT)
}

async fn local_tray_endpoint(resource: &str) -> Result<String, String> {
    let sunshine_url = get_local_sunshine_url().await?;
    Ok(format!(
        "{}/api/tray/{}",
        sunshine_url.trim_end_matches('/'),
        resource
    ))
}

pub async fn get_tray_events_url() -> Result<String, String> {
    // launch_splash_ack=1: this Panel answers launch_splash_shown, so the host may hold an app start for it (a bounded moment)
    local_tray_endpoint("events")
        .await
        .map(|url| format!("{url}?launch_splash_ack=1"))
}

/// Tells the host the launch splash is on the display with its first frame painted (tray action launch_splash_shown). The host starts the app on it.
pub async fn post_launch_splash_shown(
    launch_id: &str,
    panel_ms: i64,
    prepare_ms: i64,
) -> Result<(), String> {
    let action_url = local_tray_endpoint("action").await?;
    let client = create_https_client()?;
    let response = client
        .post(&action_url)
        .json(&serde_json::json!({
            "action": "launch_splash_shown",
            "launch_id": launch_id,
            "panel_ms": panel_ms,
            "prepare_ms": prepare_ms,
        }))
        .send()
        .await
        .map_err(|e| format!("Post launch splash answer failed: {e}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("Launch splash answer returned status {}", response.status()))
    }
}

fn parse_url_to_base(url: &str) -> Option<String> {
    url::Url::parse(url).ok().map(|parsed| {
        let host = parsed.host_str().unwrap_or("127.0.0.1");
        let port = parsed.port().unwrap_or(DEFAULT_WEB_UI_PORT);
        format!("{}://{}:{}", parsed.scheme(), host, port)
    })
}

pub fn set_runtime_sunshine_url(url: &str) -> Result<String, String> {
    let base = parse_url_to_base(url).ok_or_else(|| format!("Invalid Sunshine URL: {}", url))?;
    if let Ok(mut runtime_url) = RUNTIME_SUNSHINE_URL.write() {
        *runtime_url = Some(base.clone());
    }
    Ok(base)
}

fn get_runtime_sunshine_url() -> Option<String> {
    RUNTIME_SUNSHINE_URL
        .read()
        .ok()
        .and_then(|runtime_url| runtime_url.clone())
}

#[tauri::command]
pub fn get_command_line_url() -> Option<String> {
    std::env::args().find_map(|arg| arg.strip_prefix("--url=").map(String::from))
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SessionInfo {
    pub client_name: String,
    pub client_address: String,
    pub state: String,
    pub session_id: i32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32, // Current bitrate in Kbps
    pub host_audio: bool,
    pub enable_hdr: bool,
    pub enable_mic: bool,
    pub app_name: String,
    pub app_id: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
pub struct TrayClientSession {
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub client_name: String,
    #[serde(default)]
    pub highly_suspected_unknown_client: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct TrayTouchKeyboard {
    pub enabled: bool,
    pub session_id: u32,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct TrayVddState {
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub keep_enabled: bool,
    #[serde(default)]
    pub headless_create_enabled: bool,
    #[serde(default)]
    pub cooldown: bool,
    #[serde(default)]
    pub awaiting_confirmation: bool,
    #[serde(default)]
    pub confirmation_operation_id: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct TrayNotificationState {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub action: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct TrayOperationState {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct TrayState {
    #[serde(default)]
    pub protocol_version: u32,
    #[serde(default)]
    pub instance_id: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub can_end_stream: Option<bool>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub tooltip: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub pairing_client_name: String,
    #[serde(default)]
    pub sessions: Vec<TrayClientSession>,
    #[serde(default)]
    pub touch_keyboard: Option<TrayTouchKeyboard>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub updated_at_ms: i64,
    #[serde(default)]
    pub vdd: TrayVddState,
    #[serde(default)]
    pub notification: TrayNotificationState,
    #[serde(default)]
    pub operation: TrayOperationState,
    #[serde(default)]
    pub launch: TrayLaunchState,
}

/// The launch splash the host asks for (`launch` in the tray state, capability `launch-splash-v1`). It is handled on its own path (launch_splash.rs), so two
/// tray states that differ only here count as equal: a stage line must not rebuild the tray menu.
fn launch_display_ready_default() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TrayLaunchState {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub art: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub notice: String,
    #[serde(default)]
    pub display: String,
    /// False from the host accepting the launch until the display the stream captures is set up: the window is readied and not shown. A host that predates the
    /// field has no such phase (true).
    #[serde(default = "launch_display_ready_default")]
    pub display_ready: bool,
    #[serde(default)]
    pub pids: Vec<u32>,
    #[serde(default)]
    pub started_at_ms: i64,
    #[serde(default)]
    pub deadline_ms: i64,
}

impl Default for TrayLaunchState {
    fn default() -> Self {
        Self {
            id: String::new(),
            active: false,
            kind: String::new(),
            app_id: String::new(),
            app_name: String::new(),
            art: String::new(),
            stage: String::new(),
            notice: String::new(),
            display: String::new(),
            display_ready: true,
            pids: Vec::new(),
            started_at_ms: 0,
            deadline_ms: 0,
        }
    }
}

impl PartialEq for TrayLaunchState {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct TrayActionResponse {
    #[serde(default)]
    pub status: bool,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub operation_id: u64,
    #[serde(default)]
    pub tray_state: Option<TrayState>,
}

fn validate_tray_state(state: &TrayState) -> Result<(), String> {
    if state.protocol_version != TRAY_PROTOCOL_VERSION {
        return Err(format!(
            "Unsupported tray protocol version {} (expected {})",
            state.protocol_version, TRAY_PROTOCOL_VERSION
        ));
    }
    if state.instance_id.is_empty() {
        return Err("Tray state is missing core instance_id".to_string());
    }
    if !matches!(state.owner.as_str(), "gui" | "core" | "disabled") {
        return Err(format!("Unsupported tray owner '{}'", state.owner));
    }
    if !state.capabilities.iter().any(|value| value == "state-v1") {
        return Err("Tray state is missing required state-v1 capability".to_string());
    }
    Ok(())
}

pub(crate) fn parse_tray_state_json(response_text: &str) -> Result<TrayState, String> {
    let state: TrayState = serde_json::from_str(response_text)
        .map_err(|e| format!("Parse tray state failed: {}; body: {}", e, response_text))?;
    validate_tray_state(&state)?;
    Ok(state)
}

#[cfg(test)]
mod tray_protocol_tests {
    use super::*;

    fn valid_state() -> TrayState {
        TrayState {
            protocol_version: TRAY_PROTOCOL_VERSION,
            instance_id: "core-instance".to_string(),
            owner: "gui".to_string(),
            capabilities: vec!["state-v1".to_string(), "actions-v1".to_string()],
            ..Default::default()
        }
    }

    #[test]
    fn reads_optional_touch_keyboard_without_breaking_older_hosts() {
        let prefix = format!(
            r#"{{"protocol_version":{TRAY_PROTOCOL_VERSION},"instance_id":"core","owner":"gui","capabilities":["state-v1","touch-keyboard-v1"]"#
        );
        let enabled = parse_tray_state_json(&format!(
            r#"{prefix},"touch_keyboard":{{"enabled":true,"session_id":42}}}}"#
        ))
        .unwrap();
        assert_eq!(
            enabled.touch_keyboard,
            Some(TrayTouchKeyboard {
                enabled: true,
                session_id: 42
            })
        );
        let disabled = parse_tray_state_json(&format!(
            r#"{prefix},"touch_keyboard":{{"enabled":false,"session_id":42}}}}"#
        ))
        .unwrap();
        assert_eq!(
            disabled.touch_keyboard,
            Some(TrayTouchKeyboard {
                enabled: false,
                session_id: 42
            })
        );
        let cleared =
            parse_tray_state_json(&format!(r#"{prefix},"touch_keyboard":null}}"#)).unwrap();
        assert_eq!(cleared.touch_keyboard, None);
        let old = parse_tray_state_json(&format!(r#"{prefix}}}"#)).unwrap();
        assert_eq!(old.touch_keyboard, None);
        assert!(
            parse_tray_state_json(&format!(r#"{prefix},"touch_keyboard":{{"enabled":true}}}}"#))
                .is_err()
        );
    }

    #[test]
    fn reads_the_launch_splash_state_and_does_not_count_it_when_comparing_states() {
        let json = format!(
            r#"{{"protocol_version":{TRAY_PROTOCOL_VERSION},"instance_id":"core","owner":"gui","capabilities":["state-v1","launch-splash-v1"],
                "launch":{{"id":"1-1","active":true,"kind":"launch","app_id":"13","app_name":"原神","art":"C:/covers/a.jpg","stage":"preparing",
                "notice":"direct","display":"\\\\.\\DISPLAY3","pids":[4,5],"started_at_ms":10,"deadline_ms":60010}}}}"#
        );
        let state = parse_tray_state_json(&json).unwrap();
        assert_eq!(state.launch.id, "1-1");
        assert!(state.launch.active);
        assert_eq!(state.launch.app_name, "原神");
        assert_eq!(state.launch.stage, "preparing");
        assert_eq!(state.launch.pids, vec![4, 5]);
        assert_eq!(state.launch.deadline_ms, 60010);
        // a host without the field is a state with no launch
        let old = parse_tray_state_json(&format!(r#"{{"protocol_version":{TRAY_PROTOCOL_VERSION},"instance_id":"core","owner":"gui","capabilities":["state-v1"]}}"#)).unwrap();
        assert_eq!(old.launch.id, "");
        assert!(!old.launch.active);
        // only the launch differs: the tray menu is not rebuilt for it
        let mut other = state.clone();
        other.launch.stage = "waiting-window".to_string();
        assert_eq!(state, other);
        other.status = "streaming".to_string();
        assert_ne!(state, other);
    }

    #[test]
    fn accepts_supported_tray_protocol() {
        assert!(validate_tray_state(&valid_state()).is_ok());
    }

    async fn stalled_tray_request(send_headers: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/state", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            if send_headers {
                // Successful headers must not exempt a stalled response body
                // from the same three-second request deadline.
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{")
                    .await
                    .unwrap();
            }
            std::future::pending::<()>().await;
        });
        let result = tokio::time::timeout(
            TRAY_STATE_TIMEOUT + std::time::Duration::from_secs(2),
            request_tray_state(&endpoint),
        )
        .await;
        server.abort();
        result
            .expect("tray request exceeded its deadline")
            .unwrap_err()
    }

    #[tokio::test]
    async fn tray_status_times_out_when_core_never_sends_headers() {
        let error = stalled_tray_request(false).await;
        assert!(error.starts_with("Request tray state failed:"), "{error}");
    }

    #[tokio::test]
    async fn tray_status_times_out_when_core_stalls_the_body() {
        let error = stalled_tray_request(true).await;
        assert!(
            error.starts_with("Read tray state response failed:"),
            "{error}"
        );
    }

    #[test]
    fn rejects_incomplete_tray_protocol() {
        let mut state = valid_state();
        state.instance_id.clear();
        assert!(validate_tray_state(&state).is_err());

        let mut state = valid_state();
        state.owner = "unknown".to_string();
        assert!(validate_tray_state(&state).is_err());

        let mut state = valid_state();
        state.capabilities.clear();
        assert!(validate_tray_state(&state).is_err());
    }

    #[test]
    fn native_credential_is_bound_to_the_installed_host() {
        let client = HostClient { client: reqwest::Client::new(), port: Some(47990), credential: reqwest::header::HeaderValue::from_static("test-token") };
        for (endpoint, allowed) in [("https://localhost:47990/api/config", true), ("https://[::1]:47990/", true), ("https://other.example:47990/", false), ("http://127.0.0.1:48081/", false)] {
            assert_eq!(client.get(endpoint).build().unwrap().headers().contains_key("x-sunshine-local-token"), allowed);
        }
    }

    #[test]
    fn local_tray_url_uses_the_configured_core_port() {
        let config = SunshineConfig {
            port: Some("48000".to_string()),
            ..Default::default()
        };
        assert_eq!(
            local_sunshine_url_from_config(&config),
            "https://127.0.0.1:48001"
        );
    }

    #[test]
    fn parses_persisted_ui_locale() {
        let config = parse_sunshine_config_content(
            r#"
                locale = zh_TW
            "#,
        );

        assert_eq!(config.locale.as_deref(), Some("zh_TW"));
    }

    #[test]
    fn parses_where_a_pairing_request_asks_for_its_pin() {
        let config = parse_sunshine_config_content("port = 47989\npin_prompt = panel\n# pin_prompt = fullscreen\n");
        assert_eq!(config.pin_prompt.as_deref(), Some("panel"));
        assert_eq!(parse_sunshine_config_content("locale = en\n").pin_prompt, None);
    }

    #[tokio::test]
    async fn latest_locale_wins() {
        let persisted = std::sync::Arc::new(tokio::sync::Mutex::new(None));
        let completion_order = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));

        async fn persist(
            locale: &'static str,
            delay_ms: u64,
            persisted: std::sync::Arc<tokio::sync::Mutex<Option<&'static str>>>,
            completion_order: std::sync::Arc<tokio::sync::Mutex<Vec<&'static str>>>,
        ) {
            serialize_locale_write(async move {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                *persisted.lock().await = Some(locale);
                completion_order.lock().await.push(locale);
            })
            .await;
        }

        tokio::join!(
            persist("en", 30, persisted.clone(), completion_order.clone()),
            persist("ja", 10, persisted.clone(), completion_order.clone()),
            persist("zh", 0, persisted.clone(), completion_order.clone()),
        );

        assert_eq!(*completion_order.lock().await, ["en", "ja", "zh"]);
        assert_eq!(*persisted.lock().await, Some("zh"));
    }

    #[test]
    fn restart_surfaces_connection_failures() {
        let error = handle_restart_action_error(TrayActionRequestError::Connect(
            "connection refused".to_string(),
        ))
        .unwrap_err();

        assert_eq!(error, "connection refused");
    }

    #[test]
    fn restart_tolerates_an_interrupted_response() {
        let response = handle_restart_action_error(TrayActionRequestError::DeliveryUnknown(
            "connection closed".to_string(),
        ))
        .unwrap();

        assert!(response.is_none());
    }

    async fn tray_action_reply_error(reply: &[u8]) -> TrayActionRequestError {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api/tray/action", listener.local_addr().unwrap());
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let serve = async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut header = String::new();
            loop {
                assert_ne!(socket.read_line(&mut header).await.unwrap(), 0);
                if header == "\r\n" {
                    break;
                }
                header.clear();
            }
            socket.get_mut().write_all(reply).await.unwrap();
            socket.get_mut().shutdown().await.unwrap();
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(send_tray_action_request(client.post(endpoint)), serve)
        })
        .await
        .expect("tray action did not complete");

        result.unwrap_err()
    }

    #[tokio::test]
    async fn shutdown_waits_for_core_cleanup_after_losing_the_reply() {
        let error = tray_action_reply_error(b"").await;
        assert!(matches!(&error, TrayActionRequestError::DeliveryUnknown(_)));

        tokio::time::pause();
        let mut stopped = [false, false, true].into_iter();
        assert!(confirm_tray_host_stopped(&error, async || stopped.next().unwrap()).await);
        assert_eq!(stopped.next(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_requires_a_confirmed_host_stop_after_a_connection_failure() {
        let error = TrayActionRequestError::Connect("connection refused".to_string());

        assert!(confirm_tray_host_stopped(&error, async || true).await);
        assert!(!confirm_tray_host_stopped(&error, async || false).await);
    }

    #[tokio::test]
    async fn shutdown_keeps_an_http_rejection_if_the_response_body_is_lost() {
        let error =
            tray_action_reply_error(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 3\r\n\r\n{")
                .await;
        assert!(matches!(&error, TrayActionRequestError::Response(_)));
        assert!(!confirm_tray_host_stopped(&error, async || panic!("Core sent a rejection")).await);
        assert!(error.into_message().contains("401 Unauthorized"));
    }

    #[test]
    fn config_save_response_requires_business_success() {
        assert!(validate_config_save_response(r#"{"status":"true"}"#).is_ok());
        assert!(validate_config_save_response(r#"{"status":true}"#).is_ok());

        let error = validate_config_save_response(
            r#"{"status":"false","error":"failed to persist configuration"}"#,
        )
        .unwrap_err();
        assert!(error.contains("failed to persist configuration"));
    }

    #[test]
    fn config_save_response_rejects_missing_or_invalid_status() {
        assert!(validate_config_save_response(r#"{}"#).is_err());
        assert!(validate_config_save_response("not json").is_err());
    }
}

#[derive(Debug)]
enum TrayActionRequestError {
    BeforeSend(String),
    Connect(String),
    DeliveryUnknown(String),
    Response(String),
}

impl TrayActionRequestError {
    fn into_message(self) -> String {
        match self {
            Self::BeforeSend(message)
            | Self::Connect(message)
            | Self::DeliveryUnknown(message)
            | Self::Response(message) => message,
        }
    }
}

fn handle_restart_action_error(
    error: TrayActionRequestError,
) -> Result<Option<TrayActionResponse>, String> {
    match error {
        TrayActionRequestError::DeliveryUnknown(message) => {
            debug!("Sunshine restart response was interrupted: {}", message);
            Ok(None)
        }
        error => Err(error.into_message()),
    }
}

async fn post_tray_action_request(
    action: &str,
    enabled: Option<bool>,
    notification_id: Option<u64>,
    operation_id: Option<u64>,
) -> Result<TrayActionResponse, TrayActionRequestError> {
    let action_url = local_tray_endpoint("action")
        .await
        .map_err(TrayActionRequestError::BeforeSend)?;

    let client = create_https_client().map_err(TrayActionRequestError::BeforeSend)?;
    let mut body = serde_json::json!({ "action": action });
    if let Some(enabled) = enabled {
        body["enabled"] = serde_json::json!(enabled);
    }
    if let Some(notification_id) = notification_id {
        body["notification_id"] = serde_json::json!(notification_id);
    }
    if let Some(operation_id) = operation_id {
        body["operation_id"] = serde_json::json!(operation_id);
    }

    send_tray_action_request(client.post(&action_url).json(&body)).await
}

async fn send_tray_action_request(
    request: reqwest::RequestBuilder,
) -> Result<TrayActionResponse, TrayActionRequestError> {
    let response = request.send().await.map_err(|e| {
        let message = format!("Post tray action failed: {}", e);
        if e.is_connect() {
            TrayActionRequestError::Connect(message)
        } else {
            TrayActionRequestError::DeliveryUnknown(message)
        }
    })?;

    let status = response.status();
    let response_text = response.text().await;
    if !status.is_success() {
        let detail = response_text.unwrap_or_else(|error| error.to_string());
        return Err(TrayActionRequestError::Response(format!(
            "Tray action failed (status {status}): {detail}"
        )));
    }
    let response_text = response_text.map_err(|e| {
        TrayActionRequestError::DeliveryUnknown(format!("Read tray action response failed: {}", e))
    })?;

    let result: TrayActionResponse = serde_json::from_str(&response_text).map_err(|e| {
        TrayActionRequestError::Response(format!(
            "Parse tray action failed: {}; body: {}",
            e, response_text
        ))
    })?;
    let state = result.tray_state.as_ref().ok_or_else(|| {
        TrayActionRequestError::Response("Tray action response is missing tray_state".to_string())
    })?;
    validate_tray_state(state).map_err(TrayActionRequestError::Response)?;
    Ok(result)
}

pub async fn post_tray_action(
    action: &str,
    enabled: Option<bool>,
) -> Result<TrayActionResponse, String> {
    post_tray_action_request(action, enabled, None, None)
        .await
        .map_err(TrayActionRequestError::into_message)
}

pub async fn post_tray_restart_action() -> Result<Option<TrayActionResponse>, String> {
    crate::host_facts::expect_stop(180_000);
    match post_tray_action_request("restart", None, None, None).await {
        Ok(response) => Ok(Some(response)),
        Err(error) => handle_restart_action_error(error),
    }
}

#[cfg(any(target_os = "windows", test))]
async fn confirm_tray_host_stopped(
    error: &TrayActionRequestError,
    mut is_stopped: impl AsyncFnMut() -> bool,
) -> bool {
    use std::time::Duration;

    match error {
        TrayActionRequestError::Response(_) => false,
        TrayActionRequestError::BeforeSend(_) => is_stopped().await,
        TrayActionRequestError::Connect(_) | TrayActionRequestError::DeliveryUnknown(_) => {
            // Core can close HTTPS before its process and service finish stopping.
            // Allow its 10-second shutdown watchdog plus time for the service to report stopped.
            tokio::time::timeout(Duration::from_secs(12), async {
                while !is_stopped().await {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            })
            .await
            .is_ok()
        }
    }
}

pub(super) async fn post_tray_shutdown_action() -> Result<(), String> {
    crate::host_facts::expect_stop(30_000);
    let error = match post_tray_action_request("shutdown", None, None, None).await {
        Ok(response) if response.status => return Ok(()),
        Ok(response) if !response.error.is_empty() => return Err(response.error),
        Ok(_) => return Err("Sunshine shutdown was rejected".to_string()),
        Err(error) => error,
    };

    #[cfg(target_os = "windows")]
    if confirm_tray_host_stopped(&error, async || {
        matches!(
            tokio::task::spawn_blocking(crate::sunshine_service::host_is_stopped).await,
            Ok(true)
        )
    })
    .await
    {
        debug!(
            "Sunshine is stopped after the tray shutdown request failed: {}",
            error.into_message()
        );
        return Ok(());
    }

    Err(error.into_message())
}

pub async fn acknowledge_tray_notification(
    notification_id: u64,
) -> Result<TrayActionResponse, String> {
    post_tray_action_request("notification_ack", None, Some(notification_id), None)
        .await
        .map_err(TrayActionRequestError::into_message)
}

pub async fn confirm_vdd_keep(operation_id: u64, keep: bool) -> Result<TrayActionResponse, String> {
    post_tray_action_request("vdd_confirm_keep", Some(keep), None, Some(operation_id))
        .await
        .map_err(TrayActionRequestError::into_message)
}

impl SessionInfo {
    fn from_json(session_obj: &serde_json::Value) -> Self {
        Self {
            client_name: session_obj
                .get("client_name")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string(),
            client_address: session_obj
                .get("client_address")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            state: session_obj
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or("UNKNOWN")
                .to_string(),
            session_id: session_obj
                .get("session_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as i32,
            width: session_obj
                .get("width")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            height: session_obj
                .get("height")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            fps: session_obj.get("fps").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            bitrate: session_obj
                .get("bitrate")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            host_audio: session_obj
                .get("host_audio")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            enable_hdr: session_obj
                .get("enable_hdr")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            enable_mic: session_obj
                .get("enable_mic")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            app_name: session_obj
                .get("app_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            app_id: session_obj
                .get("app_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as i32,
        }
    }
}

pub async fn get_tray_state() -> Result<TrayState, String> {
    let tray_state_url = local_tray_endpoint("state").await?;
    request_tray_state(&tray_state_url).await
}

async fn request_tray_state(tray_state_url: &str) -> Result<TrayState, String> {
    let client = create_https_client()?;
    // The shared client waits up to ten seconds (a starved host). The tray menu must not: a core that accepts and then stalls has three seconds, on the headers and on the body.
    let response = client
        .get(tray_state_url)
        .timeout(TRAY_STATE_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Request tray state failed: {}", e))?;

    let status = response.status();
    let response_text = response
        .text()
        .await
        .map_err(|e| format!("Read tray state response failed: {}", e))?;

    if !status.is_success() {
        return Err(format!(
            "Tray state request failed (status {}): {}",
            status, response_text
        ));
    }

    parse_tray_state_json(&response_text)
}

#[derive(Debug, Deserialize)]
pub struct ClientFingerprintRuleInstallResponse {
    pub status: bool,
    pub installed: bool,
    pub unchanged: bool,
    pub revision: u64,
}

pub async fn post_client_fingerprint_rules(
    envelope: &str,
) -> Result<ClientFingerprintRuleInstallResponse, String> {
    let endpoint = local_tray_endpoint("client-fingerprint-rules").await?;
    let client = create_https_client()?;
    let response = client
        .post(&endpoint)
        .json(&serde_json::json!({ "envelope": envelope }))
        .send()
        .await
        .map_err(|e| format!("Submit client fingerprint rules failed: {}", e))?;

    let status = response.status();
    let response_text = response
        .text()
        .await
        .map_err(|e| format!("Read client fingerprint rule response failed: {}", e))?;
    if !status.is_success() {
        return Err(format!(
            "Client fingerprint rules were rejected (status {}): {}",
            status, response_text
        ));
    }

    let result: ClientFingerprintRuleInstallResponse = serde_json::from_str(&response_text)
        .map_err(|e| {
            format!(
                "Parse client fingerprint rule response failed: {}; body: {}",
                e, response_text
            )
        })?;
    if !result.status {
        return Err("Client fingerprint rule response reported failure".to_string());
    }
    Ok(result)
}

pub(crate) fn configured_web_ui_port() -> Option<u16> {
    parse_sunshine_config_sync()
        .ok()
        .map(|config| local_web_ui_port(&config))
}

/// The local credential belongs to the installed host, even while the main window displays a different target.
pub(crate) fn is_local_host_endpoint(url: &url::Url, port: Option<u16>) -> bool {
    matches!(url.scheme(), "http" | "https")
        && port.is_some()
        && url.port_or_known_default() == port
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

pub struct HostClient {
    client: reqwest::Client,
    port: Option<u16>,
    credential: reqwest::header::HeaderValue,
}

impl HostClient {
    fn new(builder: reqwest::ClientBuilder) -> Result<Self, String> {
        let mut credential = reqwest::header::HeaderValue::from_str(&read_local_auth_token()?)
            .map_err(|_| "Invalid local host credential".to_string())?;
        credential.set_sensitive(true);
        let client = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            port: configured_web_ui_port(),
            credential,
        })
    }

    fn request(
        &self,
        method: reqwest::Method,
        endpoint: impl AsRef<str>,
    ) -> reqwest::RequestBuilder {
        let url = endpoint.as_ref();
        let request = self.client.request(method, url);
        if url::Url::parse(url).is_ok_and(|url| is_local_host_endpoint(&url, self.port)) {
            request.header("X-Sunshine-Local-Token", self.credential.clone())
        } else {
            request
        }
    }

    pub fn get(&self, endpoint: impl AsRef<str>) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::GET, endpoint)
    }

    pub fn post(&self, endpoint: impl AsRef<str>) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::POST, endpoint)
    }

    pub fn patch(&self, endpoint: impl AsRef<str>) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::PATCH, endpoint)
    }

    pub fn delete(&self, endpoint: impl AsRef<str>) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::DELETE, endpoint)
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            client: reqwest::Client::new(),
            port: None,
            credential: reqwest::header::HeaderValue::from_static("test"),
        }
    }
}

pub fn create_https_client() -> Result<HostClient, String> {
    HostClient::new(
        reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            // Host traffic stays on this computer: an environment/system proxy in the path adds
            // forwarding headers the host treats as untrusted, which would disable the local token.
            // a loopback connect is accepted or refused at once; this long only a starved host (a VM that has just started) is waited for, where 500 ms made it a failed call
            .connect_timeout(std::time::Duration::from_millis(3000))
            .read_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(10)),
    )
}

/// How long the transfer client waits for the answer to start.
pub const TRANSFER_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);

/// For a file chunk the host pastes from a client: Sunshine answers once the
/// client has sent the chunk, which can take up to its ticket deadline (46 s
/// for a 1 MiB chunk, see file_transfer::inbound::CHUNK), with nothing on
/// the wire meanwhile.
pub fn create_transfer_https_client() -> Result<HostClient, String> {
    HostClient::new(
        reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .connect_timeout(std::time::Duration::from_millis(3000))
            .read_timeout(TRANSFER_READ_TIMEOUT)
            .timeout(std::time::Duration::from_secs(90)),
    )
}

pub fn create_sse_https_client() -> Result<HostClient, String> {
    HostClient::new(
        reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .connect_timeout(std::time::Duration::from_secs(10)),
    )
}

fn read_local_auth_token() -> Result<String, String> {
    // Read at client construction time so direct host callers follow a token
    // rotation without keeping the previous value in a process-wide client
    // [panel-rust-read-to-string] [panel-reqwest-request-builder].
    crate::local_credential::read(&config_dir().join("local-auth.token")).map_err(|error| error.to_string())
}

fn validate_config_save_response(body: &str) -> Result<(), String> {
    let response: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| format!("Sunshine Config API returned invalid JSON: {error}"))?;
    let succeeded = match response.get("status") {
        Some(serde_json::Value::Bool(status)) => *status,
        Some(serde_json::Value::String(status)) => status.eq_ignore_ascii_case("true"),
        _ => {
            return Err("Sunshine Config API response is missing a valid status".to_string());
        }
    };
    if succeeded {
        return Ok(());
    }

    let detail = response
        .get("error")
        .and_then(serde_json::Value::as_str)
        .filter(|error| !error.trim().is_empty())
        .unwrap_or("Sunshine rejected the configuration");
    Err(format!(
        "Sunshine Config API rejected configuration: {detail}"
    ))
}

/// POST 配置数据到 Sunshine Config API
/// 封装了获取 URL、创建客户端、POST 请求和错误处理的完整流程
pub async fn post_sunshine_config(
    config_data: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    post_sunshine_config_reporting(config_data).await.map(|_| ())
}

/// The same, and the host's answer: a host that applies a saved value at once says so in it (`max_bitrate_in_force`, `sessions_updated`), which the tray's bitrate slider reads back.
pub async fn post_sunshine_config_reporting(
    config_data: &serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let sunshine_url = get_sunshine_url()
        .await
        .map_err(|e| format!("Cannot get Sunshine URL: {}", e))?;
    post_sunshine_config_to(&sunshine_url, config_data).await
}

async fn post_sunshine_config_to(
    sunshine_url: &str,
    config_data: &serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let config_url = format!("{}/api/config", sunshine_url.trim_end_matches('/'));

    let client = create_https_client()?;
    let mut response = client
        .post(&config_url)
        .json(config_data)
        .send()
        .await
        .map_err(|e| format!("调用 Sunshine Config API 失败: {}", e))?;

    let status = response.status();
    if response
        .content_length()
        .is_some_and(|size| size > MAX_CONFIG_SAVE_RESPONSE_BYTES as u64)
    {
        return Err("Sunshine Config API response exceeds 64 KiB".to_string());
    }
    let mut response_bytes = Vec::with_capacity(
        response
            .content_length()
            .unwrap_or_default()
            .min(MAX_CONFIG_SAVE_RESPONSE_BYTES as u64) as usize,
    );
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("无法读取 Sunshine Config API 响应: {error}"))?
    {
        if response_bytes.len().saturating_add(chunk.len()) > MAX_CONFIG_SAVE_RESPONSE_BYTES {
            return Err("Sunshine Config API response exceeds 64 KiB".to_string());
        }
        response_bytes.extend_from_slice(&chunk);
    }
    let response_body = String::from_utf8(response_bytes)
        .map_err(|error| format!("Sunshine Config API 响应不是有效 UTF-8: {error}"))?;
    if !status.is_success() {
        return Err(format!(
            "Sunshine Config API 返回错误 (状态: {}): {}",
            status, response_body
        ));
    }
    validate_config_save_response(&response_body)?;
    serde_json::from_str(&response_body).map_err(|error| format!("Sunshine Config API returned invalid JSON: {error}"))
}

#[tauri::command]
pub async fn get_active_sessions() -> Result<Vec<SessionInfo>, String> {
    let sunshine_url = get_sunshine_url().await?;
    let sessions_url = format!(
        "{}/api/runtime/sessions",
        sunshine_url.trim_end_matches('/')
    );

    debug!("📡 获取活动会话: {}", sessions_url);

    let client = create_https_client()?;

    let response = client
        .get(&sessions_url)
        .send()
        .await
        .map_err(|e| format!("请求会话信息失败: {}", e))?;

    let status = response.status();

    debug!("📡 获取 sessions 响应状态码: {}", status);

    // 检查 Content-Type
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    let response_text = response
        .text()
        .await
        .map_err(|e| format!("读取响应失败: {}", e))?;

    debug!("📡 获取 sessions 响应内容: {}", response_text);

    // 如果是 404 或 XML 响应，返回空数组（没有会话是正常情况）
    if status == 404
        || content_type.contains("xml")
        || response_text.trim_start().starts_with("<?xml")
    {
        debug!("⚠️ 没有活动会话 (404 或 XML 响应)");
        return Ok(Vec::new());
    }

    // 如果状态码不是成功，但也不是 404，返回错误
    if !status.is_success() {
        error!("❌ 错误响应: {}", response_text);
        return Err(format!(
            "获取会话信息失败 (状态: {}): {}",
            status, response_text
        ));
    }

    // 尝试解析 JSON
    let json: serde_json::Value = serde_json::from_str(&response_text)
        .map_err(|e| format!("解析 JSON 失败: {}，响应内容: {}", e, response_text))?;

    debug!("📡 解析后的 JSON: {:#}", json);

    // 检查 API 响应状态
    if json.get("success").and_then(|v| v.as_bool()) == Some(false) {
        let error_msg = json
            .get("status_message")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误");
        return Err(format!("API 返回错误: {}", error_msg));
    }

    // 解析会话列表
    let sessions = json
        .get("sessions")
        .and_then(|v| v.as_array())
        .map(|sessions_array| {
            debug!("📡 找到 {} 个会话", sessions_array.len());
            sessions_array
                .iter()
                .map(SessionInfo::from_json)
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| {
            warn!("⚠️ 响应中没有 'sessions' 字段或不是数组");
            debug!("📡 JSON 结构: {:#}", json);
            Vec::new()
        });

    info!("✅ 获取到 {} 个活动会话", sessions.len());
    Ok(sessions)
}

#[tauri::command]
pub async fn stop_all_sessions() -> Result<String, String> {
    let sunshine_url = get_sunshine_url().await?;
    let stop_url = format!(
        "{}/api/runtime/sessions/stop",
        sunshine_url.trim_end_matches('/')
    );

    info!("📡 请求断开所有串流会话: {}", stop_url);

    let client = create_https_client()?;
    let response = client
        .post(&stop_url)
        .json(&serde_json::json!({}))
        .send()
        .await
        .map_err(|e| format!("请求断开会话失败: {}", e))?;

    let status = response.status();
    let response_text = response
        .text()
        .await
        .map_err(|e| format!("读取断开会话响应失败: {}", e))?;

    if !status.is_success() {
        error!("❌ 断开会话失败 (状态: {}): {}", status, response_text);
        return Err(format!(
            "断开会话失败 (状态: {}): {}",
            status, response_text
        ));
    }

    info!("✅ 已请求断开所有串流会话");
    Ok(response_text)
}

#[tauri::command]
pub async fn change_bitrate(client_name: String, bitrate: u32) -> Result<String, String> {
    // 验证码率范围
    if !(1..=800000).contains(&bitrate) {
        return Err("码率值必须在 1-800000 Kbps 之间".to_string());
    }

    // 构建请求 URL
    let sunshine_url = get_sunshine_url().await?;
    let base_url =
        Url::parse(&sunshine_url).map_err(|e| format!("解析 Sunshine URL 失败: {}", e))?;

    let mut change_bitrate_url = base_url
        .join("api/runtime/bitrate")
        .map_err(|e| format!("构建 URL 失败: {}", e))?;

    change_bitrate_url
        .query_pairs_mut()
        .append_pair("bitrate", &bitrate.to_string())
        .append_pair("clientname", &client_name);

    info!("📡 调整码率: {} -> {} Kbps", client_name, bitrate);
    debug!("📡 请求 URL: {}", change_bitrate_url);

    // 发送请求
    let client = create_https_client()?;
    let response = client
        .get(change_bitrate_url.as_str())
        .send()
        .await
        .map_err(|e| format!("请求调整码率失败: {}", e))?;

    let status = response.status();
    debug!("📡 HTTP 状态码: {}", status);

    // 读取响应内容
    let response_text = response
        .text()
        .await
        .map_err(|e| format!("读取响应失败: {}", e))?;

    // 检查 HTTP 状态码
    if !status.is_success() {
        return Err(match status.as_u16() {
            401 => "身份验证失败，请检查 Sunshine 配置".to_string(),
            403 => "访问被拒绝，仅允许 localhost 访问".to_string(),
            _ => format!("HTTP 错误 (状态码: {}): {}", status, response_text),
        });
    }

    // 解析 JSON 响应
    let json: serde_json::Value = serde_json::from_str(&response_text)
        .map_err(|e| format!("解析 JSON 失败: {}，响应内容: {}", e, response_text))?;

    debug!("📡 解析后的 JSON: {:#}", json);

    // 检查响应状态
    match json.get("success").and_then(|v| v.as_bool()) {
        Some(true) => {
            info!("✅ 码率调整成功");
            Ok(format!("码率已调整为 {} Kbps", bitrate))
        }
        Some(false) => {
            let error_msg = json
                .get("status_message")
                .and_then(|v| v.as_str())
                .unwrap_or("未知错误");
            let status_code = json
                .get("status_code")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            error!("❌ 码率调整失败: {} (状态码: {})", error_msg, status_code);

            // 根据状态码提供详细提示
            let error_message = if status_code == 404 {
                format!(
                    "码率调整失败: {}\n\n提示：请确认客户端名称是否正确，或会话是否处于 RUNNING 状态",
                    error_msg
                )
            } else {
                format!("码率调整失败: {}", error_msg)
            };

            Err(error_message)
        }
        None => {
            warn!("⚠️ 响应格式无效，无法解析 success 字段");
            Err("无效的响应格式".to_string())
        }
    }
}

/// 检查 Sunshine 是否以用户模式运行（非服务模式）
/// Reads the SCM and a process snapshot (sunshine_service), not `sc query` / `tasklist` text. Blocking: call
/// it in spawn_blocking.
pub(crate) fn is_sunshine_running_in_user_mode_impl() -> Result<bool, String> {
    Ok(crate::sunshine_service::running_in_user_mode())
}

/// 检查 Sunshine 是否以用户模式运行（Tauri 命令，在后台线程执行阻塞逻辑，避免卡住 WebView）
#[tauri::command]
pub async fn is_sunshine_running_in_user_mode() -> Result<bool, String> {
    match tokio::task::spawn_blocking(is_sunshine_running_in_user_mode_impl).await {
        Ok(inner) => inner,
        Err(e) => Err(e.to_string()),
    }
}

/// 切换 Sunshine 运行模式（用户模式 ↔ 服务模式）through the hardened elevated helper (sunshine_service): no
/// PowerShell, no `net stop` / `taskkill`. With live streams `acknowledge_live_stream` must be true
/// (SVC-CONFIRM-002); the callers ask first.
#[tauri::command]
pub async fn toggle_sunshine_mode(acknowledge_live_stream: Option<bool>) -> Result<String, String> {
    crate::host_facts::expect_stop(180_000);
    let mode =
        crate::sunshine_service::toggle_host_mode(acknowledge_live_stream.unwrap_or(false)).await?;
    let mode_name = if mode == "user" {
        "用户模式"
    } else {
        "服务模式"
    };
    info!("✅ 已切换到{}", mode_name);
    Ok(format!("已切换到{}", mode_name))
}

/// 重启 Sunshine through the hardened elevated helper (or, without the service, as the current user); see
/// sunshine_service::restart_host.
#[tauri::command]
pub async fn restart_sunshine_service(
    acknowledge_live_stream: Option<bool>,
) -> Result<String, String> {
    // the stop that follows is asked for: the panel must not call it a crash
    crate::host_facts::expect_stop(180_000);
    info!("🔄 开始重启 Sunshine 服务...");
    crate::sunshine_service::restart_host(acknowledge_live_stream.unwrap_or(false)).await
}

/// 以用户模式重启 Sunshine（非服务模式，但需要管理员权限）
/// @deprecated 使用 sunshine::toggle_sunshine_mode 代替
#[tauri::command]
pub async fn restart_sunshine_in_user_mode(
    acknowledge_live_stream: Option<bool>,
) -> Result<String, String> {
    toggle_sunshine_mode(acknowledge_live_stream).await
}

/// 获取 Sunshine 配置中的 locale 设置（通过 API 获取实时值）
#[tauri::command]
pub async fn get_sunshine_locale() -> Result<String, String> {
    let sunshine_url = get_sunshine_url()
        .await
        .map_err(|e| format!("Cannot get Sunshine URL: {}", e))?;

    let locale_url = format!("{}/api/configLocale", sunshine_url.trim_end_matches('/'));
    let client = create_https_client()?;

    let response = client
        .get(&locale_url)
        .send()
        .await
        .map_err(|e| format!("Failed to get locale from Sunshine API: {}", e))?;

    if response.status().is_success() {
        let json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse locale response: {}", e))?;
        Ok(json["locale"].as_str().unwrap_or("en").to_string())
    } else {
        // API 不可达时回退到本地配置文件
        let config = parse_sunshine_config().await?;
        Ok(config.locale.unwrap_or_else(|| "en".to_string()))
    }
}

/// 设置 Sunshine 配置中的 locale
/// 先读取完整配置，合并 locale 字段后再写回，避免覆盖其他配置项
async fn serialize_locale_write<T>(operation: impl Future<Output = T>) -> T {
    // /api/config 是整表替换语义：读文件与 POST 之间必须与其他全表写者互斥，
    // 否则并发写者的字段会被旧快照覆盖丢失（见 controller_hub.rs 的锁约定）。
    let _guard = crate::device_config::DEVICE_CONFIG_LOCK.lock().await;
    operation.await
}

#[tauri::command]
pub async fn set_sunshine_locale(locale: String) -> Result<String, String> {
    serialize_locale_write(async move {
        let mut config_data = crate::vdd::read_full_sunshine_config()
            .await
            .unwrap_or_default();
        config_data.insert("locale".to_string(), serde_json::json!(locale));

        post_sunshine_config(&config_data).await?;
        info!("✅ Locale updated to '{}' via Sunshine API", locale);
        Ok("success".to_string())
    })
    .await
}

#[cfg(all(test, target_os = "windows"))]
mod direct_read_tests {
    use super::*;

    /// Run on a machine with Sunshine installed: `cargo test --bin sunshine-gui -- --ignored uninstall_record --nocapture`.
    #[test]
    #[ignore]
    fn the_version_comes_from_the_uninstall_record_of_this_install() {
        let host_dir = get_sunshine_path();
        let from_record = installed_display_version(&host_dir);
        println!("host dir {host_dir:?}: uninstall record {from_record:?}");
        let version = read_sunshine_version().expect("the version is read");
        println!("read_sunshine_version -> {version:?}");
        assert!(!version.is_empty() && version != "Unknown", "{version:?}");
    }

    /// Run on a machine with Sunshine installed: `cargo test --bin sunshine-gui -- --ignored direct_read_matches --nocapture`.
    #[test]
    #[ignore]
    fn version_resource_direct_read_matches_the_version_flag() {
        use std::os::windows::process::CommandExt;
        let exe = get_sunshine_path().join("sunshine.exe");
        let t = std::time::Instant::now();
        let raw_resource = crate::device_probe::file_version_string(&exe);
        let resource = raw_resource.clone().filter(|text| resource_version_is_unambiguous(text));
        let resource_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let output = Command::new(&exe)
            .arg("--version")
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        let (stdout, stderr) = crate::text_encoding::decode_output(&output);
        println!(
            "version: resource {resource_ms:.1} ms {resource:?}; --version {:.1} ms {:?}",
            t.elapsed().as_secs_f64() * 1000.0,
            format!("{stdout}{stderr}").trim()
        );
        let printed = format!("{stdout}{stderr}");
        match resource {
            Some(resource) => assert!(
                printed.contains(&resource),
                "--version prints {printed:?}, the resource says {resource}"
            ),
            None => println!(
                "the resource text is ambiguous (non-ASCII suffix); the uninstall key or the host process supplies the version"
            ),
        }
    }
}

#[cfg(test)]
mod version_source_tests {
    use super::*;

    #[test]
    fn ascii_suffixed_resource_versions_are_trusted_and_read_ones_are_not() {
        for trusted in [
            "2026.1112.165752",
            "v2026.1112.165752",
            "2026.1112.165752.970e0298b",
            "2026.1103.155614.0",
        ] {
            assert!(resource_version_is_unambiguous(trusted), "{trusted}");
        }
        for ambiguous in [
            "2026.1201.130617.鏉傞奔", // the UTF-8 bytes of 杂鱼 after the rc read the file as GBK
            "2026.1201.130617.杂鱼", // correct text is just as ambiguous inside the resource
            "2026.1112.025657.のうち",
            "2026.1112.025657.970e0298b.杂鱼",
            "",
            "Unknown",
            "2026.1112.x5752",
            "2026.1112.165752.",
        ] {
            assert!(!resource_version_is_unambiguous(ambiguous), "{ambiguous}");
        }
    }

    #[test]
    fn an_uninstall_record_answers_only_for_its_own_directory() {
        let host = Path::new(r"C:\Program Files\Sunshine");
        assert!(is_same_directory(r"C:\Program Files\Sunshine\", host));
        assert!(is_same_directory(r"c:\program files\sunshine", host));
        assert!(is_same_directory("C:/Program Files/Sunshine/", host));
        assert!(!is_same_directory(r"C:\Program Files\Sunshine (2)\", host));
        assert!(!is_same_directory(r"D:\Portable\Sunshine", host));
    }

    #[test]
    fn an_uninstall_record_is_believed_only_while_the_exe_carries_the_same_stamp() {
        // the suffix of the resource may be misread; its date stamp is ASCII either way
        assert!(record_matches_exe("2026.1201.130617.杂鱼", Some("2026.1201.130617.鏉傞奔")));
        assert!(record_matches_exe("2026.1201.130617", Some("v2026.1201.130617")));
        // a host copied over the installed one by hand is newer than its record
        assert!(!record_matches_exe("2026.1201.130617.杂鱼", Some("2026.1201.152806.a509604c7.杂鱼")));
        // a resource that is no version cannot confirm the record
        assert!(!record_matches_exe("2026.1201.130617.杂鱼", Some("Sunshine")));
        // a host without a version resource: the directory match stands
        assert!(record_matches_exe("2026.1201.130617.杂鱼", None));
    }

    #[test]
    fn a_record_or_resource_without_a_date_version_confirms_nothing() {
        assert!(!record_matches_exe("2026.12", Some("Sunshine")));
        assert!(!record_matches_exe("2026.12", Some("2026.12")));
        assert!(!record_matches_exe("Sunshine", Some("2026.1201.130617.杂鱼")));
    }
}

#[cfg(test)]
mod host_spawn_error_tests {
    use super::*;

    #[test]
    fn an_elevation_refusal_names_the_compatibility_layer_and_other_errors_pass_through() {
        let refused = describe_host_spawn_error(&std::io::Error::from_raw_os_error(740));
        assert!(refused.contains("740"), "{refused}");
        assert!(refused.starts_with("host_elevation_required: "), "{refused}");
        assert!(refused.contains("以管理员身份运行"), "{refused}");

        let other = std::io::Error::from_raw_os_error(2);
        assert_eq!(
            describe_host_spawn_error(&other),
            other.to_string(),
            "an unrelated spawn error keeps its OS text"
        );
    }
}
