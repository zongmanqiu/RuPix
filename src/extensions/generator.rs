//! 生成动作的扩展侧无窗口适配层。
//!
//! 这里只把既有的 [`ActionInvocation`](crate::extensions::run::ActionInvocation) 结果投影成宿主已校验的资源，不接 CLI 参数、
//! 不建窗、不写盘。未来 GUI / CLI / MCP 入口应在统一动作执行后调用这里，避免各自
//! 解释插件回包。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::core::b64;
use crate::core::ext_protocol::{OutputBlock, ReadyBlock, Request, Response};
use crate::core::generator::{
    check_runtime, validate_candidate, CandidateCarrier, CandidateFormat, CandidateImage,
    ExecutionState, GeneratedImage, GeneratorAction, GeneratorErrorKind, GeneratorFailure,
    ResourceBudget, SavePlan,
};
use crate::core::oplog::{AuditEvent, HostAction, HostActionKind};
use crate::extensions::run::{ActionInvocation, JobOutput};
use crate::platform::{atomic_replace, job, pipe, process};

static GENERATOR_SEQ: AtomicU32 = AtomicU32::new(0);

/// 一次统一动作执行的生成产物；资源已经过宿主预算与格式校验。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorCompletion {
    pub action_id: String,
    pub images: Vec<GeneratedImage>,
}

/// 本地/已安装 generator exe 的一次调用描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalGeneratorRequest {
    pub entry: PathBuf,
    pub cwd: PathBuf,
    pub action_id: String,
    pub protocol: u32,
    pub args: Vec<String>,
}

/// 子进程真实回包的候选 PNG 与调用事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedCapture {
    pub png: Vec<u8>,
    pub text: Option<String>,
    pub pid: u32,
    pub elapsed_ms: u64,
}

/// 原子提交后的文件事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedImage {
    pub path: PathBuf,
    pub bytes: u64,
    pub replaced: bool,
}

/// 从统一动作绑定投影 generator 契约，GUI/CLI/MCP 共用同一判断。
pub fn bound_action(invocation: &ActionInvocation) -> Result<GeneratorAction, GeneratorFailure> {
    GeneratorAction::from_spec(invocation.binding.spec.clone())
}

/// 把命令动作返回的图片块收敛为候选资源；任何坏块都让整次生成明确失败。
pub fn headless_complete(
    invocation: &ActionInvocation,
    budget: ResourceBudget,
    state: ExecutionState,
) -> Result<GeneratorCompletion, GeneratorFailure> {
    check_runtime(state, budget)?;
    let action = bound_action(invocation)?;
    let JobOutput::Text {
        outputs,
        output_error,
        ..
    } = &invocation.output
    else {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "生成动作没有返回命令型结果",
        ));
    };
    if let Some(detail) = output_error {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            format!("插件输出无法显示：{detail}"),
        ));
    }

    let mut images = Vec::new();
    for (index, block) in outputs.iter().enumerate() {
        let ReadyBlock::Image {
            width,
            height,
            rgba,
            ..
        } = block
        else {
            continue;
        };
        let candidate = CandidateImage {
            resource_id: format!("{}#{index}", action.spec.id),
            generation: 1,
            format: CandidateFormat::Rgba8,
            carrier: CandidateCarrier::Inline,
            width: *width,
            height: *height,
            declared_alpha: None,
            bytes: rgba.clone(),
        };
        images.push(validate_candidate(&candidate, budget, state)?);
    }
    if images.is_empty() {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            "生成动作没有返回图片候选",
        ));
    }
    Ok(GeneratorCompletion {
        action_id: action.spec.id,
        images,
    })
}

