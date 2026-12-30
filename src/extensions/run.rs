//! 插件调用编排：起进程 → 建管道 → 发请求 → 收响应 → 收尾。
//!
//! 三种任务：
//! - **命令型**（`kind=command`）：拿当前图片路径/参数，回传文本，进结果窗。
//! - **编辑型**（`kind=editor`）：宿主把当前解码档写进共享内存，插件开独立窗口
//!   编辑，回传同尺寸 RGBA（共享内存），宿主套成"已修改"覆盖（另存/还原在插件菜单）。
//!   编辑是交互任务：响应**无超时**（用户画多久都行），取消走插件菜单的「取消」。
//! - **设置型**（manifest 声明 `settings_ui` 才有，见 `run_settings`）：插件自己画设置窗，
//!   同样不设响应超时；回传的 `settings` 由宿主合并落盘。
//!
//! 所有阻塞都发生在后台线程，UI 只通过 `poll` 取结果并弹提示。
//! 正在运行的任务以 manifest id 为键登记在 [`RUNNING`]，右键菜单据此把条目换成
//! 「取消」；超时与取消都会终止进程并打断阻塞中的 accept，不留悬挂线程或句柄。

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::core::action::{self, InputType, ParamValue};
use crate::core::ext::{Capability, Kind, Manifest};
use crate::core::ext_protocol::{ImageRef, Request, Response, Selection};
use crate::core::ext_run::{RunId, RunKind, RunOutcome, RunStage};
use crate::core::oplog::{
    AuditEvent, HostAction, HostActionKind, PluginRunFinished, PluginRunStarted,
};
use crate::core::session::{
    parse_plugin_event, EventSummary, PluginEvent, ResourceLimits, RunEvent, RunEventLog,
    CANCEL_REQUEST_FRAME,
};
use crate::core::viewer::ForPlugin;
use crate::extensions::Extension;
use crate::platform::{job, oplog as audit_log, pipe, process, shared_mem};

type ValidatedArgs = Vec<(String, ParamValue)>;

/// 等插件连上管道的上限。
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);
/// 收到响应后给进程自然退出的时间；到点仍活着就终止。
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// 支持事件帧的插件收到 cancel_request 后回 ACK 的宽限期；超时仍走原有强杀。
const CANCEL_GRACE: Duration = Duration::from_millis(250);
/// 送插件的整图像素上限（8MP ≈ 3200×2500）：**编辑型与命令型共用同一根闸**。
/// 双向共享内存各 32 MB 封顶，鸟瞰重采也只在这一档做。更大的图先放大到原图档再说
/// （UI 会置灰并说明）。
///
/// ★ m166 第一格起命令型也能收像素，所以这条不再只属于"编辑"。名字留着不改
///   是因为它已出现在两份文档与灰项文案的推导里，改一处漏一处就是第二正本。
pub const EDITOR_MAX_PIXELS: u64 = 8_000_000;

/// 这一档整图能不能送插件（**上限判据只有这一处**：编辑型的拦截、命令型的像素分流、
/// 菜单灰项的文案都读它）。以前那三处各写一遍 `w*h <= EDITOR_MAX_PIXELS`——三份"同一个数"，
/// 改闸时必漏一处，最坏的结果是灰项还写着"≤8MP"而闸已经变了数（菜单撒谎）。
///
/// 零宽 / 零高算**不合法**（不是"0 像素当然在上限内"）：编辑型一直当场拒掉空图，
/// 命令型接像素之后必须一样，否则空图会白建一块 0 字节的映射还发出去。
pub fn pixels_within_limit(w: u32, h: u32) -> bool {
    w != 0 && h != 0 && (w as u64) * (h as u64) <= EDITOR_MAX_PIXELS
}

/// 这一次真正送出去的像素 + 它与原图的关系（请求里的 `source` / `sample_step` 就读它）。
pub struct Outgoing {
    pub px: ForPlugin,
    /// 每 N 像素取 1 点；`1` = 原样送出（未抽样）。
    pub step: u32,
}

/// 这次调用该不该送像素、送**哪一份**。
///
/// 判据分三段，顺序不能换：
/// 1. 没声明 `image.read` ⇒ 一律不发（能力最小化，顺手多发点在这条线上就是越权，
///    而且那是一次最多 32 MB 的映射写入）；
/// 2. 整图在 [`EDITOR_MAX_PIXELS`] 内 ⇒ **原样发**，行为与 m166 那天完全一致；
/// 3. 超上限且声明了 [`crate::core::ext::Capability::ImageSampled`] ⇒ 等距**抽样**后发。
///
/// ★ 第 3 段为什么是声明制、而不是对所有命令型放开：条码那类插件在抽样图上窄条被
///   跳掉，结局从"超限"变成"扫不出来"，**比不发给不出更误导的答案**。抽样只对"要分布、
///   不要每个像素"的统计型插件成立，这件事只有插件自己知道。
///
/// ★ 抽样而不是缩放：面积平均会把 0 混成 3、255 混成 252，暗部/高光溢出的计数随之失真；
///   等距抽样只挑不混，每个样本都是原图上真实存在的原始字节。
fn pixels_to_send(
    declared: bool,
    accepts_sampled: bool,
    image: Option<ForPlugin>,
) -> Option<Outgoing> {
    let px = image.filter(|_| declared)?;
    if pixels_within_limit(px.width, px.height) {
        return Some(Outgoing { px, step: 1 });
    }
    if !accepts_sampled {
        return None;
    }
    let step = crate::core::pixels::plugin_sample_step(px.width, px.height, EDITOR_MAX_PIXELS);
    let (w, h, rgba) = crate::core::pixels::sample_strided(&px.rgba, px.width, px.height, step);
    // 抽完没有变小 / 抽出了空图 ⇒ 退回"不发"，不发一块假图。
    if step <= 1
        || w == 0
        || h == 0
        || (w as u64) * (h as u64) >= (px.width as u64) * (px.height as u64)
    {
        return None;
    }
    Some(Outgoing {
        px: ForPlugin {
            width: w,
            height: h,
            rgba: Arc::new(rgba),
            ..px
        },
        step,
    })
}

/// 一次后台调用的产出。
#[derive(Debug, Clone)]
pub enum JobOutput {
    /// 命令型：文本结果（进结果窗）。
    Text {
        text: String,
        /// 协议 v2 的多块输出，**已解码**（图片是 RGBA8）；空 = 旧插件，走文本结果窗。
        /// 解码在插件回包线程做完（M57）：1600 万像素的 PNG 放在 16 ms 那一拍里，
        /// 界面会实打实卡 100–300 ms。
        outputs: Vec<crate::core::ext_protocol::ReadyBlock>,
        /// 有结构化输出但解不开（base64 / PNG 非法）。带着原因回来，UI 据此走
        /// 「输出无法显示」那条老路——以前这一步在 UI 线程上做，错误也在那儿现出。
        output_error: Option<String>,
        /// 插件声明了 `clipboard.write` → 宿主已把文本写进系统剪贴板。
        /// UI 靠它把"复制"按钮换成"已复制"，不让用户对着空按钮猜。
        copied: bool,
        /// 插件声明了 `open.url` 且勾了"解码后直接打开网址" → 交给系统默认浏览器。
        open_url: Option<String>,
        /// 插件声明了 `open.file` 且勾了"解码后直接打开图片" → 字节（宿主落 temp 再开）。
        open_image: Option<(String, Vec<u8>)>,
    },
    /// 设置型：插件自己的设置窗口关掉了，回传的设置已合并落盘。
    ///
    /// 不进结果窗、也不弹提示：窗口开与关都是用户自己看见的事（提示纪律）。
    Settings,
    /// 编辑型：回传的整档 RGBA（尺寸与送入一致；进 viewer 编辑覆盖）。
    ///
    /// `orient` 是**送入那一刻的屏上朝向** `(rot, flip)`，连同纵向镜像 `flip_v`：插件进出两端
    /// 都是"用户看见的那一张"，落地要按这一次冻结值转回源朝向（此刻主窗口可能已经被再转过
    /// 一次，读 `self.rot` 就错了）。与 `flip_v` 一起构成 16 种朝向组合（m388 / C2）。
    Edited {
        path: PathBuf,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        orient: (u8, bool, bool),
    },
}

/// 一次后台调用的结果。`result` 保留给界面/调用方消费载荷或人话错误；
/// 账本、日志与统计只看宿主签发的 [`RunId`] 和闭合的 [`RunOutcome`] / [`RunStage`]。
#[derive(Debug, Clone)]
pub struct JobOutcome {
    /// 宿主为这次调用新发的身份，不复用插件自报的 id / run_key。
    pub run_id: RunId,
    pub kind: RunKind,
    /// 清单里的稳定包 id（账本/宿主动作按它归属）；`plugin` 是展示名。
    pub plugin_id: String,
    pub plugin: String,
    pub id: String,
    /// 编辑型的源文件路径（命令型 None）。
    pub target: Option<PathBuf>,
    /// **发起窗的身份**：取该窗 `Rc<RefCell<Viewer>>` 的地址（`Rc::as_ptr`）。
    ///
    /// 只用于把结果投回发起它的那扇窗（多窗时 A 窗的插件卡不该在 B 窗弹 toast）。
    /// 不解引用、不持有所有权；窗关掉后这个数就只作废，不再有意义。
    /// `0` = 无归属（设置窗发起的调用），由当拍第一扇扫到的窗接手。
    pub origin: usize,
    pub result: Result<JobOutput, Failure>,
    /// 本次结果是否来自被取消的调用：runtime 的 poll 臂据此静默吞掉
    /// 取消结果（不弹失败 toast、不移卡——旧任务被取消是为了给新任务让路）。
    pub cancelled: bool,
    pub outcome: RunOutcome,
    /// 失败停止的阶段；成功为 `None`。
    pub stage: Option<RunStage>,
    /// 从宿主登记这次运行到收尾入队的墙钟毫秒数（含排队/进程退出等待）。
    pub elapsed_ms: u64,
    /// 宿主侧真实事件流（阶段进度、心跳、取消 ACK、终态），不含插件私有协议。
    pub events: Vec<RunEvent>,
    /// 终态摘要；没有终态时为 `None`。
    pub summary: Option<EventSummary>,
}

static JOBS: OnceLock<Mutex<Vec<JobOutcome>>> = OnceLock::new();
static SEQ: AtomicU32 = AtomicU32::new(0);
static RUN_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_run_id() -> RunId {
    RunId(RUN_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1))
}

/// 在跑的一次调用。取消必须能从 UI 线程摸到子进程与 accept worker，
/// 所以它们登记在表里，而不是留在 run_* 的栈上。
struct JobHandle {
    run_id: RunId,
    kind: RunKind,
    started: Instant,
    /// 仅真实入口绑定；单测直接 register 的桩任务没有上下文，不写真实账本。
    audit: OnceLock<RunAuditContext>,
    child: Mutex<Option<process::Child>>,
    /// 正在等插件连上来的管道名（M25）——叫醒那次等待**只**需要它。
    ///
    /// 登记发生在 accept 线程起跑之前；早先存的是线程句柄并用 `CancelSynchronousIo`
    /// 打断，那一招只认"那次同步 I/O 已经在跑"，取消早一拍落地就是 no-op，
    /// 于是 worker 永久阻塞、线程与管道句柄双双滞留。
    accept_pipe: Mutex<Option<String>>,
    /// 进程组兜底：宿主异常退出时内核杀整组子进程（KILL_ON_JOB_CLOSE）。
    job: Mutex<Option<job::Job>>,
    cancelled: AtomicBool,
    /// 取消、超时或传输/协议失败中，谁先被观察到就锁定谁；迟到的事件不能改写结果。
    first_cause: Mutex<Option<RunOutcome>>,
    /// 宿主侧阶段事件流：与既有进程/管道/账本同一运行身份，不另发 RunId。
    events: Mutex<RunEventLog>,
}

#[derive(Debug, Clone)]
struct RunAuditContext {
    run_key: String,
    plugin_id: String,
    version: String,
}

fn emit_audit(event: &AuditEvent) {
    if let Err(e) = audit_log::append(event) {
        log::warn!("[oplog] event={} verdict=degraded err={e}", event.name());
    }
}

/// 记录一个**实际发生**的宿主动作（提交或失败）；调用点必须已完成动作，不预测结果。
pub fn record_host_action(
    run_id: Option<u64>,
    plugin_id: &str,
    action: HostActionKind,
    committed: bool,
    detail: Option<String>,
) {
    emit_audit(&AuditEvent::HostAction(HostAction {
        op_id: audit_log::next_op_id(),
        run_id,
        plugin_id: plugin_id.to_string(),
        action,
        committed,
        detail,
    }));
}

fn begin_run_audit(job: &JobHandle, ext: &Extension) {
    let context = RunAuditContext {
        run_key: ext.run_key.clone(),
        plugin_id: ext.manifest.id.clone(),
        version: ext.manifest.version.clone(),
    };
    let _ = job.audit.set(context.clone());
    emit_audit(&AuditEvent::PluginRunStarted(PluginRunStarted {
        run_id: job.run_id.0,
        run_key: context.run_key,
        plugin_id: context.plugin_id,
        version: context.version,
        kind: job.kind,
        capabilities: ext
            .manifest
            .capabilities
            .iter()
            .map(|c| c.as_str().to_string())
            .collect(),
    }));
}

