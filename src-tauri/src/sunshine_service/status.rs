//! The three layers of "is Sunshine running", each reported on its own:
//! the SCM record of SunshineService, the sunshine.exe process, and whether
//! the host API answers. Pure mapping, unit-tested on every platform.

use super::model::StartType;
use serde::Serialize;

/// SERVICE_STATUS_PROCESS.dwCurrentState.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScmState {
    Stopped,
    StartPending,
    StopPending,
    Running,
    ContinuePending,
    PausePending,
    Paused,
    Unknown,
}

impl ScmState {
    pub(crate) fn from_scm(state: u32) -> ScmState {
        match state {
            1 => ScmState::Stopped,
            2 => ScmState::StartPending,
            3 => ScmState::StopPending,
            4 => ScmState::Running,
            5 => ScmState::ContinuePending,
            6 => ScmState::PausePending,
            7 => ScmState::Paused,
            _ => ScmState::Unknown,
        }
    }
}

/// SC_ACTION.Type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryKind {
    None,
    Restart,
    Reboot,
    RunCommand,
    Unknown,
}

impl RecoveryKind {
    pub(crate) fn from_scm(kind: i32) -> RecoveryKind {
        match kind {
            0 => RecoveryKind::None,
            1 => RecoveryKind::Restart,
            2 => RecoveryKind::Reboot,
            3 => RecoveryKind::RunCommand,
            _ => RecoveryKind::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryAction {
    pub kind: RecoveryKind,
    pub delay_ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovery {
    /// Failures 1, 2 and 3+ (the last entry repeats), as SERVICE_FAILURE_ACTIONSW lists them.
    pub actions: Vec<RecoveryAction>,
    /// dwResetPeriod: seconds without failure after which the count resets.
    pub reset_period_s: u32,
    /// The SCM restarts the service after its first failure.
    pub restarts_on_failure: bool,
}

impl Recovery {
    pub(crate) fn new(actions: Vec<RecoveryAction>, reset_period_s: u32) -> Recovery {
        let restarts_on_failure = actions.first().is_some_and(|action| action.kind == RecoveryKind::Restart);
        Recovery { actions, reset_period_s, restarts_on_failure }
    }
}

const ERROR_SERVICE_SPECIFIC_ERROR: u32 = 1066;
const ERROR_SERVICE_NEVER_STARTED: u32 = 1077;

/// The exit code that explains the last stop: dwServiceSpecificExitCode when
/// dwWin32ExitCode is ERROR_SERVICE_SPECIFIC_ERROR, otherwise dwWin32ExitCode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitCode {
    pub code: u32,
    pub service_specific: bool,
}

pub(crate) fn last_exit(win32_exit_code: u32, service_specific_exit_code: u32) -> Option<ExitCode> {
    match win32_exit_code {
        0 => None,
        ERROR_SERVICE_SPECIFIC_ERROR => Some(ExitCode { code: service_specific_exit_code, service_specific: true }),
        code => Some(ExitCode { code, service_specific: false }),
    }
}

/// SCM layer. `installed = false`: there is no SunshineService.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmLayer {
    pub installed: bool,
    /// The registered binary is this install's tools\sunshinesvc.exe.
    pub belongs_to_install: bool,
    pub state: Option<ScmState>,
    pub start_type: Option<StartType>,
    pub binary_path: String,
    pub account: String,
    pub last_exit: Option<ExitCode>,
    /// PID of the service process (sunshinesvc.exe, the wrapper).
    pub service_pid: Option<u32>,
    pub recovery: Option<Recovery>,
    pub error: Option<String>,
}

/// Process layer: sunshine.exe of this install.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessLayer {
    pub running: bool,
    pub pid: Option<u32>,
    /// Creation time (GetProcessTimes), Unix milliseconds.
    pub started_at_ms: Option<u64>,
    /// Its parent is the service process (the service launched it).
    pub child_of_service: bool,
    pub error: Option<String>,
}

/// Only the service of this install can restart its missing Core process.
pub(crate) fn host_is_stopped(service: &ScmLayer, process: &ProcessLayer) -> bool {
    let clean_exit = matches!(
        service.last_exit,
        None | Some(ExitCode { code: ERROR_SERVICE_NEVER_STARTED, service_specific: false })
    );
    process.error.is_none()
        && !process.running
        && service.error.is_none()
        && (!service.belongs_to_install
            || (service.state == Some(ScmState::Stopped) && clean_exit))
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoStartPlan {
    Observe,
    Idle,
    StartService,
    StartProcess,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn plan_auto_start(
    service: &ScmLayer,
    process: &ProcessLayer,
    enabled: bool,
    agent_only: bool,
) -> Result<AutoStartPlan, String> {
    // The service owns its hidden agent's startup, including a launch that
    // already ended before the agent finished initializing.
    if process.running
        || (service.belongs_to_install && (agent_only || service.state != Some(ScmState::Stopped)))
    {
        return Ok(AutoStartPlan::Observe);
    }
    if !enabled {
        return Ok(AutoStartPlan::Idle);
    }
    if let Some(error) = service.error.as_ref().or(process.error.as_ref()) {
        return Err(error.clone());
    }
    Ok(if service.belongs_to_install {
        AutoStartPlan::StartService
    } else {
        AutoStartPlan::StartProcess
    })
}

/// API layer: an HTTP answer from the host web server. Any valid HTTP status,
/// including a temporary 503 response, means the listener answered; only a
/// transport error or timeout means that this layer is silent.
/// [panel-rfc9110 §15.6.4]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiLayer {
    pub answers: bool,
    pub http_status: Option<u16>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

pub(crate) fn api_answers(http_status: u16) -> bool {
    (100..600).contains(&http_status)
}

/// One word for the whole picture; the page still shows each layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// All three layers are green.
    Running,
    /// The SCM is starting or stopping the service.
    Starting,
    Stopping,
    /// The service is stopped and no sunshine.exe runs.
    Stopped,
    /// The service runs but sunshine.exe is gone (the wrapper reports RUNNING on its own).
    ProcessMissing,
    /// sunshine.exe runs but the API does not answer (starting up, hung or a port conflict).
    ApiSilent,
    /// No service (or it is stopped) and sunshine.exe runs on its own.
    UserMode,
    /// No SunshineService is registered.
    NotInstalled,
    /// SunshineService is registered by another install.
    ForeignService,
}

/// Which layer is the first to explain a non-running verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Layer {
    Scm,
    Process,
    Api,
}

pub(crate) fn summarize(scm: &ScmLayer, process: &ProcessLayer, api: &ApiLayer) -> (Verdict, Option<Layer>) {
    let service_running = scm.installed && scm.belongs_to_install && scm.state == Some(ScmState::Running);
    if !scm.installed || !scm.belongs_to_install {
        let fallback = if scm.installed { Verdict::ForeignService } else { Verdict::NotInstalled };
        return match (process.running, api.answers) {
            (true, true) => (Verdict::UserMode, None),
            (true, false) => (Verdict::ApiSilent, Some(Layer::Api)),
            (false, _) => (fallback, Some(Layer::Scm)),
        };
    }
    match scm.state {
        Some(ScmState::StartPending | ScmState::ContinuePending) => return (Verdict::Starting, Some(Layer::Scm)),
        Some(ScmState::StopPending | ScmState::PausePending) => return (Verdict::Stopping, Some(Layer::Scm)),
        _ => {}
    }
    match (service_running, process.running, api.answers) {
        (true, true, true) => (Verdict::Running, None),
        (true, false, _) => (Verdict::ProcessMissing, Some(Layer::Process)),
        (true, true, false) => (Verdict::ApiSilent, Some(Layer::Api)),
        (false, true, true) => (Verdict::UserMode, None),
        (false, true, false) => (Verdict::ApiSilent, Some(Layer::Api)),
        (false, false, _) => (Verdict::Stopped, Some(Layer::Scm)),
    }
}

/// Everything the service page shows.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub verdict: Verdict,
    pub failing_layer: Option<Layer>,
    pub scm: ScmLayer,
    pub process: ProcessLayer,
    pub api: ApiLayer,
    /// Live streams the host reports (`None`: could not ask).
    pub live_streams: Option<usize>,
}

