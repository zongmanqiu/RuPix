//! 会话、长任务事件、面板生命周期与声明式视图模型的纯契约。
//!
//! 本模块不读时钟、不起进程、不建窗、不读写文件：时间与资源事实由调用方采样后传入。
//! `RunId` / `RunOutcome` / `RunStage` 直接复用 [`crate::core::ext_run`]，不给长任务再造
//! 第二套身份和结果词汇。真实插件进程、UI 订阅与账本落盘由更高层接入；本文件只钉语义。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use crate::core::ext_run::{RunId, RunKind, RunOutcome, RunStage};

/// 默认租约时长：常驻面板/生成服务必须显式续期才能继续拿权限。
pub const DEFAULT_LEASE_TTL_MS: u64 = 30_000;
/// 默认事件队列上限：防止坏插件刷进度把宿主内存吃满。
pub const DEFAULT_MAX_EVENTS: usize = 64;
/// 默认诊断摘要上限：只保留最近事实，不做完整事件溯源。
pub const DEFAULT_MAX_SUMMARIES: usize = 64;

/// 一次长任务的资源与队列上限；摘要里原样带出，便于诊断解释"谁把任务挡住了"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceLimits {
    pub max_bytes: u64,
    pub max_pixels: u64,
    pub timeout_ms: u64,
    pub max_events: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_bytes: 4 * 1024 * 1024,
            max_pixels: 16_000_000,
            timeout_ms: 30_000,
            max_events: DEFAULT_MAX_EVENTS,
        }
    }
}

/// 单调、有界的进度。分母为零表示"总量未知"，而不是 100%。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    completed: u64,
    total: u64,
}

impl Progress {
    pub fn from_counts(completed: u64, total: u64) -> Self {
        if total == 0 {
            Self {
                completed: 0,
                total: 0,
            }
        } else {
            Self {
                completed: completed.min(total),
                total,
            }
        }
    }

    pub fn completed(self) -> u64 {
        self.completed
    }

    pub fn total(self) -> u64 {
        self.total
    }

    pub fn percent(self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        let scaled = (self.completed as u128).saturating_mul(100) / self.total as u128;
        scaled.min(100) as u8
    }

    fn merge(self, next: Self) -> Self {
        Self::from_counts(
            self.completed.max(next.completed),
            self.total.max(next.total),
        )
    }
}

/// 取消未生效的原因；闭合值域，界面与诊断不许靠解析人话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReject {
    AlreadyRequested,
    AlreadyTerminal,
}

/// 取消 ACK：只证明"宿主收到了请求"，不冒充插件已经停住。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelAck {
    pub run_id: RunId,
    pub accepted: bool,
    pub reject: Option<CancelReject>,
}

/// 宿主写给支持事件帧插件的取消请求；老插件收不到也看不懂这一帧，行为不变。
pub const CANCEL_REQUEST_FRAME: &str = r#"{"event":"cancel_request"}"#;

/// 插件在同一条管道上、最终响应帧之前可发的加法式事件帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginEvent {
    Progress(Progress),
    Heartbeat { elapsed_ms: u64 },
    CancelAck(CancelAck),
}

/// 只认闭合的三种事件；无 `event` 字段的旧响应帧交给 `Response::parse`，互不影响。
pub fn parse_plugin_event(text: &str) -> Option<PluginEvent> {
    let root = crate::core::json::parse(text).ok()?;
    let name = root.get("event")?.as_str()?;
    match name {
        "progress" => {
            let completed = root.get("completed")?.as_u64()?;
            let total = root.get("total")?.as_u64()?;
            Some(PluginEvent::Progress(Progress::from_counts(
                completed, total,
            )))
        }
        "heartbeat" => Some(PluginEvent::Heartbeat {
            elapsed_ms: root.get("elapsed_ms")?.as_u64()?,
        }),
        "cancel_ack" => {
            let accepted = root.get("accepted")?.as_bool()?;
            let reject = match root.get("reason").and_then(|v| v.as_str()) {
                Some("already_requested") => Some(CancelReject::AlreadyRequested),
                Some("already_terminal") => Some(CancelReject::AlreadyTerminal),
                _ => None,
            };
            Some(PluginEvent::CancelAck(CancelAck {
                run_id: RunId(0),
                accepted,
                reject,
            }))
        }
        _ => None,
    }
}