fn finish_run_audit(
    job: &JobHandle,
    outcome: RunOutcome,
    stage: Option<RunStage>,
    elapsed_ms: u64,
) {
    let Some(context) = job.audit.get() else {
        return;
    };
    emit_audit(&AuditEvent::PluginRunFinished(PluginRunFinished {
        run_id: job.run_id.0,
        run_key: context.run_key.clone(),
        plugin_id: context.plugin_id.clone(),
        version: context.version.clone(),
        kind: job.kind,
        outcome,
        stage,
        elapsed_ms,
    }));
}

impl JobHandle {
    fn claim_outcome(&self, proposed: RunOutcome) -> RunOutcome {
        let mut cause = lock(&self.first_cause);
        *cause.get_or_insert(proposed)
    }

    fn claimed_outcome(&self) -> Option<RunOutcome> {
        *lock(&self.first_cause)
    }
}

static RUNNING: OnceLock<Mutex<HashMap<String, Arc<JobHandle>>>> = OnceLock::new();

fn running() -> &'static Mutex<HashMap<String, Arc<JobHandle>>> {
    RUNNING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 锁中毒恢复成原值：编排路径不值得为一次 panic 整条链路报错。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn run_elapsed_ms(job: &JobHandle) -> u64 {
    job.started.elapsed().as_millis().min(u64::MAX as u128) as u64
}

/// 宿主侧阶段进度：不是插件自报百分比，旧插件一个字节不改也能得到有界进度流。
fn note_progress(job: &JobHandle, completed: u64, total: u64) {
    let _ = lock(&job.events).push(RunEvent::Progress {
        run_id: job.run_id,
        progress: crate::core::session::Progress::from_counts(completed, total),
    });
}

fn note_heartbeat(job: &JobHandle) {
    let elapsed_ms = run_elapsed_ms(job);
    let _ = lock(&job.events).push(RunEvent::Heartbeat {
        run_id: job.run_id,
        elapsed_ms,
    });
}

fn note_cancel_ack(job: &JobHandle) {
    let _ = lock(&job.events).request_cancel(run_elapsed_ms(job));
}

/// 插件事件帧只改事件流，不改既有 outcome/stage；ACK 的 run_id 由宿主重写。
fn note_plugin_event(job: &JobHandle, event: PluginEvent) {
    let event = match event {
        PluginEvent::Progress(progress) => RunEvent::PluginProgress {
            run_id: job.run_id,
            progress,
        },
        PluginEvent::Heartbeat { elapsed_ms } => RunEvent::Heartbeat {
            run_id: job.run_id,
            elapsed_ms,
        },
        PluginEvent::CancelAck(ack) => RunEvent::CancelAck {
            run_id: job.run_id,
            ack: crate::core::session::CancelAck {
                run_id: job.run_id,
                accepted: ack.accepted,
                reject: ack.reject,
            },
        },
    };
    let _ = lock(&job.events).push(event);
}

/// 同一插件同时只允许一个实例：管道名带序号本可并存，但「菜单条目变取消」
/// 以 id 为键，并存会把 UI 状态搞乱。
fn register(id: &str, kind: RunKind) -> Result<Arc<JobHandle>, String> {
    let mut g = lock(running());
    if g.contains_key(id) {
        return Err(format!("插件 {id} 正在运行，请等它结束或先取消"));
    }
    let run_id = next_run_id();
    let job = Arc::new(JobHandle {
        run_id,
        kind,
        started: Instant::now(),
        audit: OnceLock::new(),
        child: Mutex::new(None),
        accept_pipe: Mutex::new(None),
        job: Mutex::new(None),
        cancelled: AtomicBool::new(false),
        first_cause: Mutex::new(None),
        events: Mutex::new(RunEventLog::new(run_id, kind, 0, ResourceLimits::default())),
    });
    g.insert(id.to_string(), job.clone());
    Ok(job)
}

fn deregister(id: &str, job: &Arc<JobHandle>) {
    let mut g = lock(running());
    // 取消允许立即重启：旧任务迟到的收尾只能摘掉自己的登记。
    if g.get(id).is_some_and(|current| Arc::ptr_eq(current, job)) {
        g.remove(id);
    }
}

/// 某个插件是否正在运行（右键菜单据此把条目换成「取消」）。
pub fn is_running(id: &str) -> bool {
    lock(running()).contains_key(id)
}

fn kill_child(job: &JobHandle) {
    if let Some(c) = lock(&job.child).as_mut() {
        // terminate 幂等；取消过的收尾再走一遍无害。
        let _ = c.terminate();
    }
    // Job 一起终结：孙进程（插件自己 spawn 的）也一并带走。
    if let Some(j) = lock(&job.job).as_ref() {
        j.terminate();
    }
}

fn cancelled(job: &JobHandle) -> bool {
    job.cancelled.load(Ordering::SeqCst)
}

/// 叫醒可能挂在 accept 上的那次等待（M25）：拿登记过的管道名自连一次。
/// 名字取走即清，所以重复取消不会连着开两次自连；没有登记 = 根本没在等连接。
fn wake_accept(job: &JobHandle) -> bool {
    let Some(name) = lock(&job.accept_pipe).take() else {
        return false;
    };
    if !pipe::wake_accept(&name) {
        // 连不上 = 实例已经不在了（worker 早已返回），不是故障，只留一行取证。
        log::debug!("[plugin-accept] pipe={name} verdict=already-gone");
    }
    true
}

/// 用户取消：置停止位 → 顶开 accept 等待 → 给事件帧插件一个 ACK 宽限期。
/// 没进响应阶段的旧任务仍立即收尸；宽限期到点无条件强杀，绝不无限等待。
pub fn cancel(id: &str) -> bool {
    let Some(job) = lock(running()).remove(id) else {
        return false;
    };
    let waiting_accept = lock(&job.accept_pipe).is_some();
    // 先锁定取消原因再置位：超时线程若已先认领 Timeout，后到的取消不能把它改写成用户取消。
    job.claim_outcome(RunOutcome::Cancelled);
    job.cancelled.store(true, Ordering::SeqCst);
    note_cancel_ack(&job);
    wake_accept(&job);
    if waiting_accept {
        kill_child(&job);
        return true;
    }
    let watchdog = job.clone();
    let _ = std::thread::Builder::new()
        .name("rupix-cancel-grace".to_string())
        .spawn(move || {
            std::thread::sleep(CANCEL_GRACE);
            kill_child(&watchdog);
        });
    true
}

/// 三振计数（同 id 连续运行期失败）；成功清零，用户取消不动它。
static STRIKES: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
/// 达到三振、等 runtime 拿去写 `extensions_isolated` 的队列。
static ISOLATIONS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

/// 连续失败几次后隔离。三次 = 每次都能容忍网络抖动/偶发失败，连续三次
/// 则几乎必然是坏包（安装损坏/依赖缺失），继续让用户反复点只会反复看到同样的错。
pub const STRIKE_LIMIT: u32 = 3;

fn strikes() -> &'static Mutex<HashMap<String, u32>> {
    STRIKES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn isolations() -> &'static Mutex<Vec<String>> {
    ISOLATIONS.get_or_init(|| Mutex::new(Vec::new()))
}

/// 记一次结果：成功清零；取消不计；其余累计，达到 [`STRIKE_LIMIT`] 推入隔离队列。
/// 返回 = 本次是否触发隔离。
/// 一次调用的失败，带一条**要不要记账**的位。
///
/// ★ 为什么失败要分类：插件按协议回 `ok:false`（"这图我不处理 / 没有整图"）是**正常答复**，
///   它的设计就是拒绝，宿主却把它和"崩溃、超时、协议坏"一起记三振，于是连点三次就把一枚
///   完全健康的插件推进隔离队列——2026-11-07 真机报障的正是这个。`strike=false` 的那一类
///   只出提示，不动隔离计数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    pub strike: bool,
    pub outcome: RunOutcome,
    pub stage: RunStage,
}

impl Failure {
    fn new(outcome: RunOutcome, stage: RunStage, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            strike: true,
            outcome,
            stage,
        }
    }

    fn cancelled(stage: RunStage) -> Self {
        Self {
            text: "已取消".into(),
            strike: false,
            outcome: RunOutcome::Cancelled,
            stage,
        }
    }

    /// 插件自己的答复（`ok:false`）：说清楚，但不算它坏。
    fn reported(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            strike: false,
            outcome: RunOutcome::PluginReportedFailure,
            stage: RunStage::ValidateResponse,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self::new(RunOutcome::HostError, RunStage::Unknown, text)
    }
}

impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        Self::new(RunOutcome::HostError, RunStage::Unknown, text)
    }
}

/// 记一次结果。`counts=false` 的那类失败**不进三振计数**（插件按协议拒绝，不是它坏了）。
fn record_outcome(id: &str, ok: bool, cancelled: bool, counts: bool) -> bool {
    if ok {
        lock(strikes()).insert(id.to_string(), 0);
        return false;
    }
    if cancelled || !counts {
        return false;
    }
    let n = {
        let mut g = lock(strikes());
        let n = g.entry(id.to_string()).and_modify(|c| *c += 1).or_insert(1);
        *n
    };
    if n >= STRIKE_LIMIT {
        lock(isolations()).push(id.to_string());
        lock(strikes()).remove(id);
        return true;
    }
    false
}

/// runtime 每轮取走刚触发隔离的插件 id（写 `extensions_isolated` + 提示）。
pub fn take_isolations() -> Vec<String> {
    std::mem::take(&mut *lock(isolations()))
}

/// 启动前的公共门禁：启停/隔离/版本/入口 + 能力最小化的图片入口检查。
///
/// 2026-10-29 用户口径：**安装即视为同意**，不再有首用授权检查。
/// GUI 入口也读同一份动作契约：声明了 session / 未实现资源类型的动作不再偷偷开进程。
/// 老插件没有 `actions`，这里就是空操作，菜单与热键行为逐字不变。
fn declared_action_gate(ext: &Extension) -> Result<(), String> {
    for spec in action::declared_actions(&ext.manifest.id, ext.command_id.as_deref()) {
        if let Some(reason) = action::unsupported_reason(&spec) {
            return Err(format!("动作 `{}` 当前不可执行：{reason}", spec.id));
        }
    }
    Ok(())
}

fn gate(ext: &Extension, wants_image: bool) -> Result<(), String> {
    if !ext.enabled {
        return Err(format!("插件 {} 已停用", ext.manifest.id));
    }
    if ext.isolated {
        return Err(format!(
            "插件 {} 连续失败已隔离，请到设置→插件里解除",
            ext.manifest.name
        ));
    }
    if ext.blocked {
        return Err(format!(
            "插件 {} 需要宿主 {} 及以上",
            ext.manifest.name, ext.manifest.min_host
        ));
    }
    if !ext.dir.join(&ext.manifest.entry).is_file() {
        return Err(format!(
            "插件入口不存在：{}",
            ext.dir.join(&ext.manifest.entry).display()
        ));
    }
    // 能力最小化（docs/扩展体系.md §四）：宿主只为声明过的能力开入口，
    // 未声明 image.read 的插件拿不到图片路径/共享内存。
    if wants_image && !ext.manifest.has_capability(Capability::ImageRead) {
        return Err(format!(
            "插件 {} 未声明 image.read，不提供图片入口",
            ext.manifest.name
        ));
    }
    Ok(())
}

/// 一行定论：这次到底发没发像素、发了多少、为什么没发。
///
/// ★ 这是上一轮查案的直接产物：日志里只剩一句「插件连续失败 3 次，已推入隔离队列」，
///   而"像素根本没发"这件事**没有任何一行记录**——最后只能靠时间线反推。有了这一行，
///   下一次同类问题在日志的第一眼就能分清「没声明 / 没图 / 超闸没接抽样」。
fn log_pixels(
    id: &str,
    declared: bool,
    accepts_sampled: bool,
    had_image: bool,
    out: Option<&Outgoing>,
) {
    match out {
        Some(o) => log::info!(
            "[plugin-pixels] id={id} sent={}x{} step={} source={}x{}",
            o.px.width,
            o.px.height,
            o.step,
            o.px.natural.0,
            o.px.natural.1
        ),
        None => {
            let reason = if !declared {
                "no-read"
            } else if !had_image {
                "no-image"
            } else {
                "over-cap"
            };
            log::info!(
                "[plugin-pixels] id={id} sent=none reason={reason} \
                 declared={declared} accepts_sampled={accepts_sampled}"
            );
        }
    }
}

