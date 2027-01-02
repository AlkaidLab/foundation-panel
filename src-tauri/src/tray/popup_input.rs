//! The tray icon's input and the menus it opens in the Panel's menu window.
//!
//! The icon used to carry Tauri's native menu (menu.rs) and opened the main window on a click. Now what each gesture does is the person's choice (tray_prefs.rs, set in 个性化): the RIGHT click opens
//! one of three Material menus (foundation-ui MTrayMenu: V1 compact list, V2 status card + list, V3 quick panel) in the borderless menu window beside the icon (ctx_popup.rs `open_tray`, placed by
//! menu_place.rs against the side of the screen the taskbar is on); the LEFT click and the double click each open the main window, one of the menus, or nothing.
//!
//! Every item of those menus is one of the ids of the native menu, and a chosen item runs through the same handler (`handle_tray_menu_event`): nothing about what an item does changed.
//!
//! The native menu stays as the fallback: it is the icon's menu until the menu window has loaded, again when the person asks for it ("force native"), and again when the window fails twice in a
//! row. A menu that is attached to the icon makes Windows show it on a right click by itself, so while the popup is in use the icon has no menu at all.

use super::display_sliders::{self, Facts, Kind};
use super::*;
use crate::ctx_popup::{self, TrayTarget};
use crate::menu_place::Rect as PhysRect;
use crate::dpi_scale_core::ScaleRange;
use crate::tray_prefs::{self, Action, ClickGate, Decision, Gesture, Variant};
use serde_json::{Value, json};
use super::read_order::{self, Basis, Coalescer, Latest, Outbox};
use std::sync::atomic::{AtomicBool, AtomicU32};
use tauri::menu::Menu;

static GATE: Mutex<Option<ClickGate>> = Mutex::new(None);
/// Opens of the menu window that failed in a row; two switch the icon back to the native menu until the person changes the setting.
static FAILURES: AtomicU32 = AtomicU32::new(0);
const FAILURES_BEFORE_NATIVE: u32 = 2;
/// How long a menu asked for while the window starts waits for its page (a cold WebView2 of a tray-only start).
const WINDOW_WAIT: Duration = Duration::from_millis(12_000);

/// Every item id of the native menu (menu.rs) except the containers: what the three menus can send back, and all that `tray_popup_act` accepts.
pub(super) const ITEM_IDS: [&str; 47] = [
    "tray_status", "recover_service", "tray_notification_action", "open_main_panel", "connect_device", "download_client", "open_desktop", "auto_start", "open_sunshine", "vdd_settings", "vdd_create",
    "vdd_close", "vdd_toggle_keep_enabled", "vdd_toggle_headless_create", "reset_display", "show_toolbar", "host_performance", "rtss_control", "web_stream", "log_console", "debug_page", "lang_zh",
    "lang_en", "lang_ja", "prevent_sleep", "restart_user_mode", "import_config", "export_config", "reset_config", "clear_cache", "check_update", "about", "feedback", "star_project", "visit_project_sunshine",
    "visit_project_moonlight", "visit_site", "visit_bilibili", "star_github", "sponsor_qiin", "sponsor_yundi339", "sponsor_skyhua", "sponsor_wechat", "sponsor_github", "restart", "shutdown", "exit_panel",
];

/// Whether the icon carries the native menu now: the person asked for it, the menu window failed twice in a row, or WebView2 would not make the window at all (it is switched off, or every attempt of
/// `ctx_popup::schedule_create_after` failed: the last resort of a machine whose WebView2 is broken). The tray menu is the Material menu in every memory tier and at every pressure: the window stays
/// up, and a click while it is still being made waits for it (`open_menu`) instead of taking the native menu.
pub(super) fn use_native_menu() -> bool {
    wants_native(tray_prefs::current().force_native, FAILURES.load(Ordering::SeqCst), ctx_popup::health())
}

/// The decision behind `use_native_menu`, apart from the state it reads.
pub(super) fn wants_native(force_native: bool, failures: u32, health: ctx_popup::Health) -> bool {
    force_native || failures >= FAILURES_BEFORE_NATIVE || matches!(health, ctx_popup::Health::Disabled | ctx_popup::Health::Failed)
}

/// Whether the icon carries the native menu right now (set where the menu is attached or taken away): while it does, Windows shows that menu on a right click by itself.
static NATIVE_ATTACHED: AtomicBool = AtomicBool::new(false);

pub(super) fn note_native_attached(attached: bool) {
    NATIVE_ATTACHED.store(attached, Ordering::SeqCst);
}

/// What a right click on the icon comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RightClick {
    /// the menu window opens
    Window,
    /// the icon carries the native menu: the system shows it, nothing is done here (two menus on one click is the worst outcome)
    System,
    /// the native menu is wanted but not attached yet (it is being put on): nothing shows for this click
    Nothing,
}

pub(super) fn right_click_plan(wants_native: bool, attached: bool) -> RightClick {
    match (attached, wants_native) {
        (true, _) => RightClick::System,
        (false, false) => RightClick::Window,
        (false, true) => RightClick::Nothing,
    }
}

/// Gives the icon the native menu or takes it away, as `use_native_menu` says.
pub(super) fn apply_menu_mode<R: Runtime>(app: &AppHandle<R>) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else { return };
    if use_native_menu() {
        match build_tray_menu(app) {
            Ok(menu) => {
                match tray.set_menu(Some(menu)) {
                    Ok(()) => note_native_attached(true),
                    Err(e) => error!("tray: the native menu could not be attached: {}", e),
                }
                refresh_native_sliders_if_native(app);
            }
            Err(e) => error!("tray: the native menu could not be built: {}", e),
        }
    } else {
        match tray.set_menu(None::<Menu<R>>) {
            Ok(()) => note_native_attached(false),
            Err(e) => error!("tray: the native menu could not be removed: {}", e),
        }
    }
}

/// The person saved the settings: the popup gets another chance.
pub(super) fn reset_failures() {
    FAILURES.store(0, Ordering::SeqCst);
}

fn physical_rect(rect: &tauri::Rect) -> PhysRect {
    let p = rect.position.to_physical::<f64>(1.0);
    let s = rect.size.to_physical::<f64>(1.0);
    PhysRect::new(p.x.round() as i32, p.y.round() as i32, (s.width.round() as i32).max(1), (s.height.round() as i32).max(1))
}

fn gate<T>(f: impl FnOnce(&mut ClickGate) -> T) -> T {
    let mut guard = GATE.lock().unwrap_or_else(|p| p.into_inner());
    f(guard.get_or_insert_with(ClickGate::default))
}

/// An event of the tray icon (called by the icon's callback on the main thread).
pub(super) fn on_icon_event(event: TrayIconEvent) {
    // first of all, while the click message is still the one being dispatched: what was it, a finger, a pen or a mouse (input_source.rs)
    input_source::note_icon_event();
    let Some(app) = ctx_popup::app() else { return };
    let prefs = tray_prefs::current();
    match event {
        TrayIconEvent::Click { button: MouseButton::Left, button_state: tauri::tray::MouseButtonState::Down, .. } => {
            gate(|g| g.left_down());
            if matches!(prefs.action(Gesture::Click), Action::Panel) || matches!(prefs.action(Gesture::Double), Action::Panel) {
                crate::mem_adaptive::prewarm_main(&app, "tray press");
            }
        },
        TrayIconEvent::Click { button: MouseButton::Left, button_state: tauri::tray::MouseButtonState::Up, rect, .. } => {
            let decision = gate(|g| g.left_up(&prefs, tray_prefs::double_click_wait()));
            run(&app, decision, physical_rect(&rect));
        }
        TrayIconEvent::DoubleClick { button: MouseButton::Left, rect, .. } => {
            let decision = gate(|g| g.double_click(&prefs));
            run(&app, decision, physical_rect(&rect));
        }
        // the pointer is on the icon (the events repeat while it moves): a main window that was let go for memory is made again now, hidden, so that the click that follows finds it
        TrayIconEvent::Enter { .. } | TrayIconEvent::Move { .. } => {
            crate::mem_adaptive::prewarm_main(&app, "tray hover");
            warm_if_stale(&app);
        }
        TrayIconEvent::Click { button: MouseButton::Right, button_state: tauri::tray::MouseButtonState::Up, rect, .. } => {
            crate::mem_adaptive::note_click();
            // with the native menu on the icon, the system shows it by itself on this very event
            match right_click_plan(use_native_menu(), NATIVE_ATTACHED.load(Ordering::SeqCst)) {
                RightClick::Window => perform(&app, prefs.action(Gesture::Right), physical_rect(&rect), true),
                RightClick::System => {}
                RightClick::Nothing => debug!("tray: right click while the native menu is being attached: nothing shown"),
            }
        }
        _ => {}
    }
}