/// 第一个终态即定案；迟到的成功/超时不得改写已经认领的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalRecord {
    pub outcome: RunOutcome,
    pub stage: Option<RunStage>,
    pub elapsed_ms: u64,
}

/// 长任务事件。心跳只证明"还活着"，不推进进度、也不延后终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEvent {
    Progress {
        run_id: RunId,
        progress: Progress,
    },
    /// 插件经事件帧自报的进度；与宿主阶段进度同受单调/有界规则约束。
    PluginProgress {
        run_id: RunId,
        progress: Progress,
    },
    Heartbeat {
        run_id: RunId,
        elapsed_ms: u64,
    },
    CancelAck {
        run_id: RunId,
        ack: CancelAck,
    },
    Terminal {
        run_id: RunId,
        outcome: RunOutcome,
        stage: Option<RunStage>,
        elapsed_ms: u64,
    },
}

impl RunEvent {
    pub fn run_id(&self) -> RunId {
        match *self {
            Self::Progress { run_id, .. }
            | Self::PluginProgress { run_id, .. }
            | Self::Heartbeat { run_id, .. }
            | Self::CancelAck { run_id, .. }
            | Self::Terminal { run_id, .. } => run_id,
        }
    }
}

/// 单次长任务的有界事件流。所有规则都是纯状态转移，便于无头验证。
#[derive(Debug, Clone)]
pub struct RunEventLog {
    run_id: RunId,
    kind: RunKind,
    started_at_ms: u64,
    limits: ResourceLimits,
    events: VecDeque<RunEvent>,
    progress: Progress,
    plugin_progress: Progress,
    last_heartbeat_ms: u64,
    cancel_requested: bool,
    cancel_requested_at_ms: Option<u64>,
    terminal: Option<TerminalRecord>,
    truncated: u64,
}

impl RunEventLog {
    pub fn new(run_id: RunId, kind: RunKind, started_at_ms: u64, limits: ResourceLimits) -> Self {
        Self {
            run_id,
            kind,
            started_at_ms,
            limits,
            events: VecDeque::new(),
            progress: Progress::from_counts(0, 0),
            plugin_progress: Progress::from_counts(0, 0),
            last_heartbeat_ms: 0,
            cancel_requested: false,
            cancel_requested_at_ms: None,
            terminal: None,
            truncated: 0,
        }
    }

    /// 吞下不属于本运行、终态之后、倒退进度与重复心跳；返回是否产生了一条可见事件。
    pub fn push(&mut self, event: RunEvent) -> bool {
        if event.run_id() != self.run_id || self.terminal.is_some() {
            return false;
        }
        let accepted = match event {
            RunEvent::Progress { progress, .. } => {
                let merged = self.progress.merge(progress);
                if merged == self.progress {
                    return false;
                }
                self.progress = merged;
                RunEvent::Progress {
                    run_id: self.run_id,
                    progress: merged,
                }
            }
            RunEvent::PluginProgress { progress, .. } => {
                // 插件自报与宿主阶段进度分开计：插件报 20% 不该被宿主阶段 40% 吞掉。
                let merged = self.plugin_progress.merge(progress);
                if merged == self.plugin_progress {
                    return false;
                }
                self.plugin_progress = merged;
                RunEvent::PluginProgress {
                    run_id: self.run_id,
                    progress: merged,
                }
            }
            RunEvent::Heartbeat { elapsed_ms, .. } => {
                if elapsed_ms <= self.last_heartbeat_ms {
                    return false;
                }
                self.last_heartbeat_ms = elapsed_ms;
                RunEvent::Heartbeat {
                    run_id: self.run_id,
                    elapsed_ms,
                }
            }
            RunEvent::CancelAck { ack, .. } => {
                if !ack.accepted || !self.cancel_requested {
                    return false;
                }
                event
            }
            RunEvent::Terminal {
                outcome,
                stage,
                elapsed_ms,
                ..
            } => {
                self.terminal = Some(TerminalRecord {
                    outcome,
                    stage,
                    elapsed_ms,
                });
                event
            }
        };
        self.store(accepted);
        true
    }