/// 在后台启动一次命令插件调用。立即返回，结果用 `poll` 取。
///
/// `image` 是**屏上朝向**的当前整图（`Viewer::whole_image_for_plugin` 那一家的返回值，
/// 类型见 [`ForPlugin`]）：声明了 `image.read` 的**命令型**插件从此也能收到像素，不必自己
/// 再去解文件——这正对应用户那句"只要能解开的都能体检 / 都能扫码"。拿不到整图（切片态）
/// 或超过 [`EDITOR_MAX_PIXELS`] 时**照旧只发路径**：老插件的行为因此是子集，不会突然变坏。
pub fn start_command(
    ext: Extension,
    image_path: Option<PathBuf>,
    selection: Option<Selection>,
    image: Option<ForPlugin>,
    origin: usize,
) -> Result<(), String> {
    if ext.manifest.kind != Kind::Command {
        return Err("该插件不是命令型".into());
    }
    declared_action_gate(&ext)?;
    gate(&ext, image_path.is_some())?;
    // 能力最小化 + 上限 + 抽样：判据全在 `pixels_to_send`，不在 UI 再抄一遍。
    let declared = ext.manifest.has_capability(Capability::ImageRead);
    let accepts_sampled = ext.manifest.has_capability(Capability::ImageSampled);
    let had_image = image.is_some();
    let image = pixels_to_send(declared, accepts_sampled, image);
    log_pixels(
        &ext.manifest.id,
        declared,
        accepts_sampled,
        had_image,
        image.as_ref(),
    );
    let job = register(&ext.run_key, RunKind::Command)?;
    begin_run_audit(&job, &ext);
    let name = ext.display_name.clone();
    let id = ext.run_key.clone();
    let package_id = ext.manifest.id.clone();
    let target = image_path.clone();
    let cleanup_job = job.clone();
    let cleanup_id = id.clone();
    std::thread::Builder::new()
        .spawn(move || {
            let result = run_command(&ext, image_path, selection, image, &job, true);
            finish(&id, &package_id, name, &job, target, origin, result);
        })
        .map_err(|e| {
            deregister(&cleanup_id, &cleanup_job);
            let elapsed_ms = cleanup_job
                .started
                .elapsed()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            finish_run_audit(
                &cleanup_job,
                RunOutcome::HostError,
                Some(RunStage::Launch),
                elapsed_ms,
            );
            format!("启动插件任务线程失败：{e}")
        })?;
    Ok(())
}

/// 内置事件 provider 的一次真实子进程运行：结果、事件流与终态摘要一并交出。
#[derive(Debug, Clone)]
pub struct BuiltinProviderRun {
    pub result: Result<JobOutput, Failure>,
    pub events: Vec<RunEvent>,
    pub summary: Option<EventSummary>,
    pub run_key: String,
}

/// 用当前 exe 作为真子进程跑内置事件 provider，验证多帧协议而不依赖插件仓。
pub fn run_builtin_event_provider(
    scenario: &str,
    _cancel_after_ms: Option<u64>,
) -> BuiltinProviderRun {
    let run_key = format!("rupix.event-provider:{scenario}");
    let extension = match builtin_event_provider_extension(scenario) {
        Ok(ext) => ext,
        Err(failure) => {
            return BuiltinProviderRun {
                result: Err(failure),
                events: Vec::new(),
                summary: None,
                run_key,
            }
        }
    };
    if scenario == "multi_cancel" {
        let cancel_key = run_key.clone();
        let _ = std::thread::Builder::new()
            .name("rupix-event-provider-cancel".to_string())
            .spawn(move || {
                // 等宿主真看到第一帧进度再取消，确保走多帧 ACK 路径而不是 accept 期强杀。
                for _ in 0..200 {
                    if run_progress_percent(&cancel_key).is_some_and(|percent| percent >= 20) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = cancel(&cancel_key);
            });
    }
    let (result, events, summary) = run_command_headless_with_events(&extension, None, None, None);
    BuiltinProviderRun {
        result,
        events,
        summary,
        run_key,
    }
}

fn builtin_event_provider_extension(scenario: &str) -> Result<Extension, Failure> {
    let fail = |detail: String| Failure::new(RunOutcome::HostError, RunStage::PrepareInput, detail);
    let current = std::env::current_exe().map_err(|e| fail(format!("取不到当前 exe：{e}")))?;
    // 集成测试里 current_exe 是 test harness；真 provider 必须是同批构建出的 rupix.exe。
    let exe_name = format!("rupix{}", std::env::consts::EXE_SUFFIX);
    let exe = current
        .parent()
        .and_then(std::path::Path::parent)
        .map(|release| release.join(&exe_name))
        .filter(|candidate| candidate.is_file())
        .unwrap_or(current);
    let dir = exe
        .parent()
        .ok_or_else(|| fail("当前 exe 没有父目录".into()))?;
    let entry = exe
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| fail("当前 exe 名不是 UTF-8".into()))?;
    let manifest_text = format!(
        r#"{{"schema":1,"id":"rupix.event-provider","name":"Event Provider",
            "version":"1.0.0","protocol":2,"min_host":"0.1.0","kind":"command",
            "entry":"{entry}","args":["--event-provider"],"capabilities":[],
            "platforms":["windows-x64"]}}"#
    );
    let mut manifest = crate::core::ext::Manifest::parse(&manifest_text)
        .map_err(|e| fail(format!("内置 provider 清单非法：{e}")))?;
    manifest.args.push(scenario.to_string());
    Ok(Extension {
        manifest,
        dir: dir.to_path_buf(),
        enabled: true,
        blocked: false,
        isolated: false,
        command_id: None,
        display_name: "Event Provider".to_string(),
        package_name: "Event Provider".to_string(),
        run_key: format!("rupix.event-provider:{scenario}"),
    })
}

/// 只给可靠性测试使用的故障插件运行结果：终态事件、摘要与失败原因同源返回。
#[derive(Debug, Clone)]
pub struct FaultPluginRun {
    pub result: Result<JobOutput, Failure>,
    pub events: Vec<RunEvent>,
    pub summary: Option<EventSummary>,
    pub run_key: String,
}

/// 用 `examples/fault_plugin.exe` 跑一次真实子进程故障场景，走与正式插件相同的
/// 进程、管道、Job 和账本链路；`timeout_ms` 由调用方给短值，保证红灯可复跑。
pub fn run_fault_plugin(
    entry: &Path,
    scenario: &str,
    timeout_ms: u64,
    run_key: &str,
) -> FaultPluginRun {
    let failure =
        |detail: String| Failure::new(RunOutcome::HostError, RunStage::PrepareInput, detail);
    let dir = entry
        .parent()
        .ok_or_else(|| failure("故障插件入口缺少父目录".to_string()));
    let dir = match dir {
        Ok(d) => d,
        Err(e) => {
            return FaultPluginRun {
                result: Err(e),
                events: Vec::new(),
                summary: None,
                run_key: run_key.to_string(),
            }
        }
    };
    let exe_name = match entry
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| failure("故障插件入口名不是 UTF-8".to_string()))
    {
        Ok(name) => name,
        Err(e) => {
            return FaultPluginRun {
                result: Err(e),
                events: Vec::new(),
                summary: None,
                run_key: run_key.to_string(),
            }
        }
    };
    let manifest_text = format!(
        r#"{{"schema":1,"id":"{run_key}","name":"Fault Plugin","version":"1.0.0","protocol":2,"min_host":"0.1.0","kind":"command","entry":"{exe_name}","args":["{scenario}"],"capabilities":[],"platforms":["windows-x64"],"timeout_ms":{timeout_ms}}}"#
    );
    let extension = match Manifest::parse(&manifest_text) {
        Ok(manifest) => Extension {
            manifest,
            dir: dir.to_path_buf(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: "Fault Plugin".to_string(),
            package_name: "Fault Plugin".to_string(),
            run_key: run_key.to_string(),
        },
        Err(e) => {
            return FaultPluginRun {
                result: Err(failure(format!("故障插件清单非法：{e}"))),
                events: Vec::new(),
                summary: None,
                run_key: run_key.to_string(),
            }
        }
    };
    let (result, events, summary) = run_command_headless_with_events(&extension, None, None, None);
    FaultPluginRun {
        result,
        events,
        summary,
        run_key: run_key.to_string(),
    }
}

/// 供内置取消测试器观察进度是否已到宿主，避免过早取消退化成 accept 期强杀。
pub fn run_progress_percent(id: &str) -> Option<u8> {
    let jobs = lock(running());
    let job = jobs.get(id)?;
    let events = lock(&job.events);
    let mut percent = None;
    for event in events.events() {
        if let RunEvent::Progress { progress, .. } = event {
            percent = Some(progress.percent());
        }
    }
    percent
}

/// 无头同步执行一枚命令型插件：共用真实进程/管道/共享内存与账本，结果直接返回给调用方，
/// 不进 UI 结果队列；剪贴板、设置写回、打开文件等桌面副作用一律不执行。
pub fn run_command_headless(
    ext: &Extension,
    image_path: Option<PathBuf>,
    selection: Option<Selection>,
    image: Option<ForPlugin>,
) -> Result<JobOutput, Failure> {
    let (result, _, _) = run_command_headless_with_events(ext, image_path, selection, image);
    result
}

/// 与 [`run_command_headless`] 同一条真实进程链路，但把宿主事件流一并交给调用方。
/// 即使运行失败也交出事件与摘要，便于取消/超时诊断不丢证据。
pub(crate) fn run_command_headless_with_events(
    ext: &Extension,
    image_path: Option<PathBuf>,
    selection: Option<Selection>,
    image: Option<ForPlugin>,
) -> (
    Result<JobOutput, Failure>,
    Vec<RunEvent>,
    Option<EventSummary>,
) {
    let empty = || (Vec::new(), None);
    if ext.manifest.kind != Kind::Command {
        return (
            Err(Failure::new(
                RunOutcome::HostError,
                RunStage::PrepareInput,
                "无头执行当前只支持 command 型插件",
            )),
            Vec::new(),
            None,
        );
    }
    let gate_result = gate(ext, image_path.is_some())
        .map_err(|e| Failure::new(RunOutcome::HostError, RunStage::PrepareInput, e));
    let gate_failure = gate_result.err();
    if let Some(failure) = gate_failure {
        let (events, summary) = empty();
        return (Err(failure), events, summary);
    }
    let declared = ext.manifest.has_capability(Capability::ImageRead);
    let accepts_sampled = ext.manifest.has_capability(Capability::ImageSampled);
    let image = pixels_to_send(declared, accepts_sampled, image);
    let job = match register(&ext.run_key, RunKind::Command) {
        Ok(job) => job,
        Err(e) => {
            let (events, summary) = empty();
            return (
                Err(Failure::new(
                    RunOutcome::HostError,
                    RunStage::PrepareInput,
                    e,
                )),
                events,
                summary,
            );
        }
    };
    begin_run_audit(&job, ext);
    let result = run_command(ext, image_path, selection, image, &job, false);
    deregister(&ext.run_key, &job);
    let elapsed_ms = run_elapsed_ms(&job);
    let outcome = match &result {
        Ok(_) => RunOutcome::Succeeded,
        Err(f) => job.claim_outcome(f.outcome),
    };
    let stage = result.as_ref().err().map(|f| f.stage);
    let (events, summary) = {
        let mut log = lock(&job.events);
        let _ = log.push(RunEvent::Terminal {
            run_id: job.run_id,
            outcome,
            stage,
            elapsed_ms,
        });
        (
            log.events().copied().collect(),
            EventSummary::from_log(&log),
        )
    };
    finish_run_audit(&job, outcome, stage, elapsed_ms);
    (result, events, summary)
}

/// 动作执行/校验失败的稳定机器可读错误；`code` 与 CLI JSON 的 `error.code` 同值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDispatchError {
    pub code: &'static str,
    pub message: String,
}

impl ActionDispatchError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_request",
            message: message.into(),
        }
    }

    fn unsupported(message: impl Into<String>) -> Self {
        Self {
            code: "unsupported",
            message: message.into(),
        }
    }

    /// 运行期失败沿用 [`RunOutcome`] 的闭合词汇，不新造一套分叉。
    pub fn from_failure(failure: &Failure) -> Self {
        let code = match failure.outcome {
            RunOutcome::Succeeded => "host_error",
            RunOutcome::PluginReportedFailure => "rejected",
            RunOutcome::ProtocolError => "protocol_error",
            RunOutcome::TransportError => "transport_error",
            RunOutcome::Timeout => "timeout",
            RunOutcome::Cancelled => "cancelled",
            RunOutcome::PayloadRejected => "payload_rejected",
            RunOutcome::HostError => "host_error",
        };
        Self {
            code,
            message: failure.text.clone(),
        }
    }
}

impl From<String> for ActionDispatchError {
    fn from(message: String) -> Self {
        Self::invalid(message)
    }
}

/// 一条可发现、可校验、可执行的动作绑定。
#[derive(Debug, Clone)]
pub struct ActionBinding {
    pub spec: action::ActionSpec,
    /// 承载这条动作的已安装插件条目；执行时复用它的 run_key / 进程 / 账本。
    pub extension: Extension,
    /// 无 `actions` 声明时由 run_key 自动生成的兼容动作。
    pub legacy: bool,
    /// 可解析但当前执行器不支持（session / 未实现的资源类型 / 非命令型）。
    pub supported: bool,
    pub unsupported_reason: Option<String>,
}

/// 已安装插件的动作注册表：GUI 菜单、CLI、未来 MCP 都从这里查同一份契约。
#[derive(Debug, Clone)]
pub struct ActionRegistry {
    bindings: Vec<ActionBinding>,
}