fn run(app: &AppHandle, decision: Decision, icon: PhysRect) {
    match decision {
        Decision::Now(action) => perform(app, action, icon, false),
        Decision::After(wait, ticket, action) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(wait).await;
                if gate(|g| g.fire(ticket)) {
                    perform(&app, action, icon, false);
                }
            });
        }
        Decision::Ignore => {}
    }
}

fn perform(app: &AppHandle, action: Action, icon: PhysRect, from_right: bool) {
    match action {
        Action::None => {}
        Action::Panel => open_main_panel_from_tray(app, "click"),
        Action::Menu(variant) => {
            if use_native_menu() {
                // the native menu cannot be opened by a left click: the main window opens, as the icon always did
                if !from_right {
                    open_main_panel_from_tray(app, "click (native menu)");
                }
                return;
            }
            open_menu(app, variant, icon);
        }
    }
}

fn open_menu(app: &AppHandle, variant: Variant, icon: PhysRect) {
    // the press that closed the menu on screen is released on the icon now: that is the person closing the menu, not opening it again
    if tray_prefs::just_closed_by_icon_press() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // the window is still being made (a tray-only start, or it was lost and is made again): the menu waits for it; the native menu takes the icon only when the window cannot show
        if ctx_popup::health() == ctx_popup::Health::Starting && !ctx_popup::wait_loaded(WINDOW_WAIT).await {
            warn!("tray: the menu window did not load in {} ms: the native menu takes the icon until it does", WINDOW_WAIT.as_millis());
            ctx_popup::mark_failed();
        }
        if ctx_popup::health() != ctx_popup::Health::Ready {
            // WebView2 would not make the window yet: the click is answered by the native menu, and the window is tried again now
            if ctx_popup::health() == ctx_popup::Health::Failed {
                ctx_popup::schedule_create_after(&app, Duration::ZERO);
            }
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || apply_menu_mode(&handle));
            return;
        }
        // the menu opens from what is known now and what was read at the last look (`state_now`): nothing before the window waits for the host, the displays, the controller or the registry. The fresh
        // answer is read at the same time and goes to the menu that is on screen when it is there (`refresh_in_background`), in place.
        let read_before = slow_generation();
        let state = state_now(&app);
        info!("[traylat] menu asked for; press source {:?}, density preference {}", input_source::last_source(), tray_prefs::current().density);
        refresh_in_background(&app);
        match ctx_popup::open_tray(app.clone(), variant, state, TrayTarget { icon }).await {
            Ok(true) => {
                FAILURES.store(0, Ordering::SeqCst);
                // the answer came between the state of the menu and the menu being registered: the push of the reader found no menu then
                if slow_generation() != read_before {
                    push_now_if_open(&app);
                }
            }
            // closed or replaced before it was drawn (a second click, the focus went elsewhere): the person did it, nothing failed
            Ok(false) => {}
            Err(e) => {
                let failures = FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
                warn!("tray: the {} menu could not be shown ({} in a row): {}", variant.as_str(), failures, e);
                if failures >= FAILURES_BEFORE_NATIVE {
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || apply_menu_mode(&handle));
                }
            }
        }
    });
}

/// The host state changed (called on every new tray state): an open menu gets what is known at once and the fresh reading when it is there; with no menu open the reading is only kept for the next one.
pub(super) fn push_state_if_open() {
    let Some(app) = ctx_popup::app() else { return };
    push_now_if_open(&app);
    refresh_in_background(&app);
}

/// Sends the state of now (in-memory facts and the last reading) to the menu that is on screen, if any. Never waits for anything.
fn push_now_if_open(app: &AppHandle) {
    if ctx_popup::tray_menu_open() {
        // numbered before it is composed, and it says which reading it is made from: a state made from an older reading is dropped when a newer one went out first (`Outbox`)
        let ticket = OUTBOX.begin();
        let (state, reading) = state_of_kept_reading(app);
        deliver_state(app, ticket, reading, state);
    }
}

/// Sends a state composed after `ticket` began and made from the reading `reading`, in order (`Outbox`). While a slider is being written nothing is sent: what is kept is what the write replaces, and the
/// state after the write follows. The check and the send are done under one hold of `SLOW`: a write that began before is seen, and one that begins now (`WriteHold::new` takes `SLOW` first) waits until the
/// state is sent, so a state is never sent after a write has begun. Nothing in the send takes `SLOW` or waits for anything (it queues an event for the page), and the lock order is always `OUTBOX`, `SLOW`, the
/// menu's own state.
fn deliver_state(app: &AppHandle, ticket: u64, reading: u64, state: Value) -> bool {
    OUTBOX.deliver(ticket, reading, || {
        let slow = SLOW.lock().unwrap_or_else(|p| p.into_inner());
        if slow.writing() {
            return false;
        }
        ctx_popup::update_tray_state(app, state);
        drop(slow);
        true
    })
}

/// The pointer is on the icon: a reading older than this is made again now, so the click that follows finds a fresh one (a touch has no hover: its menu opens from the last reading and is corrected in place).
pub(super) fn warm_if_stale(app: &AppHandle) {
    let stale = SLOW.lock().unwrap_or_else(|p| p.into_inner()).age().is_none_or(|age| age > WARM_AFTER);
    if stale {
        refresh_in_background(app);
    }
}
const WARM_AFTER: Duration = Duration::from_secs(4);

// ---- the state a menu is drawn from ---------------------------------------------------------------------------------------------------------------------------------------------------------

const LIVE_TIMEOUT: Duration = Duration::from_millis(450);

fn host_word(status: &str) -> &'static str {
    match status {
        "streaming" => "streaming",
        "paused" => "paused",
        "pairing" => "pairing",
        _ => "idle",
    }
}

/// "1440p@120" for a mode of 2560x1440 at 120 (short: it is the sub-label of a tile).
pub(super) fn short_mode(height: u32, fps: u32) -> String {
    let label = if height >= 2160 { "4K".to_string() } else { format!("{height}p") };
    if fps > 0 { format!("{label}@{fps}") } else { label }
}

/// The streams as the menu draws them: client, app, bitrate in Mbps (null when unknown), frame rate.
pub(super) fn session_rows(sessions: &[sunshine::SessionInfo]) -> Vec<Value> {
    sessions
        .iter()
        .map(|x| {
            json!({
                "name": x.client_name,
                "app": if x.app_name.trim().is_empty() { Value::Null } else { Value::String(x.app_name.clone()) },
                "bitrate": if x.bitrate > 0 { json!(f64::from(x.bitrate) / 1000.0) } else { Value::Null },
                "fps": x.fps,
            })
        })
        .collect()
}