    /// 宿主收到取消请求：第一次 ACK，重复 ACK 带原因；插件是否停住只看后续终态。
    pub fn request_cancel(&mut self, now_ms: u64) -> CancelAck {
        let ack = if self.terminal.is_some() {
            CancelAck {
                run_id: self.run_id,
                accepted: false,
                reject: Some(CancelReject::AlreadyTerminal),
            }
        } else if self.cancel_requested {
            CancelAck {
                run_id: self.run_id,
                accepted: false,
                reject: Some(CancelReject::AlreadyRequested),
            }
        } else {
            self.cancel_requested = true;
            self.cancel_requested_at_ms = Some(now_ms);
            CancelAck {
                run_id: self.run_id,
                accepted: true,
                reject: None,
            }
        };
        let _ = self.push(RunEvent::CancelAck {
            run_id: self.run_id,
            ack,
        });
        ack
    }

    fn store(&mut self, event: RunEvent) {
        if self.limits.max_events == 0 {
            self.truncated = self.truncated.saturating_add(1);
            return;
        }
        self.events.push_back(event);
        while self.events.len() > self.limits.max_events {
            self.events.pop_front();
            self.truncated = self.truncated.saturating_add(1);
        }
    }

    pub fn run_id(&self) -> RunId {
        self.run_id
    }

    pub fn kind(&self) -> RunKind {
        self.kind
    }

    pub fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }

    pub fn limits(&self) -> ResourceLimits {
        self.limits
    }

    pub fn progress(&self) -> Progress {
        if self.plugin_progress.total() > 0 {
            self.plugin_progress
        } else {
            self.progress
        }
    }

    pub fn terminal(&self) -> Option<TerminalRecord> {
        self.terminal
    }

    pub fn is_active(&self) -> bool {
        self.terminal.is_none()
    }

    pub fn cancel_requested(&self) -> bool {
        self.cancel_requested
    }

    pub fn cancel_requested_at_ms(&self) -> Option<u64> {
        self.cancel_requested_at_ms
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn events(&self) -> impl Iterator<Item = &RunEvent> {
        self.events.iter()
    }

    pub fn truncated(&self) -> u64 {
        self.truncated
    }

    /// 心跳是否该由上层发出；终态后永远为 false，避免给死任务续命。
    pub fn heartbeat_due(&self, elapsed_ms: u64, interval_ms: u64) -> bool {
        self.terminal.is_none() && elapsed_ms.saturating_sub(self.last_heartbeat_ms) >= interval_ms
    }
}

/// 一条有界的诊断摘要：只描述已发生的事实，不预测、不重放宿主状态机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSummary {
    pub run_id: RunId,
    pub kind: RunKind,
    pub outcome: RunOutcome,
    pub stage: Option<RunStage>,
    pub elapsed_ms: u64,
    pub progress: Progress,
    pub limits: ResourceLimits,
    pub truncated: u64,
}

impl EventSummary {
    pub fn from_log(log: &RunEventLog) -> Option<Self> {
        let terminal = log.terminal()?;
        Some(Self {
            run_id: log.run_id(),
            kind: log.kind(),
            outcome: terminal.outcome,
            stage: terminal.stage,
            elapsed_ms: terminal.elapsed_ms,
            progress: log.progress(),
            limits: log.limits(),
            truncated: log.truncated(),
        })
    }
}

impl fmt::Display for EventSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stage = self.stage.map_or("none", RunStage::as_str);
        write!(
            f,
            "run_id={} kind={} outcome={} stage={} elapsed_ms={} progress={}% \
             max_bytes={} max_pixels={} timeout_ms={} max_events={} truncated={}",
            self.run_id.0,
            self.kind.as_str(),
            self.outcome.as_str(),
            stage,
            self.elapsed_ms,
            self.progress.percent(),
            self.limits.max_bytes,
            self.limits.max_pixels,
            self.limits.timeout_ms,
            self.limits.max_events,
            self.truncated
        )
    }
}