impl ActionRegistry {
    /// 从当前已发现插件构建。显式声明优先；没有声明的命令补一条 legacy 动作。
    pub fn build(exts: &[Extension]) -> Self {
        let mut bindings = Vec::new();
        for ext in exts {
            let declared = action::declared_actions(&ext.manifest.id, ext.command_id.as_deref());
            if declared.is_empty() {
                if ext.manifest.kind == Kind::Command {
                    let spec = action::legacy_action(&ext.run_key, &ext.display_name);
                    bindings.push(ActionBinding {
                        spec,
                        extension: ext.clone(),
                        legacy: true,
                        supported: true,
                        unsupported_reason: None,
                    });
                }
                continue;
            }
            for spec in declared {
                let mut reason = action::unsupported_reason(&spec).map(str::to_string);
                if ext.manifest.kind != Kind::Command {
                    reason = Some("当前只从命令行执行 command 型动作，editor 仍走 GUI".into());
                }
                bindings.push(ActionBinding {
                    spec,
                    extension: ext.clone(),
                    legacy: false,
                    supported: reason.is_none(),
                    unsupported_reason: reason,
                });
            }
        }
        bindings.sort_by(|a, b| a.spec.id.cmp(&b.spec.id));
        Self { bindings }
    }

    pub fn bindings(&self) -> &[ActionBinding] {
        &self.bindings
    }

    /// 动作 id 优先；legacy 动作还认 run_key 与唯一匹配的包 id（旧 `--run-plugin` 口径）。
    pub fn lookup(&self, id: &str) -> Result<&ActionBinding, ActionDispatchError> {
        if let Some(binding) = self.bindings.iter().find(|b| b.spec.id == id) {
            return Ok(binding);
        }
        if let Some(binding) = self
            .bindings
            .iter()
            .find(|b| b.legacy && b.extension.run_key == id)
        {
            return Ok(binding);
        }
        let by_package: Vec<_> = self
            .bindings
            .iter()
            .filter(|b| b.legacy && b.extension.manifest.id == id)
            .collect();
        match by_package.len() {
            0 => Err(ActionDispatchError {
                code: "not_found",
                message: format!("未找到已安装插件动作：{id}"),
            }),
            1 => Ok(by_package[0]),
            _ => Err(ActionDispatchError {
                code: "ambiguous",
                message: format!("插件 id「{id}」含多个命令，请用 run_key 或完整 action id"),
            }),
        }
    }

    /// 查表 + 参数校验；不启动进程，UI 与 CLI 可用同一入口先做只读判断。
    pub fn validate(
        &self,
        id: &str,
        args: &[(String, String)],
    ) -> Result<(&ActionBinding, ValidatedArgs), ActionDispatchError> {
        let binding = self.lookup(id)?;
        if !binding.supported {
            return Err(ActionDispatchError::unsupported(
                binding
                    .unsupported_reason
                    .clone()
                    .unwrap_or_else(|| "该动作当前不受支持".into()),
            ));
        }
        let values = action::validate_args(&binding.spec, args)?;
        Ok((binding, values))
    }

    /// 统一执行入口：校验通过后复用 `run_command_headless` 的真实进程与账本，
    /// 不另起执行器、不写剪贴板/设置/外部文件。
    ///
    /// **当前无调用方**（m421 G2 调用图）：上一句是预留口径——现役链路没有经过这个
    /// 封装；保留给"程序化/无窗执行"接线，接上之前别以为它已在跑。
    pub fn execute_once(
        &self,
        id: &str,
        args: &[(String, String)],
        image_path: Option<PathBuf>,
        image: Option<ForPlugin>,
    ) -> Result<ActionInvocation, ActionDispatchError> {
        let (binding, values) = self.validate(id, args)?;
        for input in &binding.spec.inputs {
            if input.ty == InputType::ImageRgba8 && input.required && image_path.is_none() {
                return Err(ActionDispatchError::invalid(format!(
                    "动作 `{}` 需要图片输入 `{}`",
                    binding.spec.id, input.name
                )));
            }
        }
        let output = run_command_headless(&binding.extension, image_path, None, image)
            .map_err(|f| ActionDispatchError::from_failure(&f))?;
        Ok(ActionInvocation {
            binding: binding.clone(),
            values,
            output,
        })
    }

    /// 与 [`Self::execute_once`] 同一条校验与真实进程链路，另外交出宿主事件流与终态摘要。
    pub fn execute_once_with_events(
        &self,
        id: &str,
        args: &[(String, String)],
        image_path: Option<PathBuf>,
        image: Option<ForPlugin>,
    ) -> Result<(ActionInvocation, Vec<RunEvent>, Option<EventSummary>), ActionDispatchError> {
        let (binding, values) = self.validate(id, args)?;
        for input in &binding.spec.inputs {
            if input.ty == InputType::ImageRgba8 && input.required && image_path.is_none() {
                return Err(ActionDispatchError::invalid(format!(
                    "动作 `{}` 需要图片输入 `{}`",
                    binding.spec.id, input.name
                )));
            }
        }
        let (output_result, events, summary) =
            run_command_headless_with_events(&binding.extension, image_path, None, image);
        let output =
            output_result.map_err(|failure| ActionDispatchError::from_failure(&failure))?;
        Ok((
            ActionInvocation {
                binding: binding.clone(),
                values,
                output,
            },
            events,
            summary,
        ))
    }
}

/// 一次统一动作执行的产物：动作契约 + 既有 `JobOutput`（不新造结果格式）。
#[derive(Debug, Clone)]
pub struct ActionInvocation {
    pub binding: ActionBinding,
    /// 已按 schema 校验过的本次参数快照。
    pub values: Vec<(String, ParamValue)>,
    pub output: JobOutput,
}

/// 在后台启动一次编辑型插件调用。立即返回，结果用 `poll` 取。
///
/// 送的是 [`ForPlugin`]——**屏上朝向**的整图（`Viewer::whole_image_for_plugin` 那一份）：
/// 回传必须同尺寸，落地按里面冻结的 `orient` 转回源朝向再套成编辑覆盖（理由见
/// [`JobOutput::Edited`]）。命令型走的是**同一个类型、同一根闸**（[`pixels_within_limit`]），
/// 两型不该各有一套"什么算能送"的判据。
pub fn start_editor(ext: Extension, image: ForPlugin, origin: usize) -> Result<(), String> {
    if ext.manifest.kind != Kind::Editor {
        return Err("该插件不是编辑型".into());
    }
    declared_action_gate(&ext)?;
    gate(&ext, true)?;
    if !ext.manifest.has_capability(Capability::ImageWrite) {
        return Err(format!(
            "编辑型插件 {} 未声明 image.write，宿主不接收回写",
            ext.manifest.name
        ));
    }
    if !pixels_within_limit(image.width, image.height) {
        return Err(format!(
            "图片超出编辑档上限（{} MP）",
            EDITOR_MAX_PIXELS / 1_000_000
        ));
    }
    let job = register(&ext.run_key, RunKind::Editor)?;
    begin_run_audit(&job, &ext);
    let name = ext.display_name.clone();
    let id = ext.run_key.clone();
    let package_id = ext.manifest.id.clone();
    let cleanup_job = job.clone();
    let cleanup_id = id.clone();
    std::thread::Builder::new()
        .spawn(move || {
            // `finish` 要报的是"哪张图的编辑落地了"，路径先摘出来（`image` 整个进 `run_editor`）。
            let target = image.path.clone();
            let result = run_editor(&ext, image, &job);
            finish(&id, &package_id, name, &job, Some(target), origin, result);
        })
        .map_err(|e| {
            deregister(&cleanup_id, &cleanup_job);
            let elapsed_ms = cleanup_job
                .started
                .elapsed()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            finish_run_audit(
                &cleanup_job,
                RunOutcome::HostError,
                Some(RunStage::Launch),
                elapsed_ms,
            );
            format!("启动插件任务线程失败：{e}")
        })?;
    Ok(())
}

/// 在后台拉起某插件的**设置窗口**（manifest 声明 `settings_ui` 才有）。
///
/// 为什么复用管道而不是另开协议形态：设置窗口就是插件的另一条 `action`，
/// 启动参数、PID 校验、能力下发、设置合并落盘全走同一条路——旧插件永远收不到
/// 这条 action（宿主只对声明者发），因此不必 bump `protocol`。
pub fn start_settings(ext: Extension) -> Result<(), String> {
    if !ext.manifest.settings_ui {
        return Err(format!("插件 {} 没有提供设置界面", ext.manifest.name));
    }
    gate(&ext, false)?;
    let job = register(&ext.run_key, RunKind::Settings)?;
    begin_run_audit(&job, &ext);
    let name = ext.display_name.clone();
    let id = ext.run_key.clone();
    let package_id = ext.manifest.id.clone();
    let cleanup_job = job.clone();
    let cleanup_id = id.clone();
    std::thread::Builder::new()
        .spawn(move || {
            let result = run_settings(&ext, &job);
            // 设置窗不属于任何看图窗：`origin = 0` 走「当拍第一扇接手」的广播口径。
            finish(&id, &package_id, name, &job, None, 0, result);
        })
        .map_err(|e| {
            deregister(&cleanup_id, &cleanup_job);
            let elapsed_ms = cleanup_job
                .started
                .elapsed()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            finish_run_audit(
                &cleanup_job,
                RunOutcome::HostError,
                Some(RunStage::Launch),
                elapsed_ms,
            );
            format!("启动插件任务线程失败：{e}")
        })?;
    Ok(())
}

/// 统一收尾：摘运行标记 → 记三振 → 交结果（顺序不能乱：错误提示出现时，
/// 菜单应已回到「运行」；隔离提示出现时，运行标记必须已摘）。
fn finish(
    id: &str,
    package_id: &str,
    name: String,
    job: &Arc<JobHandle>,
    target: Option<PathBuf>,
    origin: usize,
    result: Result<JobOutput, Failure>,
) {
    deregister(id, job);
    let elapsed_ms = job.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let (outcome, stage) = match &result {
        Ok(_) if job.claimed_outcome() == Some(RunOutcome::Cancelled) => {
            (RunOutcome::Cancelled, None)
        }
        Ok(_) => (RunOutcome::Succeeded, None),
        Err(f) => (job.claim_outcome(f.outcome), Some(f.stage)),
    };
    // 只认最终胜出的原因：超时后迟到的取消不能把本次结果从超时改写成取消。
    let was_cancelled = outcome == RunOutcome::Cancelled;
    let (events, summary) = {
        let mut log = lock(&job.events);
        let _ = log.push(RunEvent::Terminal {
            run_id: job.run_id,
            outcome,
            stage,
            elapsed_ms,
        });
        (
            log.events().copied().collect(),
            EventSummary::from_log(&log),
        )
    };
    finish_run_audit(job, outcome, stage, elapsed_ms);
    let counts = result.as_ref().err().map(|f| f.strike).unwrap_or(false);
    // 三振按**包 id** 记：同一包任一命令连续失败都是包坏了，整包隔离。
    let isolated_now = record_outcome(package_id, result.is_ok(), was_cancelled, counts);
    if isolated_now {
        log::warn!(
            "插件 {package_id} 连续失败 {} 次，已推入隔离队列",
            STRIKE_LIMIT
        );
    }
    if let Err(f) = &result {
        log::warn!(
            "插件 {package_id} 调用失败（{}，run_id={} outcome={} stage={} elapsed_ms={}）：{}",
            if f.strike {
                "计入隔离"
            } else {
                "设计内拒绝，不记账"
            },
            job.run_id.0,
            outcome.as_str(),
            f.stage.as_str(),
            elapsed_ms,
            f.text
        );
    }
    let mut q = lock(JOBS.get_or_init(|| Mutex::new(Vec::new())));
    // 上限兜底：结果只由发起窗取走，窗关了它就没人领——不放上限会一直攒。
    // 64 条远超任何真实并发量（每窗同时在跑的插件调用是个位数）。
    const MAX_PENDING: usize = 64;
    if q.len() >= MAX_PENDING {
        let drop_n = q.len() + 1 - MAX_PENDING;
        log::warn!("插件结果队列堆积，丢弃最旧 {drop_n} 条");
        q.drain(..drop_n);
    }
    q.push(JobOutcome {
        run_id: job.run_id,
        kind: job.kind,
        plugin_id: job
            .audit
            .get()
            .map(|c| c.plugin_id.clone())
            .unwrap_or_else(|| package_id.to_string()),
        plugin: name,
        id: id.to_string(),
        target,
        origin,
        result,
        // 与三振同一个取消位口径：用户取消过的调用如实记账，
        // runtime 对它静默（不 toast、不移卡）。
        cancelled: was_cancelled,
        outcome,
        stage,
        elapsed_ms,
        events,
        summary,
    });
}

/// UI 侧每帧/每 tick 调用：取走已完成的结果（不阻塞）。
pub fn poll() -> Vec<JobOutcome> {
    let Some(q) = JOBS.get() else {
        return Vec::new();
    };
    let Ok(mut q) = q.lock() else {
        return Vec::new();
    };
    std::mem::take(&mut *q)
}

/// **按窗取结果**：只取走属于 `origin` 的，以及 `origin == 0` 的广播项。
///
/// 为什么必须按窗：插件回执只在**活动窗**的 `global_tick` 里收（见
/// `runtime::WinRt::global_tick` 的调用点），而 `poll` 是 `mem::take` 全局队列。
/// 于是「A 窗发起的插件、用户切到 B 窗」时，B 会把 A 的结果一并取走，再拿去和
/// **B 自己的** `current_plugin_path` 比——判成"图片已切换"弹一条错 toast，
/// 而 A 永远看不到自己的结果。按发起窗过滤后，A 的条目留在队列里，
/// 等 A 重新成为活动窗那一拍才被取走（语义正确：结果回到它该出现的窗）。
///
/// 广播项（`origin == 0`，来自设置窗）谁先扫到谁接手：条目被移出队列后
/// 别的窗不会重复处理，因此不会双弹。
///
/// 代价：非活动窗的结果会在队列里滞留到它被激活为止（窗已关则永不取走），
/// 由 `finish` 的 64 条上限兜底。
pub fn poll_for(origin: usize) -> Vec<JobOutcome> {
    let Some(q) = JOBS.get() else {
        return Vec::new();
    };
    let Ok(mut q) = q.lock() else {
        return Vec::new();
    };
    let (mine, rest) = split_for(std::mem::take(&mut *q), origin);
    *q = rest;
    mine
}