/// The labels of the native menu in the person's language, by id (the menus show the same words).
pub(super) fn labels(s: &TrayStrings, exit_label: &str) -> Value {
    let mut m = serde_json::Map::new();
    let mut put = |id: &str, text: &str| {
        m.insert(id.to_string(), Value::String(text.to_string()));
    };
    put("recover_service", s.recover_service);
    put("tray_notification_action", s.notification);
    put("open_main_panel", s.open_main_panel);
    put("connect_device", s.connect_device);
    put("download_client", s.download_client);
    put("open_desktop", s.open_desktop);
    #[cfg(target_os = "windows")]
    put("auto_start", s.auto_start);
    put("open_sunshine", s.open_sunshine);
    put("vdd_settings", s.vdd_settings);
    put("vdd_create", s.vdd_create);
    put("vdd_close", s.vdd_close);
    put("vdd_toggle_keep_enabled", s.vdd_keep);
    put("vdd_toggle_headless_create", s.vdd_headless);
    put("reset_display", s.reset_display);
    put("show_toolbar", s.show_toolbar);
    put("host_performance", s.host_performance);
    put("rtss_control", s.rtss_control);
    #[cfg(any(debug_assertions, feature = "beta"))]
    put("web_stream", s.web_stream);
    put("log_console", s.log_console);
    #[cfg(debug_assertions)]
    put("debug_page", s.debug_page);
    put("lang_zh", "中文");
    put("lang_en", "English");
    put("lang_ja", "日本語");
    put("prevent_sleep", s.prevent_sleep);
    put("restart_user_mode", s.restart_user_mode);
    put("import_config", s.import_config);
    put("export_config", s.export_config);
    put("reset_config", s.reset_config);
    put("clear_cache", s.clear_cache);
    put("end_stream", s.end_stream);
    put("check_update", s.check_update);
    put("about", s.about);
    put("feedback", s.feedback);
    put("star_project", s.star_project);
    put("visit_project_sunshine", s.visit_project_sunshine);
    put("visit_project_moonlight", s.visit_project_moonlight);
    put("visit_site", s.visit_site);
    put("visit_bilibili", s.visit_bilibili);
    put("star_github", s.star_github);
    put("sponsor_qiin", "qiin2333");
    put("sponsor_yundi339", "Yundi339");
    put("sponsor_skyhua", "skyhua0224");
    put("sponsor_wechat", "微信赞赏 / WeChat");
    put("sponsor_github", "GitHub Sponsors");
    put("restart", s.restart);
    put("shutdown", exit_label);
    Value::Object(m)
}

/// What the menu shows and takes a while to find out: the streams (a call to the host), the controller (a probe), the displays (Win32 listings of every mode), the start-up item (the service manager) and
/// whether RTSS is installed (a walk through the registry). The last reading is kept: a menu opens from it at once and is corrected in place when the fresh one is there.
#[derive(Clone)]
struct Slow {
    live: Option<Vec<sunshine::SessionInfo>>,
    ds5: bool,
    sliders: Value,
    auto_start: bool,
    rtss: bool,
    /// the facts the display sliders' target was chosen under, and the display it came to (GDI device name): a menu that is drawn under other facts does not offer the controls of a display that is no
    /// longer the target
    basis: Basis,
    target_device: Option<String>,
}

impl Default for Slow {
    fn default() -> Self {
        Slow { live: None, ds5: false, sliders: Value::Null, auto_start: false, rtss: false, basis: Basis::default(), target_device: None }
    }
}

/// The last reading and when it was made. The readings are numbered when they BEGIN: one that began before the last slider write finished, or before the reading that is kept, is never kept (read_order.rs).
static SLOW: Mutex<Latest<Slow>> = Mutex::new(Latest::new());
/// One reader in the background at a time; a request that comes while it runs makes it read once more (what changed meanwhile is read too), and a request never waits on a reader that has ended.
static READER: Coalescer = Coalescer::new();
/// The order the states go to the menu in: one composed from an older reading never follows one composed from a newer one.
static OUTBOX: Outbox = Outbox::new();
/// The display the sliders of the menu on screen were drawn for (GDI device name), as of the last state sent to it: a slider write is for this display or for none.
static SHOWN_TARGET: Mutex<Option<String>> = Mutex::new(None);

fn slow_generation() -> u64 {
    SLOW.lock().unwrap_or_else(|p| p.into_inner()).generation()
}

/// A session holds the display and its resources while it streams and while it is paused: both count as one that is on.
fn session_on(status: &str) -> bool {
    matches!(host_word(status), "streaming" | "paused")
}

/// The reading, made now: every slow fact of the state, read side by side.
async fn read_slow() -> Slow {
    let started = std::time::Instant::now();
    let (tray_state, connection, _) = TRAY_RUNTIME_STATE.lock().unwrap_or_else(|p| p.into_inner()).menu_snapshot();
    let connected = connection == CoreConnectionState::Connected;
    let (live, ds5) = if connected {
        let sessions = tokio::time::timeout(LIVE_TIMEOUT, sunshine::get_active_sessions());
        let pad = tokio::time::timeout(LIVE_TIMEOUT, crate::dualsense::dualsense_get_status());
        let (sessions, pad) = tokio::join!(sessions, pad);
        (
            sessions.ok().and_then(Result::ok),
            pad.ok().and_then(Result::ok).is_some_and(|status| status.state == "active"),
        )
    } else {
        (None, false)
    };
    let live_ms = started.elapsed().as_millis();
    let vdd_active = tray_state.as_ref().is_some_and(|state| state.vdd.active);
    let stream = match live.as_ref().and_then(|rows| rows.first()) {
        Some(x) => Some((x.width, x.height, x.fps)),
        // the live list did not come: a stream is still on, its display is the one in use (the primary one when none matches)
        None if connected && tray_state.as_ref().is_some_and(|state| session_on(&state.status)) => Some((0, 0, 0)),
        None => None,
    };
    let basis = Basis { vdd_active, session: connected && tray_state.as_ref().is_some_and(|state| session_on(&state.status)) };
    // the session the bitrate slider acts on: the one the host is streaming now (a reported 0 leaves its rate unknown)
    let current_bitrate = live.as_ref().and_then(|rows| rows.iter().find(|row| row.state == "RUNNING")).map(|row| (row.bitrate as u64, row.bitrate > 0));
    let (sliders, auto_start, rtss) = tokio::join!(
        slider_state(connected, vdd_active, stream, current_bitrate),
        tokio::task::spawn_blocking(start_up_item_enabled),
        tokio::task::spawn_blocking(crate::rtss::is_rtss_installed),
    );
    let (sliders, target_device) = sliders;
    let slow = Slow { live, ds5, sliders, auto_start: auto_start.unwrap_or(false), rtss: rtss.unwrap_or(false), basis, target_device };
    debug!("[traylat] state read in {} ms (streams and controller {} ms, then displays, start-up and RTSS {} ms)", started.elapsed().as_millis(), live_ms, started.elapsed().as_millis() - live_ms);
    slow
}

fn start_up_item_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        desktop_settings::is_combined_auto_start_enabled()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Keeps a reading that began as `ticket` unless a later one is kept already or a slider was written since it began; false when it was not kept (its facts must not be shown).
fn keep(ticket: u64, slow: Slow) -> bool {
    SLOW.lock().unwrap_or_else(|p| p.into_inner()).offer(ticket, slow)
}

fn begin_reading() -> u64 {
    SLOW.lock().unwrap_or_else(|p| p.into_inner()).begin()
}

/// Reads the slow facts without anyone waiting for them, keeps them, and sends them to the menu that is on screen. One reader at a time (`READER`): a request that comes meanwhile is read after the
/// round that runs, and one that comes when the reader has ended starts a new reader.
pub(super) fn refresh_in_background(app: &AppHandle) {
    if !READER.request() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let ticket = begin_reading();
            let slow = read_slow().await;
            if keep(ticket, slow) {
                push_now_if_open(&app);
            }
            if !READER.round_done() {
                break;
            }
        }
    });
}

/// The state for a menu NOW, with nothing awaited: what the native menu knows (in memory) and the last reading of the slow facts. The streams of an old reading are not trusted when the core says nothing streams.
pub(super) fn state_now(app: &AppHandle) -> Value {
    state_of_kept_reading(app).0
}

/// `state_now` and the number of the reading it is made from (0: none is kept yet), taken under one lock.
fn state_of_kept_reading(app: &AppHandle) -> (Value, u64) {
    let (slow, reading) = SLOW.lock().unwrap_or_else(|p| p.into_inner()).snapshot();
    (compose_state(app, &slow.unwrap_or_default(), false), reading)
}

/// A slider write is under way (from before the value is written until the system has settled): no reading is kept and no state is sent, because everything that began or was kept meanwhile may hold the
/// value the write replaces. Dropping it ends the write; readings that begin after that are the ones that count.
struct WriteHold;