/// Stop and restart end every live stream; they need the user's consent
/// when the host reports any.
pub(crate) fn require_live_stream_acknowledgement(
    operation: super::model::Operation,
    live_streams: Option<usize>,
    acknowledged: bool,
) -> Result<(), String> {
    use super::model::Operation;
    let interrupts = matches!(operation, Operation::Stop | Operation::Restart | Operation::UserMode);
    match live_streams {
        Some(count) if interrupts && count > 0 && !acknowledged => Err(format!(
            "SVC-CONFIRM-002: {count} live stream(s) would end; confirm to continue"
        )),
        _ => Ok(()),
    }
}

/// How a restart or a mode switch is carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostPlan {
    /// Through the elevated helper (the service of this install exists).
    Elevated(super::model::Operation),
    /// No service of this install: end and start sunshine.exe of this install
    /// as the current user (a portable install).
    UserProcess,
}

/// 重启 (the offline page, the tray recovery, the home tile): with the
/// service of this install, the helper's Restart, which also ends a
/// user-mode or orphan sunshine.exe; without it, the user process.
pub(crate) fn plan_restart(scm: &ScmLayer) -> HostPlan {
    if scm.installed && scm.belongs_to_install {
        HostPlan::Elevated(super::model::Operation::Restart)
    } else {
        HostPlan::UserProcess
    }
}