/// 路由判据（纯函数，便于单测）：返回 `(本窗该拿的, 留给别的窗的)`。
fn split_for(jobs: Vec<JobOutcome>, origin: usize) -> (Vec<JobOutcome>, Vec<JobOutcome>) {
    let mut mine = Vec::new();
    let mut rest = Vec::with_capacity(jobs.len());
    for job in jobs {
        if job.origin == origin || job.origin == 0 {
            mine.push(job);
        } else {
            rest.push(job);
        }
    }
    (mine, rest)
}

/// 起插件进程并纳入 Job Object。返回 pid（accept 的 PID 校验用）。
fn spawn_plugin(ext: &Extension, pipe_name: &str, job: &JobHandle) -> Result<u32, Failure> {
    let mut args = ext.manifest.args.clone();
    args.push("--rupix-pipe".into());
    args.push(pipe_name.to_string());
    args.push("--rupix-protocol".into());
    // 回插件自己声明的版本（宿主在 MIN..=MAX 内接受了它），不硬塞宿主最新版。
    args.push(ext.manifest.protocol.to_string());
    let entry = ext.dir.join(&ext.manifest.entry);
    let child = process::spawn_logged(&entry, &args, &ext.dir, &ext.manifest.id).map_err(|e| {
        Failure::new(
            RunOutcome::TransportError,
            RunStage::Launch,
            format!("启动插件失败：{e}"),
        )
    })?;
    let pid = child.pid();
    // 进程组兜底：宿主异常退出时内核杀整组子进程。失败只降级（记 warn 继续），
    // 不让一层额外保护挡住正常调用。
    match job::Job::create().and_then(|j| j.assign(pid).map(move |()| j)) {
        Ok(j) => *lock(&job.job) = Some(j),
        Err(e) => log::warn!("插件 {pid} 未能加入 Job Object（少一层兜底）：{e}"),
    }
    *lock(&job.child) = Some(child);
    Ok(pid)
}

/// 建管道等插件连上（10s 超时；超时/取消自连顶开等待）+ PID 校验。
///
/// 请求体还没发出去就做校验：陌生进程抢连（管道名可预测）拿不到 image_path/选区。
/// ★ 这里一条 `kill_child` 都没有：收尸只在 [`spawn_then_accept`]，于是"进程起过、
///   管道没连上"的每一条出口都只有一处收尾，不会像早先那样漏掉建管道失败那一支。
fn accept_plugin(
    pipe_name: &str,
    expected_pid: u32,
    job: &JobHandle,
) -> Result<pipe::Connection, Failure> {
    let server = pipe::PipeServer::create(pipe_name).map_err(|e| {
        Failure::new(
            RunOutcome::TransportError,
            RunStage::Connect,
            format!("创建插件管道失败：{e}"),
        )
    })?;
    // 唤醒凭据先登记，再起会阻塞的线程（M25）：反过来写就留出一段"取消无处落地"的空窗，
    // 那一拍里的取消既叫不醒线程（它还没进 `ConnectNamedPipe`）、也没名字可自连。
    *lock(&job.accept_pipe) = Some(pipe_name.to_string());
    if cancelled(job) {
        *lock(&job.accept_pipe) = None;
        return Err(Failure::cancelled(RunStage::Connect));
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(server.accept());
    });
    let waited = match rx.recv_timeout(ACCEPT_TIMEOUT) {
        Ok(r) => r,
        Err(_) => {
            // 超时/取消：自连把那次等待顶开——worker 随后返回，它的 `Drop` 关句柄、
            // 线程自己走掉。不顶开 = 每失败一次泄漏一个阻塞线程 + 一枚打开的管道句柄
            // （§七 退出路径阻塞的同族问题）。
            let outcome = job.claim_outcome(RunOutcome::Timeout);
            wake_accept(job);
            return Err(if outcome == RunOutcome::Cancelled {
                Failure::cancelled(RunStage::Connect)
            } else {
                Failure::new(outcome, RunStage::Connect, "插件连接管道超时")
            });
        }
    };
    // 到这儿这次等待已经结束了（连接成功，或 worker 自己带着错误返回）：凭据作废。
    *lock(&job.accept_pipe) = None;
    let conn = waited.map_err(|e| {
        let outcome = job.claim_outcome(RunOutcome::TransportError);
        if outcome == RunOutcome::Cancelled {
            Failure::cancelled(RunStage::Connect)
        } else {
            Failure::new(outcome, RunStage::Connect, format!("插件未连接管道：{e}"))
        }
    })?;
    if conn.client_pid() != expected_pid {
        let outcome = job.claim_outcome(RunOutcome::ProtocolError);
        return Err(Failure::new(
            outcome,
            RunStage::Connect,
            "插件管道被陌生进程连接，已拒绝",
        ));
    }
    Ok(conn)
}

/// 「起插件进程 → 等它连上」这一段的**唯一出口**：进程一旦起过，连接失败就必须把它带走。
///
/// M25 的第二半：早先建管道失败与"等待开始前就被取消"两条路直接 `?` 上抛，
/// 子进程留在后台——它握着管道名与图片路径，而 `Job` 的进程组兜底随 `job` 一起释放，
/// 谁也不再去收它。
fn spawn_then_accept(
    ext: &Extension,
    pipe_name: &str,
    job: &JobHandle,
) -> Result<pipe::Connection, Failure> {
    let pid = spawn_plugin(ext, pipe_name, job)?;
    accept_plugin(pipe_name, pid, job).inspect_err(|_| kill_child(job))
}

/// 把插件自己的设置**发**给它（能力最小化：只有声明 `settings.read` 的插件拿得到）。
fn attach_settings(ext: &Extension, req: &mut Request) {
    if !ext.manifest.has_capability(Capability::SettingsRead) {
        return;
    }
    let stored = super::settings::load_for(ext);
    if !stored.is_empty() {
        req.settings = Some(stored);
    }
}

/// 把插件回传的设置**存**回去（能力最小化：只有声明 `settings.write` 的插件能落盘）。
///
/// 写失败只降级为 warn：设置没存上不该把这次插件结果打没。
fn persist_settings(ext: &Extension, resp: &Response) {
    if !ext.manifest.has_capability(Capability::SettingsWrite) {
        return;
    }
    let Some(incoming) = &resp.settings else {
        return;
    };
    if incoming.is_empty() {
        return;
    }
    match super::settings::merge_into_for(ext, incoming) {
        Ok(_) => log::info!("插件 {} 写回设置 {} 项", ext.manifest.id, incoming.len()),
        Err(e) => log::warn!("插件 {} 的设置没能存下：{e}", ext.manifest.id),
    }
}