impl WriteHold {
    fn new() -> Self {
        SLOW.lock().unwrap_or_else(|p| p.into_inner()).hold();
        WriteHold
    }
}

impl Drop for WriteHold {
    fn drop(&mut self) {
        SLOW.lock().unwrap_or_else(|p| p.into_inner()).release();
    }
}

/// Reads the state afresh after a slider was set (what the display has now) and sends it. The reading is numbered like every other: when a later one is kept already, that one is the state. The state
/// is numbered after the reading is kept, so a state that another path began composing from the older reading cannot take its place.
async fn push_fresh_state(app: &AppHandle) {
    let reading = begin_reading();
    let slow = read_slow().await;
    let kept = keep(reading, slow.clone());
    let ticket = OUTBOX.begin();
    // the state says which reading it is made from: a newer reading that was kept and sent in the gap between `keep` and the number above is not overtaken by this one
    let (state, made_from) = if kept { (compose_state(app, &slow, true), reading) } else { state_of_kept_reading(app) };
    deliver_state(app, ticket, made_from, state);
}

/// The streams of a reading, when they can be shown: the core is connected, and the reading is fresh or the core says a session is on, streaming or paused (an old reading says "streaming" long after the stream ended).
fn usable_live<T>(live: Option<&Vec<T>>, connected: bool, fresh: bool, session: bool) -> Option<&Vec<T>> {
    live.filter(|_| connected && (fresh || session))
}

/// The state of the host for a menu: what the native menu knows (menu.rs) and what it does not show (streams, display mode, update, DS5). `fresh`: `slow` was read just now; otherwise it is the last reading.
fn compose_state(app: &AppHandle, slow: &Slow, fresh: bool) -> Value {
    let s = get_tray_strings();
    let locale = get_current_locale();
    let (tray_state, connection, _) = TRAY_RUNTIME_STATE.lock().unwrap_or_else(|p| p.into_inner()).menu_snapshot();
    let connected = connection == CoreConnectionState::Connected;
    // an old reading says "streaming" long after the stream ended: the core's own state, which is current, decides whether it is used. A paused session still holds its stream's display and its readings.
    let session = tray_state.as_ref().is_some_and(|state| session_on(&state.status));
    let live = usable_live(slow.live.as_ref(), connected, fresh, session);
    let ds5 = connected && slow.ds5;
    let streams: Vec<Value> = match (live, &tray_state) {
        (Some(rows), _) => session_rows(rows),
        // the live list is not there (it did not come in time, or the reading is old): the names the core's own tray state has
        (None, Some(state)) if connected => state
            .sessions
            .iter()
            .map(|x| json!({ "name": x.client_name, "app": if state.app_name.trim().is_empty() { Value::Null } else { Value::String(state.app_name.clone()) }, "bitrate": Value::Null, "fps": 0 }))
            .collect(),
        _ => Vec::new(),
    };
    let first = live.and_then(|rows| rows.first());
    let vdd_active = tray_state.as_ref().is_some_and(|state| state.vdd.active);
    let (vdd_mode, vdd_short) = match first {
        Some(x) if vdd_active && x.width > 0 && x.height > 0 => (format!("{}×{}@{}", x.width, x.height, x.fps), short_mode(x.height, x.fps)),
        _ => (String::new(), String::new()),
    };
    let notification = tray_state.as_ref().filter(|state| state.notification.active).map(|state| menu::tray_notification_label(s, state));
    let update_version = update::last_seen_update();
    #[cfg(target_os = "windows")]
    let user_mode = *SUNSHINE_USER_MODE_STATE.lock().unwrap_or_else(|p| p.into_inner());
    #[cfg(not(target_os = "windows"))]
    let user_mode = false;
    let auto_start = slow.auto_start;
    // a reading made under other facts than the core's now (a stream ended, the virtual display went) chose a target that may not be the display a slider would change now: the controls of a display are
    // not offered until a reading made under the facts now is there (it is read at every change of the core's state and arrives at once)
    let sliders = if fresh || slow.basis == (Basis { vdd_active, session: connected && session }) { slow.sliders.clone() } else { without_display_controls(&slow.sliders) };
    *SHOWN_TARGET.lock().unwrap_or_else(|p| p.into_inner()) = if sliders.get("target").is_some_and(|t| !t.is_null()) { slow.target_device.clone() } else { None };

    let prefs = tray_prefs::current();
    let (exit_id, exit_label) = menu::exit_menu_item(s, connection);
    json!({
        "locale": locale,
        "connection": match connection { CoreConnectionState::Connected => "connected", CoreConnectionState::Connecting => "connecting", CoreConnectionState::Disconnected => "disconnected" },
        "host": tray_state.as_ref().map(|state| host_word(&state.status)).unwrap_or("idle"),
        "rtss": slow.rtss,
        "dev": cfg!(any(debug_assertions, feature = "beta")),
        "sessions": streams,
        "vdd": {
            "active": vdd_active,
            "cooldown": tray_state.as_ref().is_some_and(|state| state.vdd.cooldown),
            "mode": vdd_mode,
            "short": vdd_short,
        },
        "toggles": {
            "auto_start": auto_start,
            "prevent_sleep": *PREVENT_SLEEP_STATE.lock().unwrap_or_else(|p| p.into_inner()),
            "vdd_toggle_keep_enabled": tray_state.as_ref().is_some_and(|state| state.vdd.keep_enabled),
            "vdd_toggle_headless_create": tray_state.as_ref().is_some_and(|state| state.vdd.headless_create_enabled),
            "restart_user_mode": user_mode,
            "show_toolbar": app.get_webview_window("toolbar").is_some(),
        },
        "update": update_version.map(|version| json!({ "version": version })),
        "ds5": ds5,
        "notification": notification,
        "sliders": sliders,
        // what the press that opened the menu was, and the person's density choice: the page opens in touch density for a finger (input_source.rs; foundation-ui MTrayMenu)
        "touch": input_source::facts().to_json(),
        "density": prefs.density,
        // the tiles and sliders the person chose for the quick panel (null = the default of the menu)
        "layout": { "tiles": prefs.tiles, "sliders": prefs.sliders },
        "exit_action": exit_id,
        "labels": labels(s, exit_label),
        "canEndStream": tray_state.as_ref().and_then(|state| state.can_end_stream),
    })
}

// ---- the sliders (display_sliders.rs) -----------------------------------------------------------------------------------------------------------------------------------------------------

const VIRTUAL_OUTPUT: &str = "ZakoHDR";
const DISPLAY_TIMEOUT: Duration = Duration::from_millis(1500);

fn config_text(config: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    config.get(key).and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())))
}

/// The displays listed a moment ago: the state is rebuilt on every change of the host's state and listing every mode of every display is not free. A slider that was set lists afresh.
static OUTPUT_CACHE: Mutex<Option<(std::time::Instant, Vec<display_sliders::Output>)>> = Mutex::new(None);
const OUTPUT_CACHE_FOR: Duration = Duration::from_millis(1500);

/// The displays of the machine now (Win32, off the async threads) and what decides which of them the sliders change.
async fn displays_and_facts(vdd_active: bool, stream: Option<(u32, u32, u32)>, fresh: bool) -> (Vec<display_sliders::Output>, Facts, serde_json::Map<String, Value>) {
    let cached = if fresh { None } else { OUTPUT_CACHE.lock().unwrap_or_else(|p| p.into_inner()).as_ref().filter(|(at, _)| at.elapsed() < OUTPUT_CACHE_FOR).map(|(_, list)| list.clone()) };
    let outputs = match cached {
        Some(list) => list,
        None => {
            let list: Vec<display_sliders::Output> = tokio::time::timeout(DISPLAY_TIMEOUT, tokio::task::spawn_blocking(display_sliders::outputs)).await.ok().and_then(Result::ok).unwrap_or_default();
            *OUTPUT_CACHE.lock().unwrap_or_else(|p| p.into_inner()) = Some((std::time::Instant::now(), list.clone()));
            list
        }
    };
    let config = crate::vdd::read_full_sunshine_config().await.unwrap_or_default();
    let output_is_virtual = config_text(&config, "output_name").as_deref() == Some(VIRTUAL_OUTPUT);
    (outputs, Facts { virtual_active: vdd_active, output_is_virtual, stream }, config)
}