/// The tray's mode switch: running in user mode (sunshine.exe of this
/// install that the service did not start, the service not running) goes
/// back to the service; otherwise to user mode. Both need the service of
/// this install.
pub(crate) fn plan_toggle(scm: &ScmLayer, process: &ProcessLayer) -> Result<super::model::Operation, String> {
    if !(scm.installed && scm.belongs_to_install) {
        return Err("SVC-SCM-002: this install has no Sunshine service, so there is no mode to switch to".to_string());
    }
    let user_mode = process.running && !process.child_of_service && scm.state != Some(ScmState::Running);
    Ok(if user_mode { super::model::Operation::Restart } else { super::model::Operation::UserMode })
}

#[cfg(test)]
mod tests {
    use super::super::model::Operation;
    use super::*;

    fn scm(state: ScmState) -> ScmLayer {
        ScmLayer { installed: true, belongs_to_install: true, state: Some(state), ..Default::default() }
    }
    fn process(running: bool) -> ProcessLayer {
        ProcessLayer { running, pid: running.then_some(42), ..Default::default() }
    }
    fn api(answers: bool) -> ApiLayer {
        ApiLayer { answers, ..Default::default() }
    }

    #[test]
    fn tray_exit_requires_a_stopped_service_and_no_host_process() {
        let absent = ScmLayer::default();
        let stopped = scm(ScmState::Stopped);
        assert!(host_is_stopped(&absent, &process(false)));
        assert!(host_is_stopped(&stopped, &process(false)));
        assert!(!host_is_stopped(&absent, &process(true)));
        assert!(!host_is_stopped(&scm(ScmState::Running), &process(false)));
        let mut never_started = scm(ScmState::Stopped);
        never_started.last_exit = last_exit(ERROR_SERVICE_NEVER_STARTED, 0);
        assert!(host_is_stopped(&never_started, &process(false)));
        never_started.last_exit = last_exit(ERROR_SERVICE_SPECIFIC_ERROR, ERROR_SERVICE_NEVER_STARTED);
        assert!(!host_is_stopped(&never_started, &process(false)));
        // A failed service may have recovery scheduled even while SCM reports Stopped.
        let failed = ScmLayer { last_exit: last_exit(1067, 0), ..stopped };
        assert!(!host_is_stopped(&failed, &process(false)));
        let unreadable = ScmLayer { error: Some("access denied".into()), ..Default::default() };
        assert!(!host_is_stopped(&unreadable, &process(false)));
        let unknown = ProcessLayer { error: Some("snapshot failed".into()), ..Default::default() };
        assert!(!host_is_stopped(&absent, &unknown));
    }

    #[test]
    fn a_running_service_from_another_install_does_not_keep_this_core_alive() {
        let foreign_service = ScmLayer {
            belongs_to_install: false,
            ..scm(ScmState::Running)
        };

        assert!(host_is_stopped(&foreign_service, &process(false)));
        assert!(!host_is_stopped(&foreign_service, &process(true)));
        let unreadable_process = ProcessLayer {
            error: Some("snapshot failed".into()),
            ..process(false)
        };
        assert!(!host_is_stopped(&foreign_service, &unreadable_process));

        let unreadable_service = ScmLayer {
            error: Some("service query failed".into()),
            ..foreign_service
        };
        assert!(!host_is_stopped(&unreadable_service, &process(false)));
    }

    #[test]
    fn scm_states_map_from_dw_current_state() {
        let expected = [
            ScmState::Stopped,
            ScmState::StartPending,
            ScmState::StopPending,
            ScmState::Running,
            ScmState::ContinuePending,
            ScmState::PausePending,
            ScmState::Paused,
        ];
        for (index, state) in expected.into_iter().enumerate() {
            assert_eq!(ScmState::from_scm(index as u32 + 1), state);
        }
        assert_eq!(ScmState::from_scm(0), ScmState::Unknown);
        assert_eq!(ScmState::from_scm(8), ScmState::Unknown);
    }