fn run_command(
    ext: &Extension,
    image_path: Option<PathBuf>,
    selection: Option<Selection>,
    image: Option<Outgoing>,
    job: &Arc<JobHandle>,
    host_side_effects: bool,
) -> Result<JobOutput, Failure> {
    let mut req = Request::new(ext.run_key.clone(), "run", ext.manifest.protocol);
    // WinRT StorageFile 只接受绝对路径；相对路径按**宿主**当前目录解析（不是插件目录）。
    req.image_path = image_path.map(|p| {
        std::path::absolute(&p)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    });
    req.selection = selection;
    req.args = ext.manifest.args.clone();
    // ★ m166 第一格：命令型也能收到像素了。`_shm` 握到 `run_action` 返回为止
    //   （命名映射随最后一个句柄消失），与编辑型同一条规矩、同一个 `publish_image`。
    //   拿不到整图（切片态 / 超上限 / 屏上没图）就**照旧只发路径**——不是报错，
    //   老插件（只要路径的那种）行为因此完全是子集。
    let _shm = match image {
        Some(out) => {
            let (reference, shm) = publish_image(out.px.width, out.px.height, &out.px.rgba)
                .map_err(|e| Failure::new(RunOutcome::HostError, RunStage::PrepareInput, e))?;
            req.image = Some(reference);
            // 原图尺寸 + 步长：插件据此算"这份像素覆盖原图多少"，报告才可能诚实。
            req.source = Some(out.px.natural);
            req.sample_step = out.step;
            Some(shm)
        }
        None => None,
    };
    // 设置区（能力最小化）：只有声明 `settings.read` 的插件才拿到宿主存的设置。
    attach_settings(ext, &mut req);
    let resp = run_action(ext, req, false, job)?;

    // 设置写回（能力最小化）：只有声明 `settings.write` 的插件能让宿主落盘；无头调用不产生副作用。
    if host_side_effects {
        persist_settings(ext, &resp);
    }

    // 只回结构化 `outputs`、没给 `text` 的插件：不许把「完成」这类占位词写进
    // 用户剪贴板（旧实现会覆盖用户原有剪贴板内容，见 2026-11-24 审计 M26）。
    let had_text = resp.text.is_some();
    let text = resp.text.unwrap_or_default();
    // 剪贴板（能力最小化）：只有声明 `clipboard.write` 的插件，宿主才把结果
    // 自动写进系统剪贴板（OCR 类插件的常见诉求）。写失败只 warn——
    // 结果已经在结果窗里了，剪贴板写不进去不是这次调用的失败。
    let copied =
        if host_side_effects && had_text && ext.manifest.has_capability(Capability::ClipboardWrite)
        {
            match crate::platform::clipboard::copy_text(&text) {
                Ok(()) => {
                    log::info!("插件 {} 的结果已写入剪贴板", ext.manifest.id);
                    record_host_action(
                        Some(job.run_id.0),
                        &ext.manifest.id,
                        HostActionKind::ClipboardWrite,
                        true,
                        None,
                    );
                    true
                }
                Err(e) => {
                    log::warn!("插件 {} 的结果没能写入剪贴板：{e}", ext.manifest.id);
                    record_host_action(
                        Some(job.run_id.0),
                        &ext.manifest.id,
                        HostActionKind::ClipboardWrite,
                        false,
                        Some(e),
                    );
                    false
                }
            }
        } else {
            false
        };
    // 打开动作（能力最小化）：插件没声明对应能力就**根本不看**这两个字段。
    // URL 只认 http/https；图片的 base64 解不出就只记 warn——结果窗里的文本照样给。
    let open_url = if host_side_effects && ext.manifest.has_capability(Capability::OpenUrl) {
        resp.open_url
            .filter(|u| crate::platform::shell::is_openable_url(u))
    } else {
        None
    };
    let open_image = if host_side_effects && ext.manifest.has_capability(Capability::OpenFile) {
        match resp.open_image {
            Some((ext_name, data)) => match crate::core::b64::decode(&data) {
                Ok(bytes) => Some((ext_name, bytes)),
                Err(e) => {
                    log::warn!("插件 {} 的图片载荷解不开：{e}", ext.manifest.id);
                    None
                }
            },
            None => None,
        }
    } else {
        None
    };
    // M57：结构化输出在**这条线程**上解码成成品像素，UI 那一拍只挂卡。
    let (outputs, output_error) = match crate::core::ext_protocol::decode_outputs(resp.outputs) {
        Ok(b) => (b, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    Ok(JobOutput::Text {
        text,
        outputs,
        output_error,
        copied,
        open_url,
        open_image,
    })
}

/// 设置窗口调用（manifest 声明 `settings_ui` 才有）。
///
/// 交互形态与编辑型一致：**不设响应超时**——用户在插件的设置窗口里待多久都行，
/// 取消走插件菜单。回传的设置照旧合并落盘（`persist_settings`）。
fn run_settings(ext: &Extension, job: &Arc<JobHandle>) -> Result<JobOutput, Failure> {
    let mut req = Request::new(ext.run_key.clone(), "settings", ext.manifest.protocol);
    attach_settings(ext, &mut req);
    let resp = run_action(ext, req, true, job)?;
    if resp.settings.is_some() {
        persist_settings(ext, &resp);
    }
    Ok(JobOutput::Settings)
}

/// 发一帧请求、收一帧响应，并把失败精确落到发送/接收/解码阶段。
fn exchange_response(conn: &mut pipe::Connection, body: &[u8]) -> Result<Response, Failure> {
    conn.write_frame(body).map_err(|e| {
        Failure::new(
            RunOutcome::TransportError,
            RunStage::Send,
            format!("插件响应无效：{e}"),
        )
    })?;
    let bytes = conn.read_frame().map_err(|e| {
        Failure::new(
            RunOutcome::TransportError,
            RunStage::ReceiveResponse,
            format!("插件响应无效：{e}"),
        )
    })?;
    let text = String::from_utf8(bytes).map_err(|e| {
        Failure::new(
            RunOutcome::ProtocolError,
            RunStage::DecodeResponse,
            format!("插件响应无效：响应不是 UTF-8：{e}"),
        )
    })?;
    Response::parse(&text).map_err(|e| {
        Failure::new(
            RunOutcome::ProtocolError,
            RunStage::DecodeResponse,
            format!("插件响应无效：{e}"),
        )
    })
}

#[derive(Debug)]
enum ResponseFrame {
    Event(PluginEvent),
    Final(Response),
}

/// 一帧只能有一个身份：事件帧夹带 `ok` 就是混帧，拒绝比猜哪个字段生效更安全。
fn classify_response_frame(text: &str) -> Result<ResponseFrame, Failure> {
    let fail = |detail: String| {
        Failure::new(
            RunOutcome::ProtocolError,
            RunStage::DecodeResponse,
            format!("插件响应无效：{detail}"),
        )
    };
    let root = crate::core::json::parse(text).map_err(|e| fail(format!("JSON 解析失败：{e}")))?;
    let has_event = root.get("event").and_then(|v| v.as_str()).is_some();
    let has_terminal = root.get("ok").and_then(|v| v.as_bool()).is_some();
    if has_event && has_terminal {
        return Err(fail("事件帧与终局响应混帧".to_string()));
    }
    if has_event {
        let event = parse_plugin_event(text).ok_or_else(|| fail("事件帧字段不合法".to_string()))?;
        Ok(ResponseFrame::Event(event))
    } else {
        let response = Response::parse(text).map_err(fail)?;
        Ok(ResponseFrame::Final(response))
    }
}

/// 命令型插件的多帧收包：事件帧喂同源事件流，第一帧非事件帧仍按老响应解析。
fn exchange_response_with_events(
    conn: &mut pipe::Connection,
    body: &[u8],
    job: &JobHandle,
) -> Result<Response, Failure> {
    conn.write_frame(body).map_err(|e| {
        Failure::new(
            RunOutcome::TransportError,
            RunStage::Send,
            format!("插件响应无效：{e}"),
        )
    })?;
    let mut cancel_frame_sent = false;
    let mut ack_seen = false;
    const MAX_EVENT_FRAMES: usize = 64;
    for _ in 0..MAX_EVENT_FRAMES {
        let bytes = conn.read_frame().map_err(|e| {
            Failure::new(
                RunOutcome::TransportError,
                RunStage::ReceiveResponse,
                format!("插件响应无效：{e}"),
            )
        })?;
        let text = String::from_utf8(bytes).map_err(|e| {
            Failure::new(
                RunOutcome::ProtocolError,
                RunStage::DecodeResponse,
                format!("插件响应无效：响应不是 UTF-8：{e}"),
            )
        })?;
        match classify_response_frame(&text)? {
            ResponseFrame::Event(event) => {
                if matches!(event, PluginEvent::CancelAck(_)) {
                    ack_seen = true;
                }
                if !ack_seen {
                    note_plugin_event(job, event);
                }
                if cancelled(job) && !cancel_frame_sent {
                    if let Err(e) = conn.write_frame(CANCEL_REQUEST_FRAME.as_bytes()) {
                        log::warn!("[plugin-event] cancel_request 写入失败：{e}");
                    } else {
                        cancel_frame_sent = true;
                    }
                }
                continue;
            }
            ResponseFrame::Final(response) => return Ok(response),
        }
    }
    Err(Failure::new(
        RunOutcome::ProtocolError,
        RunStage::DecodeResponse,
        format!("插件事件帧超过 {MAX_EVENT_FRAMES} 条"),
    ))
}

/// 一次「起进程 → 连管道 → 发一帧 → 收一帧」的公共骨架。
///
/// `interactive=true` = 交互任务（设置窗口）：不设响应超时，等插件自己回；
/// `false` = 命令型，等 `manifest.timeout_ms`（缺省 30 s）就腰斩。
fn run_action(
    ext: &Extension,
    req: Request,
    interactive: bool,
    job: &Arc<JobHandle>,
) -> Result<Response, Failure> {
    let pname = pipe_name(&ext.run_key);
    let mut conn = spawn_then_accept(ext, &pname, job)?;
    if cancelled(job) {
        kill_child(job);
        return Err(Failure::cancelled(RunStage::Send));
    }
    note_progress(job, 40, 100);
    note_heartbeat(job);
    let body = req.to_json();

    let (tx_resp, rx_resp) = mpsc::channel();
    let event_job = Arc::clone(job);
    let _io_worker = std::thread::spawn(move || {
        let result = exchange_response_with_events(&mut conn, body.as_bytes(), &event_job);
        let _ = tx_resp.send(result);
    });

    // 响应超时由插件自己声明（manifest.timeout_ms，缺省 30s，上限 30 分钟）：
    // 宿主不替插件猜它要跑多久——猜短了腰斩，猜长了干等。
    let timeout = ext.manifest.response_timeout();
    note_progress(job, 60, 100);
    let resp = if interactive {
        // 交互任务：取消走插件菜单（杀进程断管道，这条 recv 随即返回错误）。
        match rx_resp.recv() {
            Ok(r) => r,
            Err(_) => {
                kill_child(job);
                return Err(Failure::new(
                    RunOutcome::HostError,
                    RunStage::ReceiveResponse,
                    "插件响应通道已断",
                ));
            }
        }
    } else {
        match rx_resp.recv_timeout(timeout) {
            Ok(r) => r,
            Err(_) => {
                // 先认领超时原因，再杀进程处理善后：善后期间迟到的取消不能翻案。
                let outcome = job.claim_outcome(RunOutcome::Timeout);
                // 终止子进程会断开管道，io_worker 的 read 随之返回并退出线程。
                kill_child(job);
                return Err(if outcome == RunOutcome::Cancelled {
                    Failure::cancelled(RunStage::AwaitResponse)
                } else {
                    Failure::new(
                        outcome,
                        RunStage::AwaitResponse,
                        format!("插件响应超时（{} 秒）", timeout.as_secs()),
                    )
                });
            }
        }
    };
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            let outcome = job.claim_outcome(e.outcome);
            kill_child(job);
            if outcome == RunOutcome::Cancelled {
                return Err(Failure::cancelled(e.stage));
            }
            return Err(Failure::new(outcome, e.stage, e.text));
        }
    };
    note_progress(job, 90, 100);

    // 收尾：给 2s 自然退出，仍活着就终止；取消过的这步是幂等的。
    if let Some(c) = lock(&job.child).as_mut() {
        if c.wait_timeout(EXIT_GRACE).ok().flatten().is_none() {
            let _ = c.terminate();
        }
    }

    if cancelled(job) {
        return Err(Failure::cancelled(RunStage::Commit));
    }
    if !resp.ok {
        // ★ 这是**插件按协议回的答复**，不是它坏了：只出提示，不记三振。
        let failure = Failure::reported(resp.error.unwrap_or_else(|| "插件返回失败".into()));
        return Err(match job.claim_outcome(failure.outcome) {
            RunOutcome::Cancelled => Failure::cancelled(failure.stage),
            _ => failure,
        });
    }
    Ok(resp)
}