/// `state.sliders`: the target display and what it can do now, the scale, and the current stream bitrate.
async fn slider_state(connected: bool, vdd_active: bool, stream: Option<(u32, u32, u32)>, current_bitrate: Option<(u64, bool)>) -> (Value, Option<String>) {
    let (outputs, facts, _) = displays_and_facts(vdd_active, stream, false).await;
    let target = display_sliders::choose(&outputs, &facts);
    // the scale is a property of the display the sliders point at (the stream's, else the virtual display, else the primary one), and what Windows lets that display take is read now: it changes with the
    // display and its resolution
    let device = target.and_then(|(i, _)| outputs.get(i)).map(|o| o.device.clone());
    let dpi = match crate::dpi_scale::read_range(device.clone()).await {
        Ok(range) => Some(range),
        Err(error) => {
            warn!("tray: the scale range of the target display could not be read: {}", error);
            None
        }
    };
    let bitrate = connected.then(|| current_bitrate.map_or_else(|| json!({ "kbps": 0, "enabled": false }), |(kbps, enabled)| json!({ "kbps": kbps, "enabled": enabled, "unknown": !enabled })));
    (display_sliders::sliders_json(&outputs, target, dpi.as_ref(), bitrate), device)
}

/// `sliders` without the controls of a display (its name and mode, the resolution, the refresh rate, the scale): what is left is the current stream bitrate, which no display owns.
fn without_display_controls(sliders: &Value) -> Value {
    let mut sliders = sliders.clone();
    if let Some(map) = sliders.as_object_mut() {
        for key in ["target", "resolution", "refresh", "dpi"] {
            if map.contains_key(key) {
                map.insert(key.to_string(), Value::Null);
            }
        }
    }
    sliders
}

/// The facts of the moment a slider is released (the menu's state may be a second old).
async fn live_facts() -> (bool, Option<(u32, u32, u32)>) {
    let (tray_state, connection, _) = TRAY_RUNTIME_STATE.lock().unwrap_or_else(|p| p.into_inner()).menu_snapshot();
    let connected = connection == CoreConnectionState::Connected;
    let vdd_active = tray_state.as_ref().is_some_and(|state| state.vdd.active);
    let sessions = if connected { tokio::time::timeout(LIVE_TIMEOUT, sunshine::get_active_sessions()).await.ok().and_then(Result::ok) } else { None };
    let stream = match sessions.as_ref().and_then(|rows| rows.first()) {
        Some(x) => Some((x.width, x.height, x.fps)),
        None if connected && tray_state.as_ref().is_some_and(|state| session_on(&state.status)) => Some((0, 0, 0)),
        None => None,
    };
    (vdd_active, stream)
}

/// The display whose scale the sliders and the Panel's pages change: the target of the mode sliders (the stream's display, else the virtual display, else the primary one). None when Windows lists no
/// display at all; the primary display is then the one.
pub(super) async fn scale_display() -> Option<String> {
    let (vdd_active, stream) = live_facts().await;
    let (outputs, facts, _) = displays_and_facts(vdd_active, stream, false).await;
    display_sliders::choose(&outputs, &facts).and_then(|(i, _)| outputs.get(i)).map(|o| o.device.clone())
}

/// Sets a mode of the target display: the new resolution (keeping the rate where the display has it) or the new refresh rate.
async fn change_mode(want_size: Option<(u32, u32)>, want_hz: Option<u32>, only_display: Option<String>) -> Result<(), String> {
    let (vdd_active, stream) = live_facts().await;
    let (_, facts, _) = displays_and_facts(vdd_active, stream, true).await;
    tokio::task::spawn_blocking(move || {
        let outputs = display_sliders::outputs();
        let (at, kind) = display_sliders::choose(&outputs, &facts).ok_or("没有可调整的显示器")?;
        let output = &outputs[at];
        // the display the menu shows (a write is never for another one: the stream that was on it may have ended)
        if let Some(shown) = only_display.as_deref() {
            read_order::same_target(Some(shown), Some(output.device.as_str())).map_err(|()| TARGET_CHANGED.to_string())?;
        }
        let mode = display_sliders::pick_mode(output, want_size, want_hz).ok_or("显示器没有这个模式")?;
        if mode == output.current {
            return Ok(());
        }
        let which = match kind {
            Kind::Stream => "stream display",
            Kind::Virtual => "virtual display",
            Kind::Desktop => "primary display",
        };
        info!("tray: {} {} -> {}x{}@{}", which, output.device, mode.width, mode.height, mode.hz);
        display_sliders::set_mode(&output.device, mode)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---- commands -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------

/// The page of the menu window chose an item: the window closes and the item runs through the native menu's handler.
pub(super) fn act(app: &AppHandle, token: u64, id: &str) {
    // The status header action exists only in the popup, outside the native menu.
    if !ITEM_IDS.contains(&id) && id != "end_stream" || id == "tray_status" {
        warn!("tray: the menu window sent an unknown item '{}'", id);
        ctx_popup::pick_tray(app, token);
        return;
    }
    if !ctx_popup::pick_tray(app, token) {
        return; // not the menu that is on screen (a late answer)
    }
    handle_tray_menu_event(app, id);
    // a toggle or a mode the item changed is in the reading the next menu opens from a moment later (the item runs on its own)
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        refresh_in_background(&app);
    });
}

/// Writes one slider's value to the machine (the display's mode, the scale, the current stream bitrate) and returns how long the system needs to show it, and a notice for the page (null; for the scale, what came of a
/// step the display does not allow without signing out: `{ requested, applied, clamped: true, max }`). The quick page and the native menu's stepped items both come here, so the two cannot disagree
/// about what a value means.
async fn write_slider(key: &str, value: &Value, shown: Option<Option<String>>) -> Result<(Duration, Value), String> {
    let mut notice = Value::Null;
    // `shown`: the writer is the menu's page, and the display it shows (None inside: it shows none); a write for a display control must land on that display and on no other
    if matches!(key, "resolution" | "refresh" | "dpi") {
        if let Some(shown) = shown.as_ref() {
            if shown.is_none() {
                return Err(TARGET_CHANGED.to_string());
            }
        }
    }
    let only = shown.flatten();
    let settle = match key {
        "resolution" => {
            let size = value.as_str().and_then(display_sliders::parse_resolution).ok_or("分辨率无效")?;
            change_mode(Some(size), None, only).await?;
            Duration::from_millis(700)
        }
        "refresh" => {
            let hz = value.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| (24..=1000).contains(n)).ok_or("刷新率无效")?;
            change_mode(None, Some(hz), only).await?;
            Duration::from_millis(700)
        }
        "dpi" => {
            let dpi = value.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| (100..=500).contains(n)).ok_or("缩放无效")?;
            // the display the sliders point at takes the nearest step it allows without signing out; a request beyond that is set to the highest step and the page is told (never refused silently)
            let device = scale_display().await;
            if let Some(shown) = only.as_deref() {
                read_order::same_target(Some(shown), device.as_deref()).map_err(|()| TARGET_CHANGED.to_string())?;
            }
            let (resolved, range) = crate::dpi_scale::set_scale(device, dpi).await?;
            if resolved.clamped {
                info!("tray: scale {}% is beyond what the display allows without signing out; {}% is set", resolved.requested, resolved.applied);
                notice = crate::dpi_scale_core::outcome_json(resolved, range.max());
            }
            // the call is synchronous: Windows has the new scale when it returns, its windows take it a moment later
            Duration::from_millis(500)
        }
        "bitrate" => {
            let kbps = value.as_u64().filter(|n| (500..=800_000).contains(n)).ok_or("码率无效")?;
            let sessions = tokio::time::timeout(LIVE_TIMEOUT, sunshine::get_active_sessions()).await.ok().and_then(Result::ok).unwrap_or_default();
            let session = sessions.into_iter().find(|row| row.state == "RUNNING").ok_or("当前没有正在串流的会话")?;
            sunshine::change_bitrate(session.client_name, kbps as u32).await?;
            Duration::from_millis(100)
        }
        other => return Err(format!("未知的滑块 {other}")),
    };
    Ok((settle, notice))
}