    #[test]
    fn all_green_is_running() {
        assert_eq!(summarize(&scm(ScmState::Running), &process(true), &api(true)), (Verdict::Running, None));
    }

    #[test]
    fn each_red_layer_is_named() {
        assert_eq!(
            summarize(&scm(ScmState::Running), &process(false), &api(false)),
            (Verdict::ProcessMissing, Some(Layer::Process))
        );
        assert_eq!(
            summarize(&scm(ScmState::Running), &process(true), &api(false)),
            (Verdict::ApiSilent, Some(Layer::Api))
        );
        assert_eq!(
            summarize(&scm(ScmState::Stopped), &process(false), &api(false)),
            (Verdict::Stopped, Some(Layer::Scm))
        );
        assert_eq!(
            summarize(&scm(ScmState::StartPending), &process(false), &api(false)),
            (Verdict::Starting, Some(Layer::Scm))
        );
        assert_eq!(
            summarize(&scm(ScmState::StopPending), &process(true), &api(true)),
            (Verdict::Stopping, Some(Layer::Scm))
        );
    }

    #[test]
    fn a_process_without_the_service_is_user_mode() {
        assert_eq!(summarize(&scm(ScmState::Stopped), &process(true), &api(true)), (Verdict::UserMode, None));
        let none = ScmLayer::default();
        assert_eq!(summarize(&none, &process(true), &api(true)), (Verdict::UserMode, None));
        assert_eq!(summarize(&none, &process(false), &api(false)), (Verdict::NotInstalled, Some(Layer::Scm)));
        let foreign = ScmLayer { installed: true, belongs_to_install: false, state: Some(ScmState::Running), ..Default::default() };
        assert_eq!(summarize(&foreign, &process(false), &api(false)), (Verdict::ForeignService, Some(Layer::Scm)));
    }

    #[test]
    fn exit_codes_prefer_the_service_specific_code() {
        assert_eq!(last_exit(0, 7), None);
        assert_eq!(last_exit(1066, 7), Some(ExitCode { code: 7, service_specific: true }));
        assert_eq!(last_exit(1067, 0), Some(ExitCode { code: 1067, service_specific: false }));
    }

    #[test]
    fn recovery_actions_map_from_sc_action() {
        assert_eq!(RecoveryKind::from_scm(0), RecoveryKind::None);
        assert_eq!(RecoveryKind::from_scm(1), RecoveryKind::Restart);
        assert_eq!(RecoveryKind::from_scm(2), RecoveryKind::Reboot);
        assert_eq!(RecoveryKind::from_scm(3), RecoveryKind::RunCommand);
        assert_eq!(RecoveryKind::from_scm(4), RecoveryKind::Unknown);
        let restart = Recovery::new(vec![RecoveryAction { kind: RecoveryKind::Restart, delay_ms: 5000 }], 86400);
        assert!(restart.restarts_on_failure);
        assert!(!Recovery::new(Vec::new(), 0).restarts_on_failure);
        let reboot_first = Recovery::new(vec![RecoveryAction { kind: RecoveryKind::Reboot, delay_ms: 0 }], 0);
        assert!(!reboot_first.restarts_on_failure);
    }

    #[test]
    fn a_temporary_http_error_is_still_an_api_answer() {
        assert!(api_answers(200));
        assert!(api_answers(401));
        assert!(api_answers(502));
        assert!(api_answers(503));
        assert!(!api_answers(0));
        assert!(!api_answers(600));
    }

    #[test]
    fn direct_panel_open_can_start_a_manual_service_that_has_not_started_since_boot() {
        let service = ScmLayer {
            start_type: Some(StartType::Manual),
            last_exit: last_exit(ERROR_SERVICE_NEVER_STARTED, 0),
            ..scm(ScmState::Stopped)
        };
        assert_eq!(
            plan_auto_start(&service, &process(false), true, false),
            Ok(AutoStartPlan::StartService)
        );
        assert_eq!(
            plan_auto_start(&service, &process(false), false, false),
            Ok(AutoStartPlan::Idle)
        );
    }

    #[test]
    fn the_hidden_service_agent_observes_a_failed_or_in_progress_launch() {
        for state in [ScmState::Stopped, ScmState::StartPending, ScmState::Running] {
            assert_eq!(
                plan_auto_start(&scm(state), &process(false), true, true),
                Ok(AutoStartPlan::Observe)
            );
        }
        assert_eq!(
            plan_auto_start(&scm(ScmState::StartPending), &process(false), true, false),
            Ok(AutoStartPlan::Observe)
        );
    }