/// 最近 N 条终态摘要；超出即丢最旧并计数，不做无限增长的账本镜像。
#[derive(Debug, Clone)]
pub struct EventLedger {
    summaries: VecDeque<EventSummary>,
    max_summaries: usize,
    dropped: u64,
}

impl EventLedger {
    pub fn new(max_summaries: usize) -> Self {
        Self {
            summaries: VecDeque::new(),
            max_summaries,
            dropped: 0,
        }
    }

    pub fn push(&mut self, summary: EventSummary) {
        if self.max_summaries == 0 {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.summaries.push_back(summary);
        while self.summaries.len() > self.max_summaries {
            self.summaries.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    /// **当前无调用方**（m421 G2 调用图）：整段 [`RunEventLog`] 摘要入账的预留入口——
    /// 现行运行记录走 [`EventLedger::push`] 逐条入账；保留供"整段日志回填"接线，
    /// 接上之前别把它当现役通道。
    pub fn push_from_log(&mut self, log: &RunEventLog) -> bool {
        let Some(summary) = EventSummary::from_log(log) else {
            return false;
        };
        self.push(summary);
        true
    }

    pub fn len(&self) -> usize {
        self.summaries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.summaries.is_empty()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn snapshot(&self) -> Vec<EventSummary> {
        self.summaries.iter().cloned().collect()
    }
}

/// 内置诊断 provider 的一步脚本；完全确定性，不读时钟、不碰进程。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderStep {
    Progress {
        completed: u64,
        total: u64,
    },
    Heartbeat {
        elapsed_ms: u64,
    },
    Terminal {
        outcome: RunOutcome,
        stage: Option<RunStage>,
        elapsed_ms: u64,
    },
}

/// 可执行的最小事件流 provider：CLI 诊断入口直接跑它，验证事件规则不是纸面约定。
#[derive(Debug, Clone)]
pub struct ScriptedProvider {
    run_id: RunId,
    log: RunEventLog,
    steps: VecDeque<ProviderStep>,
}

impl ScriptedProvider {
    pub fn new(
        run_id: RunId,
        kind: RunKind,
        limits: ResourceLimits,
        steps: Vec<ProviderStep>,
    ) -> Self {
        Self {
            run_id,
            log: RunEventLog::new(run_id, kind, 0, limits),
            steps: steps.into_iter().collect(),
        }
    }

    /// 消费下一步；倒退进度、重复心跳与终态后的脚本步都会被事件流规则吞掉。
    pub fn next(&mut self, _now_ms: u64) -> Option<RunEvent> {
        if self.log.terminal().is_some() {
            return None;
        }
        while let Some(step) = self.steps.pop_front() {
            let event = match step {
                ProviderStep::Progress { completed, total } => RunEvent::Progress {
                    run_id: self.run_id,
                    progress: Progress::from_counts(completed, total),
                },
                ProviderStep::Heartbeat { elapsed_ms } => RunEvent::Heartbeat {
                    run_id: self.run_id,
                    elapsed_ms,
                },
                ProviderStep::Terminal {
                    outcome,
                    stage,
                    elapsed_ms,
                } => RunEvent::Terminal {
                    run_id: self.run_id,
                    outcome,
                    stage,
                    elapsed_ms,
                },
            };
            let outcome = event;
            if self.log.push(outcome) {
                return Some(outcome);
            }
        }
        None
    }

    pub fn request_cancel(&mut self, now_ms: u64) -> CancelAck {
        self.log.request_cancel(now_ms)
    }

    pub fn log(&self) -> &RunEventLog {
        &self.log
    }

    pub fn summary(&self) -> Option<EventSummary> {
        EventSummary::from_log(&self.log)
    }

    pub fn run_id(&self) -> RunId {
        self.run_id
    }

    pub fn is_active(&self) -> bool {
        self.log.is_active()
    }
}

/// 宿主签发的会话身份。`epoch` 随每次续期递增，旧 token 立即失效。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionToken {
    pub id: SessionId,
    pub epoch: u64,
}

/// 会话内可被校验的权限；会话一结束，`authorizes` 对所有权限返回 false。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionPermission {
    ReadCurrentImage,
    ReadSelection,
    PublishPanelContent,
    ReceiveProgress,
    RequestCancel,
}

impl SessionPermission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadCurrentImage => "read_current_image",
            Self::ReadSelection => "read_selection",
            Self::PublishPanelContent => "publish_panel_content",
            Self::ReceiveProgress => "receive_progress",
            Self::RequestCancel => "request_cancel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseState {
    Active,
    Revoked,
    Expired,
    Crashed,
}