/// What a slider write that was meant for a display that is not the target any more answers (the page shows it; the state is read again at once).
const TARGET_CHANGED: &str = "显示器已变化，请重新操作";

/// A slider of the quick page was released (`tray_popup_set`): the menu stays open; the answer comes when the value is set, and the state the host ended up in is pushed first. The answer is the notice
/// of `write_slider` (null when there is nothing to say).
pub(super) async fn set(app: &AppHandle, key: &str, value: &Value) -> Result<Value, String> {
    if !ctx_popup::tray_menu_open() {
        return Err("菜单已经关闭".to_string());
    }
    let shown = SHOWN_TARGET.lock().unwrap_or_else(|p| p.into_inner()).clone();
    // from before the value is written until the system has shown it, a reading that ends is not kept and no state is sent: a reading that began before the write holds the value it replaces, one that
    // began during the settle time may still read it, and what a reading kept earlier says is the same
    let hold = WriteHold::new();
    let (settle, notice) = match write_slider(key, value, Some(shown)).await {
        Ok(done) => done,
        Err(e) => {
            // nothing was written (or not all of it): the menu gets the state of now, from a reading that begins now (the target may be another display than the one on screen)
            drop(hold);
            refresh_in_background(app);
            return Err(e);
        }
    };
    tokio::time::sleep(settle).await;
    *OUTPUT_CACHE.lock().unwrap_or_else(|p| p.into_inner()) = None; // what the display has now, not what it had
    drop(hold);
    push_fresh_state(app).await;
    Ok(notice)
}

// ---- the native menu's stepped sliders --------------------------------------------------------------------------------------------------------------------------------------------------------
//
// The native menu cannot draw a slider, so 当前码率 and 缩放 are two submenus of steps (the same two values the menus' sliders set, through `write_slider`). Which of them the menu has follows the same
// list as the sliders of the three menus (`layout.sliders`, default bitrate + dpi); the current session value is read a moment ago (the menu is built synchronously).

/// The steps of the native current-bitrate submenu, in Mbps. The 缩放 submenu has the steps the display allows now (`ScaleRange::options`, read with the ticks); `NATIVE_DPI_STEPS` is every step Windows
/// has, which is all an item id may name (`slider_dpi_N`).
pub(super) const NATIVE_BITRATE_MBPS: [u64; 6] = [5, 10, 20, 50, 100, 200];
pub(super) const NATIVE_DPI_STEPS: [u32; 12] = crate::dpi_scale_core::DPI_VALS;
const NATIVE_SLIDER_PREFIX: &str = "slider_";

/// (current session bitrate in kbps, what the target display allows for the scale) as the native menu last read them.
static NATIVE_SLIDERS: Mutex<(Option<u64>, Option<ScaleRange>)> = Mutex::new((None, None));

pub(super) fn native_slider_values() -> (Option<u64>, Option<ScaleRange>) {
    NATIVE_SLIDERS.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// The sliders the native menu has: the person's list (`layout.sliders`) else the default, only those that have a step list.
pub(super) fn native_slider_keys() -> Vec<String> {
    let list = tray_prefs::current().sliders.unwrap_or_else(|| vec!["bitrate".to_string(), "dpi".to_string()]);
    list.into_iter().filter(|k| k == "bitrate" || k == "dpi").collect()
}

/// `slider_bitrate_20` -> ("bitrate", 20000 kbps); `slider_dpi_150` -> ("dpi", 150); anything else None.
pub(super) fn parse_native_slider(id: &str) -> Option<(&'static str, u64)> {
    let rest = id.strip_prefix(NATIVE_SLIDER_PREFIX)?;
    if let Some(n) = rest.strip_prefix("bitrate_").and_then(|n| n.parse::<u64>().ok()).filter(|n| NATIVE_BITRATE_MBPS.contains(n)) {
        return Some(("bitrate", n * 1000));
    }
    rest.strip_prefix("dpi_").and_then(|n| n.parse::<u64>().ok()).filter(|n| NATIVE_DPI_STEPS.iter().any(|d| u64::from(*d) == *n)).map(|n| ("dpi", n))
}

/// Reads the cap and the scale (and the steps the display allows) for the ticks of the native menu, then rebuilds the menu when anything it shows changed.
pub(super) async fn refresh_native_sliders<R: Runtime + 'static>(app: AppHandle<R>) {
    let (_, connection, _) = TRAY_RUNTIME_STATE.lock().unwrap_or_else(|p| p.into_inner()).menu_snapshot();
    let connected = connection == CoreConnectionState::Connected;
    let keys = native_slider_keys();
    let bitrate = if connected && keys.iter().any(|k| k == "bitrate") {
        tokio::time::timeout(LIVE_TIMEOUT, sunshine::get_active_sessions()).await.ok()
            .and_then(Result::ok)
            .and_then(|rows| rows.into_iter().find(|row| row.state == "RUNNING"))
            .map(|row| row.bitrate as u64)
    } else { None };
    let dpi = if cfg!(target_os = "windows") && keys.iter().any(|k| k == "dpi") { crate::dpi_scale::read_range(scale_display().await).await.ok() } else { None };
    let changed = {
        let mut held = NATIVE_SLIDERS.lock().unwrap_or_else(|p| p.into_inner());
        let changed = *held != (bitrate, dpi.clone());
        *held = (bitrate, dpi);
        changed
    };
    if changed {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || rebuild_tray_menu(&handle));
    }
}

/// The native menu has stepped sliders: read them in the background when the menu is the native one (it is rebuilt when they are read).
pub(super) fn refresh_native_sliders_if_native<R: Runtime + 'static>(app: &AppHandle<R>) {
    if !use_native_menu() || native_slider_keys().is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(refresh_native_sliders(app));
}

/// A stepped item of the native menu was chosen: set the value, wait for the system to show it, read the ticks again. Returns whether `id` was one of them.
pub(super) fn native_slider_event<R: Runtime + 'static>(app: &AppHandle<R>, id: &str) -> bool {
    let Some((key, value)) = parse_native_slider(id) else { return false };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match write_slider(key, &json!(value), None).await {
            Ok((settle, _)) => {
                info!("tray: native menu set {} = {}", key, value);
                tokio::time::sleep(settle).await;
            }
            Err(e) => warn!("tray: native menu could not set {}: {}", key, e),
        }
        refresh_native_sliders(app).await;
    });
    true
}