/// 起一枚真实的 generator exe，走宿主创建的命名管道收一帧协议响应。
///
/// 不把插件的标准输出当协议：模板与正式插件都只认长度前缀帧，stdout/stderr 仍由
/// `platform::process` 按既有日志纪律处理。等待有总时限，超时/坏连接都带走子进程。
pub fn run_local_generator(
    req: &LocalGeneratorRequest,
    budget: ResourceBudget,
) -> Result<GeneratedCapture, GeneratorFailure> {
    check_runtime(ExecutionState::running(), budget)?;
    if !req.entry.is_file() || !req.cwd.is_dir() || req.action_id.is_empty() || req.protocol == 0 {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "generator 入口、工作目录、动作 id 或协议版本不合法",
        ));
    }
    let timeout = Duration::from_millis(budget.timeout_ms);
    let name = generator_pipe_name(&req.action_id);
    let server = pipe::PipeServer::create(&name).map_err(|e| {
        GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            format!("创建生成管道失败：{e}"),
        )
    })?;
    let (tx_accept, rx_accept) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx_accept.send(server.accept());
    });

    let args = vec![
        "--rupix-pipe".to_string(),
        name.clone(),
        "--rupix-protocol".to_string(),
        req.protocol.to_string(),
    ];
    let mut child = match process::spawn(&req.entry, &args, &req.cwd) {
        Ok(child) => child,
        Err(e) => {
            let _ = pipe::wake_accept(&name);
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::PayloadRejected,
                format!("启动 generator 失败：{e}"),
            ));
        }
    };
    // 进程组兜底：宿主退出或超时收尾时连孙进程一起带走，正常返回前也由 Drop 终结。
    let _job = match job::Job::create().and_then(|j| j.assign(child.pid()).map(move |()| j)) {
        Ok(j) => Some(j),
        Err(e) => {
            log::warn!(
                "generator {} 未能加入 Job Object（少一层兜底）：{e}",
                child.pid()
            );
            None
        }
    };
    let started = Instant::now();

    let mut conn = match rx_accept.recv_timeout(timeout) {
        Ok(Ok(conn)) => conn,
        Ok(Err(e)) => {
            let _ = pipe::wake_accept(&name);
            return Err(terminate_failure(
                &mut child,
                GeneratorErrorKind::PayloadRejected,
                format!("generator 未连接管道：{e}"),
            ));
        }
        Err(_) => {
            // 自连顶开挂在 ConnectNamedPipe 上的 accept 线程，让它的句柄与线程都退出。
            let _ = pipe::wake_accept(&name);
            return Err(terminate_failure(
                &mut child,
                GeneratorErrorKind::Timeout,
                "generator 连接管道超时",
            ));
        }
    };
    if conn.client_pid() != child.pid() {
        return Err(terminate_failure(
            &mut child,
            GeneratorErrorKind::PayloadRejected,
            "generator 管道被陌生进程连接，已拒绝",
        ));
    }

    let mut request = Request::new(req.action_id.clone(), "run", req.protocol);
    request.args = req.args.clone();
    if let Err(e) = conn.write_frame(request.to_json().as_bytes()) {
        return Err(terminate_failure(
            &mut child,
            GeneratorErrorKind::PayloadRejected,
            format!("写 generator 请求失败：{e}"),
        ));
    }

    let (tx_frame, rx_frame) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx_frame.send(conn.read_frame());
    });
    let remaining = timeout.saturating_sub(started.elapsed());
    let frame = match rx_frame.recv_timeout(remaining) {
        Ok(Ok(frame)) => frame,
        Ok(Err(e)) => {
            return Err(terminate_failure(
                &mut child,
                GeneratorErrorKind::PayloadRejected,
                format!("读 generator 回包失败：{e}"),
            ))
        }
        Err(_) => {
            return Err(terminate_failure(
                &mut child,
                GeneratorErrorKind::Timeout,
                "generator 响应超时",
            ))
        }
    };
    let elapsed_ms = elapsed_ms_since(started);
    let _ = child.terminate();

    let text = String::from_utf8(frame).map_err(|e| {
        GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            format!("generator 回包不是 UTF-8：{e}"),
        )
    })?;
    let response = Response::parse(&text).map_err(|e| {
        GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            format!("generator 回包解析失败：{e}"),
        )
    })?;
    if !response.ok {
        let detail = response
            .error
            .unwrap_or_else(|| "generator 拒绝本次运行".to_string());
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            detail,
        ));
    }
    let base64 = response.outputs.iter().find_map(|block| match block {
        OutputBlock::Image { format, base64, .. } if format.eq_ignore_ascii_case("png") => {
            Some(base64.clone())
        }
        _ => None,
    });
    let Some(base64) = base64 else {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            "generator 没有返回 PNG 候选",
        ));
    };
    let png = b64::decode(&base64).map_err(|e| {
        GeneratorFailure::new(
            GeneratorErrorKind::BadFormat,
            format!("候选图 base64 解不开：{e}"),
        )
    })?;
    if png.len() as u64 > budget.max_bytes {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::BudgetExceeded,
            format!("候选 PNG {} 字节超过上限 {}", png.len(), budget.max_bytes),
        ));
    }
    Ok(GeneratedCapture {
        png,
        text: response.text,
        pid: child.pid(),
        elapsed_ms,
    })
}