/// 建一块送插件的命名映射并写入整图像素，交回「引用 + 句柄」。
///
/// ★ 句柄必须被**调用方**握到插件打开映射之后：命名映射对象随最后一个句柄消失，
///   提前 drop = 插件按名字打开时对象已经没了。所以这里把它返回出去留在调用栈上，
///   而不是在函数里丢掉（那正是这类 bug 的样子：本地测不出、插件端偶发打不开）。
///
/// 编辑型与命令型共用这一份：两型送出去的必须是同一种东西（同一布局、同一朝向语义，
/// 见插件仓《插件开发规范》§6.2），不该有两套建法。
fn publish_image(
    w: u32,
    h: u32,
    rgba: &[u8],
) -> Result<(ImageRef, shared_mem::SharedImage), String> {
    let stride = w.checked_mul(4).ok_or_else(|| "图片宽度过大".to_string())?;
    let name = format!(
        "Local\\rupix-ext-host-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let mut shm = shared_mem::SharedImage::create(&name, w, h, stride)
        .map_err(|e| format!("创建共享内存失败：{e}"))?;
    shm.copy_from(rgba)
        .map_err(|e| format!("写入共享内存失败：{e}"))?;
    let reference =
        ImageRef::new(name, w, h, stride).map_err(|e| format!("图像引用不合法：{e}"))?;
    Ok((reference, shm))
}

fn run_editor(
    ext: &Extension,
    image: ForPlugin,
    job: &Arc<JobHandle>,
) -> Result<JobOutput, Failure> {
    let ForPlugin {
        path: image_path,
        width: w,
        height: h,
        rgba,
        orient,
        // 编辑型**不看** natural：回写必须同尺寸，抽样在那条路上是错的。
        natural: _,
    } = image;
    // 宿主建可读写映射（P0.1b-1 底座），写进当前解码档的整图像素（屏上朝向那一份）。
    let (reference, _shm) = publish_image(w, h, &rgba)
        .map_err(|e| Failure::new(RunOutcome::HostError, RunStage::PrepareInput, e))?;
    if cancelled(job) {
        return Err(Failure::cancelled(RunStage::PrepareInput));
    }

    let pname = pipe_name(&ext.run_key);
    let mut conn = spawn_then_accept(ext, &pname, job)?;
    if cancelled(job) {
        kill_child(job);
        return Err(Failure::cancelled(RunStage::Send));
    }

    let mut req = Request::new(ext.run_key.clone(), "run", ext.manifest.protocol);
    // 只给共享内存引用，不给文件路径：编辑插件没声明 file.read（能力最小化），
    // 也不需要——它编辑的就是送进来的这一档像素。
    req.image = Some(reference);
    // 编辑型同样能读自己的设置区（画笔颜色、上次选的工具……）。
    attach_settings(ext, &mut req);

    let (tx_resp, rx_resp) = mpsc::channel();
    let body = req.to_json();
    let _io_worker = std::thread::spawn(move || {
        let result = (|| -> Result<(Response, Option<Vec<u8>>), Failure> {
            let r = exchange_response(&mut conn, body.as_bytes())?;
            // 在 worker 里打开插件回传的映射并**当场拷出像素**：SharedImage 内含
            // 裸指针不能跨线程，映射对象随 worker 里的句柄存活到拷贝完成。
            match &r.image {
                Some(img) => {
                    let shm = shared_mem::SharedImage::open(&img.name).map_err(|e| {
                        Failure::new(
                            RunOutcome::PayloadRejected,
                            RunStage::ValidateResponse,
                            format!("插件响应无效：读取编辑结果失败：{e}"),
                        )
                    })?;
                    if shm.width() != w || shm.height() != h {
                        return Err(Failure::new(
                            RunOutcome::PayloadRejected,
                            RunStage::ValidateResponse,
                            format!(
                                "插件响应无效：编辑结果尺寸 {}×{} 与送入 {}×{} 不一致，已拒绝",
                                shm.width(),
                                shm.height(),
                                w,
                                h
                            ),
                        ));
                    }
                    Ok((r, Some(shm.copy_compact_rgba())))
                }
                None => Ok((r, None)),
            }
        })();
        let _ = tx_resp.send(result);
    });

    // 编辑是交互任务：不设响应超时（用户画多久都行）；取消走插件菜单的
    // 「取消」（杀进程断管道，下面的 recv 随即返回错误）。recv 双层：外层是
    // 通道，内层是 worker 的 Result。
    let payload = match rx_resp.recv() {
        Ok(p) => p,
        Err(_) => {
            return Err(Failure::new(
                RunOutcome::HostError,
                RunStage::ReceiveResponse,
                "插件响应通道已断",
            ));
        }
    };
    let (resp, edited) = match payload {
        Ok(pair) => pair,
        Err(e) => {
            kill_child(job);
            if cancelled(job) {
                return Err(Failure::cancelled(e.stage));
            }
            return Err(e);
        }
    };
    let edited = match (&resp.image, edited) {
        (Some(_), Some(px)) if !px.is_empty() => px,
        (Some(_), _) => {
            kill_child(job);
            return Err(Failure::new(
                RunOutcome::PayloadRejected,
                RunStage::ValidateResponse,
                "编辑型插件回传了空图像",
            ));
        }
        (None, _) => {
            kill_child(job);
            return Err(if cancelled(job) {
                Failure::cancelled(RunStage::ValidateResponse)
            } else if let Some(error) = resp.error {
                Failure::new(
                    RunOutcome::PluginReportedFailure,
                    RunStage::ValidateResponse,
                    error,
                )
            } else {
                Failure::new(
                    RunOutcome::PayloadRejected,
                    RunStage::ValidateResponse,
                    "编辑型插件未回传图像",
                )
            });
        }
    };

    // 收尾：宿主已拷走像素，插件（按契约读到 EOF）应自退；2s 不退就终止。
    if let Some(c) = lock(&job.child).as_mut() {
        if c.wait_timeout(EXIT_GRACE).ok().flatten().is_none() {
            let _ = c.terminate();
        }
    }

    if cancelled(job) {
        return Err(Failure::cancelled(RunStage::Commit));
    }
    if !resp.ok {
        return Err(Failure::reported(
            resp.error.unwrap_or_else(|| "插件返回失败".into()),
        ));
    }
    persist_settings(ext, &resp);
    Ok(JobOutput::Edited {
        path: image_path,
        width: w,
        height: h,
        rgba: edited,
        orient,
    })
}

fn pipe_name(id: &str) -> String {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{}{}-{}-{}",
        pipe::NAME_PREFIX,
        std::process::id(),
        safe,
        seq
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_names_are_distinct_and_prefixed() {
        let a = pipe_name("com.example.ocr");
        let b = pipe_name("com.example.ocr");
        assert!(a.starts_with(pipe::NAME_PREFIX));
        assert!(a.contains("com.example.ocr"));
        assert_ne!(a, b);
    }

    #[test]
    fn poll_without_jobs_is_empty() {
        assert!(poll().is_empty());
    }

    /// 设置入口只对声明了 `settings_ui` 的插件开放（旧插件永远收不到 `action=settings`）。
    ///
    /// 判据放在起进程之前：没声明就当场拒，不 spawn、不建管道——这是"协议只加不改"
    /// 能成立的前提（旧插件收到未知 action 只会一脸茫然）。
    #[test]
    fn settings_entry_refused_without_settings_ui() {
        use crate::core::ext::Manifest;
        let plain = Manifest::parse(
            r#"{"schema":1,"id":"test.settings.plain","name":"P","version":"1.0.0",
                "protocol":1,"min_host":"0.0.1","kind":"command","entry":"x.exe",
                "capabilities":[],"platforms":["windows-x64"]}"#,
        )
        .expect("manifest");
        let ext = Extension {
            manifest: plain,
            dir: std::path::PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: String::new(),
            package_name: String::new(),
            run_key: String::new(),
        };
        let err = start_settings(ext).expect_err("没有设置窗口的插件必须被拒");
        assert!(err.contains("没有提供设置界面"), "错误应说清原因：{err}");
        assert!(!is_running("test.settings.plain"), "拒在起进程之前");
    }

    /// 入口按 `kind` 分派：编辑型不能走命令入口，命令型也不能走编辑入口。
    ///
    /// 这条钉的是 2026-10-29 用户报障的根：涂鸦是 `editor`，却被首用同意窗
    /// 统一送进了 `start_command`，于是同意后报「该插件不是命令型」。
    #[test]
    fn editor_and_command_entries_refuse_the_wrong_kind() {
        use crate::core::ext::Manifest;
        let mk = |kind: &str| {
            let manifest = Manifest::parse(&format!(
                r#"{{"schema":1,"id":"test.kind.{kind}","name":"P","version":"1.0.0",
                    "protocol":1,"min_host":"0.0.1","kind":"{kind}","entry":"x.exe",
                    "capabilities":[],"platforms":["windows-x64"]}}"#
            ))
            .expect("manifest");
            Extension {
                manifest,
                dir: std::path::PathBuf::new(),
                enabled: true,
                blocked: false,
                isolated: false,
                command_id: None,
                display_name: String::new(),
                package_name: String::new(),
                run_key: String::new(),
            }
        };
        let err =
            start_command(mk("editor"), None, None, None, 0).expect_err("编辑型不能走命令入口");
        assert!(err.contains("不是命令型"), "错误应说清类型：{err}");
        let err =
            start_editor(mk("command"), fixture_pixels(1, 1), 0).expect_err("命令型不能走编辑入口");
        assert!(err.contains("不是编辑型"), "错误应说清类型：{err}");
    }

    /// 一份只带尺寸的用例整图（`rgba` 留空：分流判据读尺寸不读像素，
    /// 按尺寸真分配就等于为每条用例拷 32 MB）。
    fn fixture_pixels(w: u32, h: u32) -> ForPlugin {
        ForPlugin {
            path: PathBuf::from("x.png"),
            width: w,
            height: h,
            rgba: Arc::new(Vec::new()),
            natural: (w, h),
            orient: (0, false, false),
        }
    }

    /// ★ m166 第一格：命令型也能收像素了，但**送不送只有一条判据**——声明了 `image.read`
    /// 且整图在 [`EDITOR_MAX_PIXELS`] 内。没声明的一律不发（能力最小化：顺手多发点在这条线上
    /// 就是越权，而且那是一次最多 32 MB 的映射写入）；超上限且没接抽样也不发（宿主不替插件猜）。
    /// 边界取"正好等于上限"与"多一像素"这一对，只有它们能证明判据用的是 `<=` 不是 `<`。
    #[test]
    fn pixels_go_only_to_declaring_plugins_within_the_cap() {
        let ok = Some(fixture_pixels(2000, 1000));
        assert!(
            pixels_to_send(true, false, ok.clone()).is_some(),
            "声明 + 在上限内该送"
        );
        assert!(
            pixels_to_send(false, true, ok).is_none(),
            "没声明 image.read 一律不送（接了抽样也一样）"
        );
        assert!(
            pixels_to_send(true, false, Some(fixture_pixels(4000, 2000))).is_some(),
            "正好 8 MP 该在界内"
        );
        assert!(
            pixels_to_send(true, false, Some(fixture_pixels(4000, 2001))).is_none(),
            "多一像素且没接抽样 ⇒ 出界不发"
        );
        assert!(
            pixels_to_send(true, false, Some(fixture_pixels(0, 4))).is_none(),
            "0 高不是「当然在上限内」，与编辑型一样当场拒"
        );
        assert!(
            pixels_to_send(true, true, Some(fixture_pixels(0, 4))).is_none(),
            "接了抽样也不是空图的通行证"
        );
        assert!(
            pixels_to_send(true, false, None).is_none(),
            "屏上没有整图就不发"
        );
        // 空像素缓冲（尺寸对、字节没带）抽不出东西 ⇒ 安全降级为不发，而不是发一张空图。
        assert!(
            pixels_to_send(true, true, Some(fixture_pixels(4000, 2001))).is_none(),
            "没有像素字节时抽样救不了"
        );
    }

    /// ★ 超上限 + 声明接受抽样 ⇒ 送出去的是**抽样后**的一千万级以下的图，步长 > 1。
    ///
    /// 这条用真像素（32 MB）走一遍，因为"抽样是否真的只挑不混"在尺寸判据里看不出来——
    /// 那是 `core::pixels::sampling_keeps_the_distribution_while_averaging_would_not` 的活。
    #[test]
    fn over_cap_pixels_are_sampled_when_the_plugin_accepts_it() {
        let (w, h) = (4000u32, 2001u32);
        let px = ForPlugin {
            path: PathBuf::from("big.png"),
            width: w,
            height: h,
            rgba: Arc::new(vec![9u8; (w * h * 4) as usize]),
            natural: (w, h),
            orient: (0, false, false),
        };
        let out = pixels_to_send(true, true, Some(px)).expect("接了抽样就该有图");
        assert!(out.step > 1, "超 8 MP 必须走抽样");
        let got = (out.px.width as u64) * (out.px.height as u64);
        assert!(
            got <= crate::core::pixels::PLUGIN_SAMPLE_TARGET * 2,
            "样本量必须落回预算：{got}"
        );
        assert_eq!(out.px.natural, (w, h), "原图尺寸要原样带出去");
        assert_eq!(
            out.px.rgba.len(),
            (out.px.width as usize) * (out.px.height as usize) * 4,
            "像素长度必须与新尺寸一致"
        );
    }

    #[test]
    fn register_is_exclusive_and_deregisters() {
        let id = "test.register.exclusive";
        let _job = register(id, RunKind::Command).expect("首次注册应成功");
        assert!(is_running(id));
        assert!(
            register(id, RunKind::Command).is_err(),
            "同 id 二次注册必须被拒"
        );
        assert!(cancel(id), "取消在跑的任务应返回 true");
        assert!(!is_running(id), "取消即摘除运行标记");
        assert!(!cancel(id), "重复取消是无害 no-op");
    }

    /// M25：叫醒那次等待**只需要登记过的管道名**，而且取走即清。
    /// 取消既可能落在建管道之前（还没登记），也可能落在连接结束之后（实例已不在）——
    /// 两拍都必须是无害 no-op，否则一次取消会凭空连上一个真管道、把后来的任务顶掉。
    #[test]
    fn a_registered_pipe_is_the_only_wake_target() {
        let id = "test.accept.wake-target";
        let job = register(id, RunKind::Command).expect("register");
        assert!(!wake_accept(&job), "还没登记管道时无处可唤醒");

        // 按生产次序来一遍：建管道 → 登记 → 起跑 accept → 取消。
        let name = pipe_name(id);
        let server = pipe::PipeServer::create(&name).expect("create pipe");
        *lock(&job.accept_pipe) = Some(name);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(());
            let _ = server.accept();
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_millis(500))
            .expect("accept worker 没能起跑");
        assert!(wake_accept(&job), "登记过就必须有一次唤醒落地");
        // 只断"它返回了"（成功还是错误都算）：M25 的病是这一句永远不来。
        rx.recv_timeout(Duration::from_secs(3))
            .expect("自连之后 accept 仍在等：取消漏掉了这一拍");
        assert!(!wake_accept(&job), "唤醒一次即作废，不许重复连一个真管道");
        assert!(cancel(id), "收尾：摘掉登记");
    }

    /// M25 的第二半是**结构**保证：收尸点只有一个。`accept_plugin` 只许被
    /// [`spawn_then_accept`] 调用——再开一个直接调用点，那条路的失败就不会杀子进程，
    /// "插件进程留在后台"这个形状就又长回来了。
    #[test]
    fn accept_plugin_has_exactly_one_call_site_and_it_collects_the_child() {
        let src = include_str!("run.rs");
        let prod = &src[..src.find("\n#[cfg(test)]").unwrap_or(src.len())];
        assert_eq!(
            prod.matches("accept_plugin(").count(),
            2,
            "accept_plugin 的出现次数应为「定义 + 唯一调用点」，多一处就是多一条没人收尸的路"
        );
        let s = prod.find("fn spawn_then_accept").expect("收尸函数不在了");
        let e = prod
            .find("fn attach_settings")
            .expect("找不到收尸函数的终点锚");
        let body = &prod[s..e];
        assert!(
            body.contains("kill_child(job)") && body.contains("accept_plugin("),
            "收尸必须包住的正是那次等待"
        );
        // 两个入口都走这一处，不许再各自抄一遍起进程 + 等连接。
        assert_eq!(
            prod.matches("spawn_then_accept(ext, &pname, job)").count(),
            2,
            "命令型与编辑型必须共用同一条「起进程 → 等连接」"
        );
    }

    #[test]
    fn audit_old_finish_keeps_restarted_job_registered() {
        let id = "test.audit.restart";
        let old = register(id, RunKind::Command).expect("old task");
        assert!(cancel(id));
        let new = register(id, RunKind::Command).expect("cancel permits immediate restart");
        finish(
            id,
            "test.package",
            "old".into(),
            &old,
            None,
            0,
            Err("cancelled".into()),
        );
        let remains = lock(running())
            .get(id)
            .is_some_and(|job| Arc::ptr_eq(job, &new));
        let exclusive = register(id, RunKind::Command).is_err();
        let outcomes = poll();
        let can_cancel_new = cancel(id);
        assert!(remains, "old finish must not remove the replacement task");
        assert!(
            exclusive,
            "replacement must still prevent duplicate registration"
        );
        assert!(can_cancel_new);
        assert!(cancelled(&new));
        assert!(outcomes.iter().any(|outcome| outcome.id == id));
    }

    #[test]
    fn audit_old_deregister_keeps_restarted_job_registered() {
        let id = "test.audit.deregister";
        let old = register(id, RunKind::Command).expect("old task");
        assert!(cancel(id));
        let new = register(id, RunKind::Command).expect("replacement task");
        deregister(id, &old);
        let remains = lock(running())
            .get(id)
            .is_some_and(|job| Arc::ptr_eq(job, &new));
        deregister(id, &new);
        assert!(
            remains,
            "late cleanup must not deregister another task instance"
        );
        assert!(!is_running(id), "own cleanup must remove its registration");
    }

    /// ★ 任务 8 的记账钉子：`finish` 入队的 `JobOutcome.cancelled` 要如实反映
    /// 用户是否取消过这次调用——runtime 的 poll 臂据此把取消结果静默吞掉。
    /// 手工构造 JobHandle（register + cancel），不拉真实子进程。
    #[test]
    fn finish_records_cancelled_flag_on_outcome() {
        let quiet_id = "test.outcome.quiet";
        let quiet = register(quiet_id, RunKind::Command).expect("非取消路径：注册一个任务");
        finish(
            quiet_id,
            "test.package.outcome.quiet",
            "quiet".into(),
            &quiet,
            None,
            0,
            Err("boom".into()),
        );
        assert!(
            poll().iter().any(|o| o.id == quiet_id && !o.cancelled),
            "没取消过的调用，出队的 JobOutcome.cancelled 必须是 false"
        );

        let stopped_id = "test.outcome.cancelled";
        let stopped = register(stopped_id, RunKind::Command).expect("取消路径：注册一个任务");
        assert!(cancel(stopped_id), "先置取消位再收尾");
        finish(
            stopped_id,
            "test.package.outcome.cancelled",
            "stopped".into(),
            &stopped,
            None,
            0,
            Err("cancelled".into()),
        );
        assert!(
            poll().iter().any(|o| o.id == stopped_id && o.cancelled),
            "取消过的调用，出队的 JobOutcome.cancelled 必须是 true"
        );
    }

    #[test]
    fn cancel_unknown_id_is_noop() {
        assert!(!cancel("test.cancel.nope"));
    }

    #[test]
    fn three_strikes_isolate_and_success_resets() {
        let id = "test.strikes.a";
        assert!(!record_outcome(id, false, false, true));
        assert!(!record_outcome(id, false, false, true));
        // 用户取消不打断连败计数，但也不计振。
        assert!(!record_outcome(id, false, true, true));
        assert!(!record_outcome(id, true, false, true), "成功清零");
        assert!(!record_outcome(id, false, false, true));
        assert!(!record_outcome(id, false, false, true));
        assert!(record_outcome(id, false, false, true), "第三次实败触发隔离");
        assert_eq!(take_isolations(), vec![id.to_string()]);
        assert!(!record_outcome(id, false, false, true), "隔离后计数已重置");
        let _ = take_isolations();
    }

    #[test]
    fn cancellation_does_not_count_as_strike() {
        let id = "test.strikes.cancel";
        assert!(!record_outcome(id, false, true, true));
        assert!(!record_outcome(id, false, true, true));
        assert!(!record_outcome(id, false, true, true));
        assert!(take_isolations().is_empty(), "取消永远不触发隔离");
    }

    /// ★ 2026-11-07 报障的正：插件按协议回 `ok:false`（"这图我不处理"）连续三次，
    /// 旧逻辑把它当三次崩溃、推进隔离队列。**拒绝是它的设计，不是它坏了。**
    #[test]
    fn reported_refusal_never_isolates() {
        let id = "test.strikes.reported";
        for _ in 0..6 {
            assert!(
                !record_outcome(id, false, false, false),
                "counts=false 的失败永远不该触发隔离"
            );
        }
        assert!(
            take_isolations().is_empty(),
            "六次设计内拒绝也不许隔离一枚健康的插件"
        );
        // 但它也**不该**把已有的连败计数清零——那会让"真崩三次"更容易被放过。
        assert!(!record_outcome(id, false, false, true));
        assert!(!record_outcome(id, false, false, true));
        assert!(record_outcome(id, false, false, true), "真崩三次照样隔离");
        let _ = take_isolations();
    }

    /// M05 回归：多窗时结果必须按发起窗路由，广播项只被一扇接走。
    #[test]
    fn outcomes_route_to_originating_window_only() {
        let mk = |id: &str, origin: usize| JobOutcome {
            run_id: RunId(1),
            kind: RunKind::Command,
            plugin_id: "test.package".into(),
            plugin: "p".into(),
            id: id.into(),
            target: None,
            origin,
            result: Err("x".into()),
            cancelled: false,
            outcome: RunOutcome::HostError,
            stage: Some(RunStage::Unknown),
            elapsed_ms: 0,
            events: Vec::new(),
            summary: None,
        };
        let jobs = vec![mk("a1", 11), mk("a2", 11), mk("b1", 22), mk("s0", 0)];

        // A 窗：拿到自己的两条 + 广播一条；B 窗的留在队列里。
        let (mine, rest) = split_for(jobs, 11);
        assert_eq!(
            mine.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
            ["a1", "a2", "s0"]
        );
        assert_eq!(
            rest.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
            ["b1"]
        );

        // B 窗接着扫：拿到自己的一条，A 窗的东西不会再出现。
        let (mine_b, rest_b) = split_for(rest, 22);
        assert_eq!(
            mine_b.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
            ["b1"]
        );
        assert!(rest_b.is_empty());

        // 广播项不会同时被两扇拿到：A 已取走，B 那次扫不到它。
        assert!(!mine_b.iter().any(|j| j.id == "s0"));
    }

    #[test]
    fn run_ids_are_host_issued_per_call_and_carry_kind() {
        let a_id = "test.runid.a";
        let b_id = "test.runid.b";
        let a = register(a_id, RunKind::Command).expect("first run");
        let b = register(b_id, RunKind::Editor).expect("second run");
        assert_ne!(a.run_id, b.run_id, "每次运行必须新发身份");
        assert_eq!(a.kind, RunKind::Command);
        assert_eq!(b.kind, RunKind::Editor);
        assert!(cancel(a_id));
        let again = register(a_id, RunKind::Command).expect("same run_key after cancel");
        assert_ne!(again.run_id, a.run_id, "复用 run_key 不能复用上次的 RunId");
        assert!(cancel(a_id));
        assert!(cancel(b_id));
    }

    #[test]
    fn finish_keeps_outcome_and_stage_separate_from_display_text() {
        let ok_id = "test.outcome.ok";
        let ok = register(ok_id, RunKind::Settings).expect("ok job");
        finish(
            ok_id,
            "test.package.outcome.ok",
            "ok".into(),
            &ok,
            None,
            0,
            Ok(JobOutput::Settings),
        );

        let reported_id = "test.outcome.reported";
        let reported_job = register(reported_id, RunKind::Command).expect("reported job");
        finish(
            reported_id,
            "test.package.outcome.reported",
            "reported".into(),
            &reported_job,
            None,
            0,
            Err(Failure::reported("这图我不处理")),
        );

        let timeout_id = "test.outcome.timeout";
        let timeout_job = register(timeout_id, RunKind::Command).expect("timeout job");
        finish(
            timeout_id,
            "test.package.outcome.timeout",
            "timeout".into(),
            &timeout_job,
            None,
            0,
            Err(Failure::new(
                RunOutcome::Timeout,
                RunStage::AwaitResponse,
                "插件响应超时（30 秒）",
            )),
        );

        let cancelled_id = "test.outcome.cancelled.structured";
        let cancelled_job = register(cancelled_id, RunKind::Command).expect("cancelled job");
        assert!(cancel(cancelled_id));
        finish(
            cancelled_id,
            "test.package.outcome.cancelled.structured",
            "cancelled".into(),
            &cancelled_job,
            None,
            0,
            Err(Failure::new(
                RunOutcome::TransportError,
                RunStage::ReceiveResponse,
                "插件响应无效：pipe closed",
            )),
        );

        let outcomes = poll();
        let find = |id: &str| {
            outcomes
                .iter()
                .find(|o| o.id == id)
                .expect("finished job must be queued")
        };
        let ok_got = find(ok_id);
        assert_eq!(ok_got.outcome, RunOutcome::Succeeded);
        assert_eq!(ok_got.stage, None);
        assert_eq!(ok_got.kind, RunKind::Settings);
        assert!(!ok_got.cancelled);

        let reported_got = find(reported_id);
        assert_eq!(reported_got.outcome, RunOutcome::PluginReportedFailure);
        assert_eq!(reported_got.stage, Some(RunStage::ValidateResponse));
        let reported_err = reported_got.result.as_ref().expect_err("failure");
        assert!(!reported_err.strike);
        assert_eq!(reported_err.text, "这图我不处理");

        let timeout_got = find(timeout_id);
        assert_eq!(timeout_got.outcome, RunOutcome::Timeout);
        assert_eq!(timeout_got.stage, Some(RunStage::AwaitResponse));
        assert!(!timeout_got.cancelled);

        let cancelled_got = find(cancelled_id);
        assert_eq!(cancelled_got.outcome, RunOutcome::Cancelled);
        assert_eq!(cancelled_got.stage, Some(RunStage::ReceiveResponse));
        assert!(cancelled_got.cancelled);
    }

    #[test]
    fn first_observed_cause_wins_over_late_cancel() {
        let timeout_first = "test.cause.timeout-first";
        let j = register(timeout_first, RunKind::Command).expect("timeout-first job");
        assert_eq!(j.claim_outcome(RunOutcome::Timeout), RunOutcome::Timeout);
        assert!(cancel(timeout_first), "超时后迟到的取消请求仍然会收拾进程");
        finish(
            timeout_first,
            "test.package.cause.timeout-first",
            "timeout-first".into(),
            &j,
            None,
            0,
            Err(Failure::new(
                RunOutcome::Timeout,
                RunStage::AwaitResponse,
                "插件响应超时（30 秒）",
            )),
        );

        let cancel_first = "test.cause.cancel-first";
        let j2 = register(cancel_first, RunKind::Command).expect("cancel-first job");
        assert!(cancel(cancel_first));
        assert_eq!(
            j2.claim_outcome(RunOutcome::Timeout),
            RunOutcome::Cancelled,
            "取消先到，后到的超时不能翻案"
        );
        finish(
            cancel_first,
            "test.package.cause.cancel-first",
            "cancel-first".into(),
            &j2,
            None,
            0,
            Err(Failure::new(
                RunOutcome::Timeout,
                RunStage::AwaitResponse,
                "插件响应超时（30 秒）",
            )),
        );

        let outcomes = poll();
        let t = outcomes
            .iter()
            .find(|o| o.id == timeout_first)
            .expect("timeout-first queued");
        assert_eq!(t.outcome, RunOutcome::Timeout);
        assert!(!t.cancelled, "超时后迟到取消不能把结果静默吞掉");
        let c = outcomes
            .iter()
            .find(|o| o.id == cancel_first)
            .expect("cancel-first queued");
        assert_eq!(c.outcome, RunOutcome::Cancelled);
        assert!(c.cancelled);
    }

    /// M57 的另一半：解码点必须接在**这条**线程上（`run_command` 跑在 `start_*` 起的
    /// 后台线程里）。UI 那一侧的对偶断言在 `ui::info_panel::plugin_output`。
    fn action_fixture(id: &str, run_key: &str, actions: &str) -> Extension {
        use crate::core::ext::Manifest;
        let manifest = Manifest::parse(&format!(
            r#"{{"schema":1,"id":"{id}","name":"P","version":"1.0.0","protocol":2,
                "min_host":"0.0.1","kind":"command","entry":"x.exe",
                "capabilities":[],"platforms":["windows-x64"]{actions}}}"#
        ))
        .expect("动作夹具清单");
        Extension {
            manifest,
            dir: PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: "P".into(),
            package_name: "P".into(),
            run_key: run_key.into(),
        }
    }

    #[test]
    fn action_registry_generates_a_legacy_action_for_unannotated_commands() {
        let ext = action_fixture("act.reg.legacy", "act.reg.legacy:main", "");
        let registry = ActionRegistry::build(&[ext]);
        let binding = registry
            .lookup("act.reg.legacy:main")
            .expect("旧命令仍按 run_key 可查");
        assert!(binding.legacy, "无 actions 声明必须落到 legacy 兼容动作");
        assert_eq!(binding.spec.id, "act.reg.legacy:main");
        assert!(binding.supported);
        assert!(registry.validate("act.reg.legacy:main", &[]).is_ok());
        assert!(registry.lookup("act.reg.legacy.unknown").is_err());
    }

    #[test]
    fn action_registry_rejects_session_execution_but_keeps_it_listed() {
        let ext = action_fixture(
            "act.reg.session",
            "act.reg.session",
            r#","actions":[{"id":"act.reg.session.run","version":1,"mode":"session",
                "params":[],"inputs":[],"outputs":[]}]"#,
        );
        let registry = ActionRegistry::build(&[ext]);
        assert_eq!(registry.bindings().len(), 1, "session 动作仍可发现");
        let err = registry
            .validate("act.reg.session.run", &[])
            .expect_err("session 只解析、不执行");
        assert_eq!(err.code, "unsupported");
    }

    #[test]
    fn action_registry_validates_parameters_before_any_process_start() {
        let ext = action_fixture(
            "act.reg.params",
            "act.reg.params",
            r#","actions":[{"id":"act.reg.params.run","version":1,"mode":"once",
                "params":[{"key":"level","label":"级别","type":"int","min":0,"max":9,"required":true}],
                "inputs":[],"outputs":[]}]"#,
        );
        let registry = ActionRegistry::build(&[ext]);
        let err = registry
            .validate("act.reg.params.run", &[])
            .expect_err("缺必填参数必须拒");
        assert_eq!(err.code, "invalid_request");
        let err = registry
            .validate("act.reg.params.run", &[("level".into(), "10".into())])
            .expect_err("越界必须拒");
        assert_eq!(err.code, "invalid_request");
        let values = registry
            .validate("act.reg.params.run", &[("level".into(), "3".into())])
            .expect("合法值应通过")
            .1;
        assert_eq!(values[0].1, crate::core::action::ParamValue::Int(3));
    }

    #[test]
    fn action_dispatch_errors_map_run_outcomes_to_stable_codes() {
        let err = ActionDispatchError::from_failure(&Failure::new(
            RunOutcome::Timeout,
            RunStage::AwaitResponse,
            "插件响应超时",
        ));
        assert_eq!(err.code, "timeout");
        let err = ActionDispatchError::from_failure(&Failure::reported("这图我不处理"));
        assert_eq!(err.code, "rejected");
    }

    #[test]
    fn mixed_event_and_terminal_frame_is_rejected() {
        let mixed = r#"{"event":"progress","completed":1,"total":2,
            "protocol":2,"ok":true,"text":"done"}"#;
        let err = classify_response_frame(mixed).expect_err("混帧不能既当事件又当终局");
        assert_eq!(err.outcome, RunOutcome::ProtocolError);
        assert!(err.text.contains("混帧"), "{err}");
    }

    #[test]
    fn outputs_are_decoded_before_the_result_leaves_this_thread() {
        let src = include_str!("run.rs");
        let prod = &src[..src.find("\n#[cfg(test)]").unwrap_or(src.len())];
        assert!(
            prod.contains("decode_outputs(resp.outputs)"),
            "结构化输出的解码没接在回包线程上——结果又会带着 base64 进 UI"
        );
        assert!(
            prod.contains("Err(e) => (Vec::new(), Some(e))"),
            "解码失败的原因必须随结果带回去，而不是在这一层吞掉"
        );
    }
}