impl LeaseState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
            Self::Crashed => "crashed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLease {
    pub id: SessionId,
    pub owner: String,
    pub permissions: BTreeSet<SessionPermission>,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub epoch: u64,
    state: LeaseState,
}

impl SessionLease {
    pub fn token(&self) -> SessionToken {
        SessionToken {
            id: self.id,
            epoch: self.epoch,
        }
    }

    /// 过期是时间事实，不需要等扫描线程改写状态；扫描只负责持久化这个结论。
    pub fn state_now(&self, now_ms: u64) -> LeaseState {
        if self.state != LeaseState::Active {
            return self.state;
        }
        if now_ms >= self.expires_at_ms {
            LeaseState::Expired
        } else {
            LeaseState::Active
        }
    }

    pub fn authorizes(
        &self,
        token: SessionToken,
        permission: SessionPermission,
        now_ms: u64,
    ) -> bool {
        self.token() == token
            && self.state_now(now_ms) == LeaseState::Active
            && self.permissions.contains(&permission)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionError {
    NotFound,
    StaleToken,
    NotActive,
    CapacityExceeded,
    InvalidTtl,
}

impl SessionError {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "session_not_found",
            Self::StaleToken => "stale_session_token",
            Self::NotActive => "session_not_active",
            Self::CapacityExceeded => "session_capacity_exceeded",
            Self::InvalidTtl => "invalid_lease_ttl",
        }
    }
}

/// 确定性租约注册表：不取系统时间、不生成随机数，便于完整覆盖续期/撤销/回收竞态。
#[derive(Debug, Clone)]
pub struct SessionRegistry {
    leases: BTreeMap<SessionId, SessionLease>,
    next_id: u64,
    default_ttl_ms: u64,
    max_sessions: usize,
}

impl SessionRegistry {
    pub fn new(default_ttl_ms: u64, max_sessions: usize) -> Self {
        Self {
            leases: BTreeMap::new(),
            next_id: 0,
            default_ttl_ms,
            max_sessions,
        }
    }

    pub fn issue(
        &mut self,
        owner: &str,
        permissions: impl IntoIterator<Item = SessionPermission>,
        now_ms: u64,
    ) -> Result<SessionToken, SessionError> {
        if self.default_ttl_ms == 0 {
            return Err(SessionError::InvalidTtl);
        }
        self.reap_expired(now_ms);
        if self.active_count(now_ms) >= self.max_sessions {
            return Err(SessionError::CapacityExceeded);
        }
        let id = SessionId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        let lease = SessionLease {
            id,
            owner: owner.to_string(),
            permissions: permissions.into_iter().collect(),
            issued_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(self.default_ttl_ms),
            epoch: 1,
            state: LeaseState::Active,
        };
        let token = lease.token();
        self.leases.insert(id, lease);
        Ok(token)
    }