/// 按纯计划真实提交文件；任何失败都保住旧目标，临时件不残留。
pub fn commit_save_plan(plan: &SavePlan, bytes: &[u8]) -> Result<SavedImage, GeneratorFailure> {
    if plan.steps.first() != Some(&crate::core::generator::SaveStep::WriteTemp) {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "保存计划缺少写临时文件步骤",
        ));
    }
    let parent = plan.target.parent().ok_or_else(|| {
        GeneratorFailure::new(GeneratorErrorKind::InvalidRequest, "保存目标缺少父目录")
    })?;
    if !parent.is_dir() {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            format!("保存目录不存在：{}", parent.display()),
        ));
    }
    if plan.temp == plan.target || plan.backup.as_deref() == Some(plan.target.as_path()) {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "临时件或备份不能与目标同路径",
        ));
    }
    if plan.temp.exists() {
        std::fs::remove_file(&plan.temp).map_err(|e| io_failure("清理旧临时件", e))?;
    }
    let target_exists = plan.target.exists();
    if plan.mode == crate::core::generator::SaveMode::NewFile && target_exists {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::AlreadyExists,
            format!("目标已存在：{}", plan.target.display()),
        ));
    }
    if let Some(backup) = plan.backup.as_ref() {
        if target_exists && backup.exists() {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::PayloadRejected,
                format!("备份路径已被占用：{}", backup.display()),
            ));
        }
    }
    std::fs::write(&plan.temp, bytes).map_err(|e| {
        let _ = std::fs::remove_file(&plan.temp);
        io_failure("写临时件", e)
    })?;
    let written = match std::fs::metadata(&plan.temp) {
        Ok(meta) => meta.len(),
        Err(e) => {
            let _ = std::fs::remove_file(&plan.temp);
            return Err(io_failure("读临时件长度", e));
        }
    };
    if written != bytes.len() as u64 {
        let _ = std::fs::remove_file(&plan.temp);
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::PayloadRejected,
            format!("临时件长度不符：{written} ≠ {}", bytes.len()),
        ));
    }

    let mut moved_old = false;
    if let Some(backup) = plan.backup.as_ref() {
        if target_exists {
            std::fs::rename(&plan.target, backup).map_err(|e| {
                let _ = std::fs::remove_file(&plan.temp);
                io_failure("备份旧目标", e)
            })?;
            moved_old = true;
        }
    }
    if let Err(e) = atomic_replace::rename_with_retry(&plan.temp, &plan.target) {
        if moved_old {
            if let Some(backup) = plan.backup.as_ref() {
                if let Err(restore) = atomic_replace::rename_with_retry(backup, &plan.target) {
                    log::warn!("生成保存失败且旧目标恢复失败：{restore}");
                }
            }
        }
        let _ = std::fs::remove_file(&plan.temp);
        return Err(io_failure("原子提交", e));
    }
    if moved_old {
        if let Some(backup) = plan.backup.as_ref() {
            if let Err(e) = std::fs::remove_file(backup) {
                log::warn!("生成保存成功但备份清理失败：{e}");
            }
        }
    }
    Ok(SavedImage {
        path: plan.target.clone(),
        bytes: written,
        replaced: moved_old,
    })
}