    #[test]
    fn standalone_autostart_checks_this_installs_process_and_query_errors() {
        let service = ScmLayer {
            belongs_to_install: false,
            ..scm(ScmState::Running)
        };
        assert_eq!(
            plan_auto_start(&service, &process(false), true, false),
            Ok(AutoStartPlan::StartProcess)
        );
        assert_eq!(
            plan_auto_start(&ScmLayer::default(), &process(false), true, true),
            Ok(AutoStartPlan::StartProcess)
        );
        assert_eq!(
            plan_auto_start(&service, &process(true), true, false),
            Ok(AutoStartPlan::Observe)
        );

        let service_error = ScmLayer {
            error: Some("SCM unavailable".into()),
            ..service
        };
        assert_eq!(
            plan_auto_start(&service_error, &process(false), true, false),
            Err("SCM unavailable".into())
        );
        let process_error = ProcessLayer {
            error: Some("snapshot unavailable".into()),
            ..process(false)
        };
        assert_eq!(
            plan_auto_start(&ScmLayer::default(), &process_error, true, false),
            Err("snapshot unavailable".into())
        );
    }

    #[test]
    fn restarts_go_through_the_helper_only_with_our_service() {
        assert_eq!(plan_restart(&scm(ScmState::Running)), HostPlan::Elevated(Operation::Restart));
        assert_eq!(plan_restart(&scm(ScmState::Stopped)), HostPlan::Elevated(Operation::Restart));
        assert_eq!(plan_restart(&ScmLayer::default()), HostPlan::UserProcess);
        let foreign = ScmLayer { installed: true, belongs_to_install: false, ..Default::default() };
        assert_eq!(plan_restart(&foreign), HostPlan::UserProcess);
    }

    #[test]
    fn the_mode_switch_goes_the_other_way() {
        let service_child = ProcessLayer { running: true, pid: Some(1), child_of_service: true, ..Default::default() };
        let user = ProcessLayer { running: true, pid: Some(2), child_of_service: false, ..Default::default() };
        // service mode (also with the process gone) -> user mode
        assert_eq!(plan_toggle(&scm(ScmState::Running), &service_child), Ok(Operation::UserMode));
        assert_eq!(plan_toggle(&scm(ScmState::Running), &process(false)), Ok(Operation::UserMode));
        assert_eq!(plan_toggle(&scm(ScmState::Stopped), &process(false)), Ok(Operation::UserMode));
        // user mode -> the service
        assert_eq!(plan_toggle(&scm(ScmState::Stopped), &user), Ok(Operation::Restart));
        // a stray user process beside a running service: the service wins, so the switch is to user mode
        assert_eq!(plan_toggle(&scm(ScmState::Running), &user), Ok(Operation::UserMode));
        assert!(plan_toggle(&ScmLayer::default(), &user).is_err());
    }

    #[test]
    fn stop_and_restart_need_consent_while_streaming() {
        assert!(require_live_stream_acknowledgement(Operation::Stop, Some(1), false).is_err());
        assert!(require_live_stream_acknowledgement(Operation::Restart, Some(2), false).is_err());
        assert!(require_live_stream_acknowledgement(Operation::UserMode, Some(1), false).is_err());
        assert!(require_live_stream_acknowledgement(Operation::UserMode, Some(1), true).is_ok());
        assert!(require_live_stream_acknowledgement(Operation::Stop, Some(1), true).is_ok());
        assert!(require_live_stream_acknowledgement(Operation::Stop, Some(0), false).is_ok());
        assert!(require_live_stream_acknowledgement(Operation::Stop, None, false).is_ok());
        assert!(require_live_stream_acknowledgement(Operation::Start, Some(3), false).is_ok());
    }

    #[test]
    fn status_serializes_with_camel_case_keys() {
        let status = ServiceStatus {
            verdict: Verdict::Running,
            failing_layer: None,
            scm: ScmLayer { start_type: Some(StartType::DelayedAuto), state: Some(ScmState::Running), ..Default::default() },
            process: process(true),
            api: api(true),
            live_streams: Some(0),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["verdict"], "running");
        assert_eq!(json["scm"]["startType"], "delayed-auto");
        assert_eq!(json["scm"]["state"], "running");
        assert_eq!(json["process"]["pid"], 42);
        assert_eq!(json["liveStreams"], 0);
    }
}