    pub fn renew(
        &mut self,
        token: SessionToken,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<SessionToken, SessionError> {
        if ttl_ms == 0 {
            return Err(SessionError::InvalidTtl);
        }
        let Some(lease) = self.leases.get_mut(&token.id) else {
            return Err(SessionError::NotFound);
        };
        if lease.token() != token {
            return Err(SessionError::StaleToken);
        }
        if lease.state_now(now_ms) != LeaseState::Active {
            return Err(SessionError::NotActive);
        }
        lease.epoch = lease.epoch.wrapping_add(1);
        lease.expires_at_ms = now_ms.saturating_add(ttl_ms);
        Ok(lease.token())
    }

    pub fn revoke(&mut self, token: SessionToken, now_ms: u64) -> Result<(), SessionError> {
        self.transition(token, now_ms, LeaseState::Revoked)
    }

    pub fn reclaim_crashed(
        &mut self,
        token: SessionToken,
        now_ms: u64,
    ) -> Result<(), SessionError> {
        self.transition(token, now_ms, LeaseState::Crashed)
    }

    fn transition(
        &mut self,
        token: SessionToken,
        now_ms: u64,
        next: LeaseState,
    ) -> Result<(), SessionError> {
        let Some(lease) = self.leases.get_mut(&token.id) else {
            return Err(SessionError::NotFound);
        };
        if lease.token() != token {
            return Err(SessionError::StaleToken);
        }
        if lease.state_now(now_ms) != LeaseState::Active {
            return Err(SessionError::NotActive);
        }
        lease.state = next;
        Ok(())
    }

    /// 把已过期、已撤销、已崩溃的租约从表里摘掉；返回被回收的 id，供上层销管道与资源。
    /// 终态不再被引用，留在表里只会让注册表无界增长。
    pub fn reap_expired(&mut self, now_ms: u64) -> Vec<SessionId> {
        let terminal: Vec<SessionId> = self
            .leases
            .values()
            .filter(|lease| {
                matches!(
                    lease.state_now(now_ms),
                    LeaseState::Expired | LeaseState::Revoked | LeaseState::Crashed
                )
            })
            .map(|lease| lease.id)
            .collect();
        for id in &terminal {
            self.leases.remove(id);
        }
        terminal
    }

    pub fn authorizes(
        &self,
        token: SessionToken,
        permission: SessionPermission,
        now_ms: u64,
    ) -> bool {
        self.leases
            .get(&token.id)
            .is_some_and(|lease| lease.authorizes(token, permission, now_ms))
    }

    pub fn lease(&self, id: SessionId) -> Option<&SessionLease> {
        self.leases.get(&id)
    }

    pub fn active_count(&self, now_ms: u64) -> usize {
        self.leases
            .values()
            .filter(|lease| lease.state_now(now_ms) == LeaseState::Active)
            .count()
    }

    pub fn len(&self) -> usize {
        self.leases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.leases.is_empty()
    }
}

/// 当前图快照：代次单调递增，旧代次通知一律视为迟到。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSnapshot {
    pub generation: u64,
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionRect {
    pub x: i64,
    pub y: i64,
    pub width: u64,
    pub height: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub image_generation: u64,
    pub rect: RegionRect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelCloseReason {
    ImageClosed,
    PanelClosed,
    HostShuttingDown,
}

/// 面板只收自己声明的三类通知，不接通用广播总线。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelSubscriptions {
    pub current_image: bool,
    pub selection: bool,
    pub close: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelLifecycle {
    CurrentImage(ImageSnapshot),
    Selection(SelectionSnapshot),
    Close(PanelCloseReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ViewModelKind {
    Form,
    Table,
    Text,
    Image,
    Region,
}

impl ViewModelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Form => "form",
            Self::Table => "table",
            Self::Text => "text",
            Self::Image => "image",
            Self::Region => "region",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormFieldKind {
    Bool,
    Int,
    Choice,
    Text,
    Hotkey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormField {
    pub key: String,
    pub label: String,
    pub kind: FormFieldKind,
    pub value: String,
    pub choices: Vec<(String, String)>,
    pub range: Option<(i64, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormViewModel {
    pub title: Option<String>,
    pub fields: Vec<FormField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableViewModel {
    pub title: Option<String>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextViewModel {
    pub title: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageViewModel {
    pub title: Option<String>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionViewModel {
    pub title: Option<String>,
    pub image_generation: u64,
    pub rect: RegionRect,
    pub label: String,
}

/// 宿主原生渲染的统一视图模型：插件交数据，不交 WebView / React。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewModel {
    Form(FormViewModel),
    Table(TableViewModel),
    Text(TextViewModel),
    Image(ImageViewModel),
    Region(RegionViewModel),
}

impl ViewModel {
    pub fn kind(&self) -> ViewModelKind {
        match self {
            Self::Form(_) => ViewModelKind::Form,
            Self::Table(_) => ViewModelKind::Table,
            Self::Text(_) => ViewModelKind::Text,
            Self::Image(_) => ViewModelKind::Image,
            Self::Region(_) => ViewModelKind::Region,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelDeclaration {
    pub id: String,
    pub version: u32,
    pub subscriptions: PanelSubscriptions,
    pub content_types: BTreeSet<ViewModelKind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelEvent {
    Lifecycle(PanelLifecycle),
    Content(ViewModel),
}

/// 最小订阅投递器：代次、订阅和内容类型三道闸都在纯逻辑里，UI 不另判一遍。
#[derive(Debug, Clone)]
pub struct PanelRouter {
    declaration: PanelDeclaration,
    max_events: usize,
    events: VecDeque<PanelEvent>,
    current_image_generation: Option<u64>,
    closed: bool,
    truncated: u64,
}

impl PanelRouter {
    pub fn new(declaration: PanelDeclaration, max_events: usize) -> Self {
        Self {
            declaration,
            max_events,
            events: VecDeque::new(),
            current_image_generation: None,
            closed: false,
            truncated: 0,
        }
    }

    pub fn current_image(&mut self, image: ImageSnapshot) -> bool {
        if self.closed || !self.declaration.subscriptions.current_image {
            return false;
        }
        if self
            .current_image_generation
            .is_some_and(|generation| image.generation <= generation)
        {
            return false;
        }
        self.current_image_generation = Some(image.generation);
        self.enqueue(PanelEvent::Lifecycle(PanelLifecycle::CurrentImage(image)))
    }

    pub fn selection(&mut self, selection: SelectionSnapshot) -> bool {
        if self.closed
            || !self.declaration.subscriptions.selection
            || self.current_image_generation != Some(selection.image_generation)
        {
            return false;
        }
        self.enqueue(PanelEvent::Lifecycle(PanelLifecycle::Selection(selection)))
    }

    pub fn close(&mut self, reason: PanelCloseReason) -> bool {
        if self.closed || !self.declaration.subscriptions.close {
            return false;
        }
        self.closed = true;
        self.enqueue(PanelEvent::Lifecycle(PanelLifecycle::Close(reason)))
    }

    pub fn publish(&mut self, view: ViewModel) -> bool {
        if self.closed || !self.declaration.content_types.contains(&view.kind()) {
            return false;
        }
        self.enqueue(PanelEvent::Content(view))
    }

    fn enqueue(&mut self, event: PanelEvent) -> bool {
        if self.max_events == 0 {
            self.truncated = self.truncated.saturating_add(1);
            return false;
        }
        self.events.push_back(event);
        while self.events.len() > self.max_events {
            self.events.pop_front();
            self.truncated = self.truncated.saturating_add(1);
        }
        true
    }

    pub fn take_events(&mut self) -> Vec<PanelEvent> {
        std::mem::take(&mut self.events).into_iter().collect()
    }

    pub fn declaration(&self) -> &PanelDeclaration {
        &self.declaration
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn truncated(&self) -> u64 {
        self.truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reap_removes_revoked_and_crashed_leases() {
        let mut registry = SessionRegistry::new(100, 4);
        let permissions = BTreeSet::from([SessionPermission::ReadCurrentImage]);
        let revoked = registry
            .issue("revoked", permissions.clone(), 0)
            .expect("撤销夹具");
        let crashed = registry
            .issue("crashed", permissions.clone(), 0)
            .expect("崩溃夹具");
        let active = registry
            .issue("active", permissions.clone(), 0)
            .expect("活动夹具");

        assert_eq!(registry.revoke(revoked, 10), Ok(()));
        assert_eq!(registry.reclaim_crashed(crashed, 10), Ok(()));
        let reaped = registry.reap_expired(20);

        assert!(reaped.contains(&revoked.id), "撤销是终态，必须从表里清掉");
        assert!(reaped.contains(&crashed.id), "崩溃是终态，必须从表里清掉");
        assert_eq!(registry.len(), 1, "只该留下仍活动的租约");
        assert!(registry.authorizes(active, SessionPermission::ReadCurrentImage, 20));
        assert!(!registry.authorizes(revoked, SessionPermission::ReadCurrentImage, 20));
    }
}