/// 一次生成保存的账本终态；成功只在原子提交后记，失败带上真实原因。
pub fn generator_save_event(
    action_id: &str,
    result: &Result<SavedImage, GeneratorFailure>,
) -> AuditEvent {
    let (committed, detail) = match result {
        Ok(saved) => (
            true,
            format!(
                "generator_save action={action_id} path={} bytes={} replaced={}",
                saved.path.display(),
                saved.bytes,
                saved.replaced
            ),
        ),
        Err(e) => (
            false,
            format!(
                "generator_save action={action_id} code={} reason={}",
                e.code(),
                e.detail
            ),
        ),
    };
    AuditEvent::HostAction(HostAction {
        op_id: crate::platform::oplog::next_op_id(),
        run_id: None,
        plugin_id: action_id
            .split('.')
            .next()
            .unwrap_or("generator")
            .to_string(),
        action: HostActionKind::GeneratorSave,
        committed,
        detail: Some(detail),
    })
}

fn record_generator_save(action_id: &str, result: &Result<SavedImage, GeneratorFailure>) {
    let event = generator_save_event(action_id, result);
    if let Err(e) = crate::platform::oplog::append(&event) {
        log::warn!("[oplog] event={} verdict=degraded err={e}", event.name());
    }
}

/// 提交生成文件并记独立的 `GeneratorSave` 事件；账本写失败只降级，不改保存结果。
pub fn commit_save_plan_audited(
    plan: &SavePlan,
    bytes: &[u8],
    action_id: &str,
) -> Result<SavedImage, GeneratorFailure> {
    let result = commit_save_plan(plan, bytes);
    record_generator_save(action_id, &result);
    result
}

fn generator_pipe_name(action_id: &str) -> String {
    let seq = GENERATOR_SEQ.fetch_add(1, Ordering::Relaxed);
    let safe: String = action_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{}{}-gen-{}-{}",
        pipe::NAME_PREFIX,
        std::process::id(),
        safe,
        seq
    )
}

fn terminate_failure(
    child: &mut process::Child,
    kind: GeneratorErrorKind,
    detail: impl Into<String>,
) -> GeneratorFailure {
    let _ = child.terminate();
    GeneratorFailure::new(kind, detail)
}

fn elapsed_ms_since(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u64::MAX as u128) as u64
}

fn io_failure(action: &str, error: std::io::Error) -> GeneratorFailure {
    GeneratorFailure::new(
        GeneratorErrorKind::PayloadRejected,
        format!("{action}失败：{error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_module_uses_the_closed_generator_errors() {
        let kind = GeneratorErrorKind::PayloadRejected;
        assert_eq!(kind.code(), "payload_rejected");
    }

    #[test]
    fn generator_pipe_names_are_unique_and_prefixed() {
        let a = generator_pipe_name("demo.generate");
        let b = generator_pipe_name("demo.generate");
        assert!(a.starts_with(pipe::NAME_PREFIX));
        assert!(a.contains("demo.generate"));
        assert_ne!(a, b);
    }

    #[test]
    fn generator_save_event_closes_success_and_failure() {
        let saved = SavedImage {
            path: PathBuf::from("out.png"),
            bytes: 12,
            replaced: false,
        };
        let ok = generator_save_event("gen.draw", &Ok(saved)).encode_line(11);
        assert!(ok.contains("\"action\":\"generator_save\""));
        assert!(ok.contains("\"outcome\":\"committed\""));
        assert!(ok.contains("generator_save action=gen.draw"));
        assert!(ok.contains("bytes=12"));

        let err = GeneratorFailure::new(GeneratorErrorKind::AlreadyExists, "目标已存在");
        let failed = generator_save_event("gen.draw", &Err(err)).encode_line(12);
        assert!(failed.contains("\"outcome\":\"failed\""));
        assert!(failed.contains("code=already_exists"));
        assert!(failed.contains("目标已存在"));
    }
}