/// The quick panel was edited in the menu (`tray_popup_layout`): the layout is stored and the menu gets the state with it.
pub(super) async fn set_layout(app: &AppHandle, tiles: Option<Vec<String>>, sliders: Option<Vec<String>>) -> Result<(), String> {
    if !ctx_popup::tray_menu_open() {
        return Err("菜单已经关闭".to_string());
    }
    tray_prefs::save_layout(tiles, sliders)?;
    push_now_if_open(app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTIONS: &str = include_str!("actions.rs");
    const MENU: &str = include_str!("menu.rs");

    #[test]
    fn the_native_menu_is_for_a_window_that_cannot_show() {
        use ctx_popup::Health::{Disabled, Failed, Ready, Starting};
        // the window is up: the Material menu
        assert!(!wants_native(false, 0, Ready));
        // the window is being made (a tray-only start, a window made again): the menu waits for it, the native menu does not take the icon
        assert!(!wants_native(false, 0, Starting));
        // it cannot show: switched off, or it could not be made
        assert!(wants_native(false, 0, Failed));
        assert!(wants_native(false, 0, Disabled));
        // the person\'s own choice is always kept
        assert!(wants_native(true, 0, Ready) && wants_native(true, 0, Starting));
        // one failed open is not the end of the menu window, two in a row are
        assert!(!wants_native(false, FAILURES_BEFORE_NATIVE - 1, Ready));
        assert!(wants_native(false, FAILURES_BEFORE_NATIVE, Ready));
    }

    #[test]
    fn an_old_reading_shows_streams_only_while_the_core_says_one_is_on() {
        let rows = vec![1u8, 2];
        assert!(usable_live(Some(&rows), true, true, false).is_some(), "a reading made just now is shown whatever the core's state says");
        assert!(usable_live(Some(&rows), true, false, true).is_some(), "an old reading while a stream is on");
        assert!(usable_live(Some(&rows), true, false, false).is_none(), "an old reading after the stream ended");
        assert!(usable_live(Some(&rows), true, false, session_on("paused")).is_some(), "a paused session still has its readings");
        assert!(session_on("streaming") && session_on("paused") && !session_on("pairing") && !session_on("idle") && !session_on(""));
        assert!(usable_live(Some(&rows), false, true, true).is_none(), "no core, no streams");
        assert!(usable_live::<u8>(None, true, true, true).is_none());
    }

    #[test]
    fn the_menu_opens_from_the_last_reading_and_nothing_before_the_window_awaits_the_host() {
        // open_menu must not await the slow reading before open_tray: that wait was the popup's delay (the host call, the controller probe, the display listings, the registry walk)
        let src = include_str!("popup_input.rs");
        let open = &src[src.find("fn open_menu").unwrap()..src.find("pub(super) fn push_state_if_open").unwrap()];
        assert!(!open.contains("build_state"), "open_menu waits for a fresh reading again");
        assert!(open.contains("state_now(&app)") && open.contains("refresh_in_background(&app)"));
    }

    #[test]
    fn a_right_click_opens_one_menu_never_two() {
        // the icon carries the native menu: the system shows it, the window stays shut (even when the window is ready and the native menu is on its way out)
        assert_eq!(right_click_plan(true, true), RightClick::System);
        assert_eq!(right_click_plan(false, true), RightClick::System);
        // no native menu on the icon and the window is wanted: the window
        assert_eq!(right_click_plan(false, false), RightClick::Window);
        // the native menu is wanted and not attached yet: nothing, rather than a window the person turned off
        assert_eq!(right_click_plan(true, false), RightClick::Nothing);
    }

    #[test]
    fn a_menu_the_person_closed_before_it_was_drawn_is_not_a_failure() {
        let source = include_str!("popup_input.rs");
        // open_tray says Ok(false) for a menu that ended before it was shown (a second click, the focus went away); only an error counts toward the native fallback
        assert!(source.contains("Ok(true) => FAILURES.store(0, Ordering::SeqCst),"));
        assert!(source.contains("Ok(false) => {}"));
        let ctx = include_str!("../ctx_popup.rs");
        let open_tray = &ctx[ctx.find("pub async fn open_tray").unwrap()..ctx.find("pub fn pick_tray").unwrap()];
        assert!(open_tray.contains("Ok(Err(_)) => return Ok(false),"));
        assert!(!open_tray.contains("the menu was closed before it was shown"), "no error text for it any more");
    }

    #[test]
    fn the_menu_window_is_made_at_a_tray_only_start_too() {
        let app = include_str!("../app.rs");
        let at = app.find("if agent_only {\n        ctx_popup::schedule_create_after").expect("agent_only makes the menu window");
        assert!(app[at..].contains("std::time::Duration::ZERO"));
        assert!(!app.contains("if !agent_only {\n        ctx_popup::schedule_create"), "the old rule that left a tray-only start without the window");
        // a lost window is made again, and the tray does not carry the native menu while it starts
        let ctx = include_str!("../ctx_popup.rs");
        assert!(ctx.contains("WindowEvent::Destroyed") && ctx.contains("schedule_create_after(window.app_handle()"));
        assert!(include_str!("../tray.rs").contains("let native = popup_input::use_native_menu();"));
    }

    #[test]
    fn the_item_ids_are_the_ids_menu_rs_builds() {
        assert_eq!(ITEM_IDS.len(), 47);
        for id in ITEM_IDS {
            assert!(MENU.contains(&format!("\"{id}\"")), "menu.rs has no '{id}'");
        }
        let mut sorted = ITEM_IDS.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), ITEM_IDS.len(), "no id twice");
    }

    #[test]
    fn current_bitrate_uses_the_runtime_session_endpoint() {
        let source = include_str!("popup_input.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(production.contains("(500..=800_000).contains(n)"));
        assert!(source.contains("sunshine::change_bitrate(session.client_name, kbps as u32).await?"));
        assert!(source.contains("row.state == \"RUNNING\""));
        assert!(!production.contains("max_bitrate"));
    }

    #[test]
    fn the_native_menu_has_stepped_stand_ins_for_the_sliders() {
        assert_eq!(parse_native_slider("slider_bitrate_0"), None);
        assert_eq!(parse_native_slider("slider_bitrate_5"), Some(("bitrate", 5_000)));
        assert_eq!(parse_native_slider("slider_bitrate_20"), Some(("bitrate", 20_000)));
        assert_eq!(parse_native_slider("slider_dpi_150"), Some(("dpi", 150)));
        // 350 is a step Windows has (a large display may take it); 275 and 130 are not steps at all
        assert_eq!(parse_native_slider("slider_dpi_350"), Some(("dpi", 350)));
        for bad in ["slider_bitrate_7", "slider_dpi_130", "slider_dpi_275", "slider_dpi_600", "slider_refresh_60", "slider_bitrate_", "bitrate_10", "open_main_panel"] {
            assert_eq!(parse_native_slider(bad), None, "{bad}");
        }
        // every step of both submenus parses back to what it was built from, so a tick and its event cannot drift apart
        for m in NATIVE_BITRATE_MBPS {
            assert_eq!(parse_native_slider(&format!("slider_bitrate_{m}")), Some(("bitrate", m * 1000)));
        }
        for d in NATIVE_DPI_STEPS {
            assert_eq!(parse_native_slider(&format!("slider_dpi_{d}")), Some(("dpi", u64::from(d))));
        }
        assert!(!NATIVE_DPI_STEPS.contains(&275), "Windows has no 275 % step");
        // the one handler passes them on, and the builder makes them from the same lists
        assert!(ACTIONS.contains("popup_input::native_slider_event(app, menu_id)"));
        assert!(MENU.contains("NATIVE_BITRATE_MBPS") && MENU.contains("slider_bitrate_") && MENU.contains("slider_dpi_"));
        // the 缩放 submenu has only the steps the display allows now, read with the ticks
        assert!(MENU.contains("range.options") && !MENU.contains("NATIVE_DPI_STEPS"));
        // the slider written by the menus and by the native steps is one function
        assert!(include_str!("popup_input.rs").contains("write_slider(key, value).await?"));
    }

    #[test]
    fn every_actionable_id_has_its_arm_in_the_one_handler() {
        for id in ITEM_IDS.iter().filter(|id| **id != "tray_status") {
            assert!(ACTIONS.contains(&format!("\"{id}\" =>")), "handle_tray_menu_event has no arm for '{id}'");
        }
    }

    #[test]
    fn the_menus_carry_the_words_of_the_native_menu_in_every_language() {
        for s in [&ZH_STRINGS, &EN_STRINGS, &JA_STRINGS] {
            let labels = labels(s, s.shutdown);
            let map = labels.as_object().unwrap();
            // Material's "shutdown" slot uses the selected exit command's label.
            for id in ITEM_IDS.iter().filter(|id| !matches!(**id, "tray_status" | "exit_panel")) {
                #[cfg(not(target_os = "windows"))]
                if *id == "auto_start" {
                    continue;
                }
                #[cfg(not(any(debug_assertions, feature = "beta")))]
                if *id == "web_stream" {
                    continue;
                }
                #[cfg(not(debug_assertions))]
                if *id == "debug_page" {
                    continue;
                }
                assert!(map.get(*id).and_then(Value::as_str).is_some_and(|t| !t.is_empty()), "no label for '{id}'");
            }
        }
        assert_eq!(
            labels(&ZH_STRINGS, ZH_STRINGS.shutdown)["vdd_create"],
            "创建基地虚拟显示器"
        );
        assert_eq!(
            labels(&EN_STRINGS, EN_STRINGS.shutdown)["vdd_settings"],
            "Foundation Virtual Display Settings"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn popup_exit_label_is_derived_from_the_same_item_as_its_command() {
        for (connection, command, text) in [
            (CoreConnectionState::Connecting, "exit_panel", "退出面板"),
            (CoreConnectionState::Disconnected, "exit_panel", "退出面板"),
            (CoreConnectionState::Connected, "shutdown", "退出 Sunshine"),
        ] {
            let (exit_id, exit_label) = menu::exit_menu_item(&ZH_STRINGS, connection);
            assert_eq!(exit_id, command);
            assert_eq!(labels(&ZH_STRINGS, exit_label)["shutdown"], text);
        }
    }

    #[test]
    fn streams_are_shown_with_megabits_and_an_unknown_rate_is_null() {
        let row = |name: &str, bitrate: u32| sunshine::SessionInfo {
            client_name: name.into(), client_address: String::new(), state: "RUNNING".into(), session_id: 1, width: 2560, height: 1440, fps: 120, bitrate,
            host_audio: true, enable_hdr: false, enable_mic: false, app_name: "Desktop".into(), app_id: 1,
        };
        let rows = session_rows(&[row("iPad", 48_200), row("Deck", 0)]);
        assert_eq!(rows[0]["bitrate"], json!(48.2));
        assert_eq!(rows[0]["app"], "Desktop");
        assert!(rows[1]["bitrate"].is_null());
        assert_eq!(short_mode(1440, 120), "1440p@120");
        assert_eq!(short_mode(2160, 60), "4K@60");
        assert_eq!(short_mode(1080, 0), "1080p");
    }

    #[test]
    fn the_host_word_is_one_the_menus_know() {
        assert_eq!([host_word("streaming"), host_word("paused"), host_word("pairing"), host_word("idle"), host_word("notification"), host_word("")], ["streaming", "paused", "pairing", "idle", "idle", "idle"]);
    }

    #[test]
    fn a_stale_target_offers_no_display_control_but_keeps_the_bitrate_cap() {
        let sliders = json!({
            "target": { "kind": "stream", "name": "Side", "mode": "1920×1080@60" },
            "resolution": { "options": ["1920x1080"], "value": "1920x1080" },
            "refresh": { "options": [60], "value": 60 },
            "dpi": { "value": 100 },
            "bitrate": { "kbps": 20000 },
        });
        let without = without_display_controls(&sliders);
        for key in ["target", "resolution", "refresh", "dpi"] {
            assert!(without[key].is_null(), "{key} is still offered for a display that may not be the target");
        }
        assert_eq!(without["bitrate"], sliders["bitrate"]);
        // a reading with no sliders at all (none made yet) stays as it is
        assert!(without_display_controls(&Value::Null).is_null());
    }

    #[test]
    fn the_basis_a_reading_was_made_under_is_what_the_core_says_now_or_the_display_controls_go() {
        let made_under = Basis { vdd_active: true, session: true };
        assert_eq!(made_under, Basis { vdd_active: true, session: true });
        assert_ne!(made_under, Basis { vdd_active: true, session: false }, "the stream on the second display ended");
        assert_ne!(made_under, Basis { vdd_active: false, session: true }, "the virtual display went");
        // a paused session is a session: pausing changes neither the target nor the controls
        assert_eq!(session_on("paused"), session_on("streaming"));
    }

    #[test]
    fn a_slider_write_is_checked_against_the_display_on_screen_in_every_path_that_picks_a_display() {
        let src = include_str!("popup_input.rs");
        let mode = &src[src.find("async fn change_mode").unwrap()..src.find("// ---- commands").unwrap()];
        assert!(mode.contains("only_display") && mode.contains("same_target"), "a mode write is not checked against the display the menu shows");
        let write = &src[src.find("async fn write_slider").unwrap()..src.find("const TARGET_CHANGED").unwrap()];
        assert!(write.contains("same_target(Some(shown), device.as_deref())"), "the scale write is not checked against the display the menu shows");
        let set_fn = &src[src.find("pub(super) async fn set(").unwrap()..src.find("// ---- the native menu's stepped sliders").unwrap()];
        assert!(set_fn.contains("SHOWN_TARGET") && set_fn.contains("Some(shown)"), "the page's write does not carry the display it shows");
    }

    #[test]
    fn the_state_after_a_slider_write_is_ordered_after_every_reading_that_began_before_it() {
        let src = include_str!("popup_input.rs");
        let set_fn = &src[src.find("pub(super) async fn set(").unwrap()..src.find("// ---- the native menu's stepped sliders").unwrap()];
        // the readings are held from BEFORE the value is written until the system has settled, not only when it has
        let hold = set_fn.find("WriteHold::new()").expect("a write does not hold the readings");
        let write = set_fn.find("write_slider(key").unwrap();
        let settle = set_fn.find("tokio::time::sleep(settle)").unwrap();
        let release = set_fn.rfind("drop(hold)").expect("the hold is not ended");
        let state = set_fn.find("push_fresh_state(app)").unwrap();
        assert!(hold < write, "the readings that are under way are dropped only after the value was written");
        assert!(write < settle && settle < release, "the readings are released before the system has settled");
        assert!(release < state, "the state after the write is read while the readings are still held");
        // every reading takes a number when it begins, and the background reader and the state after a write both keep through it
        let reading = &src[src.find("pub(super) fn refresh_in_background").unwrap()..src.find("/// The streams of a reading, when they can be shown").unwrap()];
        assert_eq!(reading.matches("begin_reading()").count(), 2);
        assert_eq!(reading.matches("keep(ticket").count() + reading.matches("keep(reading").count(), 2);
        assert!(!src.contains(&format!("fn keep(slo{}", "w")), "a reading is kept without its number again");
    }

    #[test]
    fn every_state_that_goes_to_the_menu_goes_through_the_outbox_so_an_older_one_cannot_land_late() {
        let src = include_str!("popup_input.rs");
        let production = &src[..src.find("#[cfg(test)]").unwrap()];
        // the only call that sends a state to the page is the one in `deliver_state`
        assert_eq!(production.matches("update_tray_state(").count(), 1);
        let deliver = &production[production.find("fn deliver_state").unwrap()..production.find("/// The pointer is on the icon").unwrap()];
        assert!(deliver.contains("OUTBOX.deliver(") && deliver.contains(".writing()"));
        // a state is numbered before the reading it is made from is looked at, never after it, and it carries the number of that reading
        let push = &production[production.find("fn push_now_if_open").unwrap()..production.find("fn deliver_state").unwrap()];
        assert!(push.find("OUTBOX.begin()").unwrap() < push.find("state_of_kept_reading(app)").unwrap());
        let fresh = &production[production.find("async fn push_fresh_state").unwrap()..production.find("/// The streams of a reading, when they can be shown").unwrap()];
        assert!(fresh.find("keep(reading").unwrap() < fresh.find("OUTBOX.begin()").unwrap() && fresh.find("OUTBOX.begin()").unwrap() < fresh.find("compose_state(").unwrap());
        assert!(fresh.contains("deliver_state(app, ticket, made_from, state)"), "the state after a write does not say which reading it is made from");
        // the check for a write under way and the send are under one hold of `SLOW`
        let deliver = &production[production.find("fn deliver_state").unwrap()..production.find("/// The pointer is on the icon").unwrap()];
        let held = deliver.find("let slow = SLOW.lock()").expect("the hold of SLOW is not kept across the send");
        assert!(held < deliver.find("slow.writing()").unwrap() && deliver.find("slow.writing()").unwrap() < deliver.find("update_tray_state(").unwrap() && deliver.find("update_tray_state(").unwrap() < deliver.find("drop(slow)").unwrap());
        assert!(!deliver.contains("SLOW.lock().unwrap_or_else(|p| p.into_inner()).writing()"), "the check lets go of SLOW before the send");
    }

    #[test]
    fn the_background_reader_has_no_second_flag_that_a_request_can_miss() {
        let src = include_str!("popup_input.rs");
        let reader = &src[src.find("pub(super) fn refresh_in_background").unwrap()..src.find("/// The state for a menu NOW").unwrap()];
        assert!(reader.contains("READER.request()") && reader.contains("READER.round_done()"));
        assert!(!reader.contains("AtomicBool") && !reader.contains("READ_AGAIN") && !reader.contains("READING"));
    }
}
