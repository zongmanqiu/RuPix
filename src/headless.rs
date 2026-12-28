//! 无头命令面（m293）：不开窗、结构化输出、一次调用一个短命进程。
//!
//! # 它是什么
//!
//! `--probe-decode` 是诊断探针，输出是人读的一行文本；本模块是给它旁边的**正式命令面**：
//! `list` / `metadata` / `thumbnail` / `render` / `list-formats` 五个纯读动词，
//! 各回**一行 JSON**，供进程外的适配器（MCP 等）转调。适配器自己持有会话与生命周期，
//! RuPix 侧不常驻、不监听端口、不建窗、不进单实例闸门。
//!
//! # 三条不许破的规矩
//!
//! 1. **共用解码链**：像素一律走 [`crate::core::decode::probe_decode`] /
//!    [`crate::core::decode::probe_thumb`]，本模块不装第二套后端、不碰解码器 ABI。
//!    后端由 `main` 在一切分支之前调 `install_decode_stack()` 装好，全进程只有那一处。
//! 2. **stdout 恰好一行 JSON**：本模块只**产出**那一行字符串，打印归 `main` 这条
//!    bin 真入口（与老探针同处；lib 里不许有打印宏，卫生门禁盯着）。日志走
//!    `platform::logging` 的落盘 sink，不进 stdout。适配器按一行读，多一行就是坏契约。
//! 3. **失败也回一行 JSON**：不靠 stderr 判成败，`code` 字段与进程退出码同值。
//!
//! # 为什么不落盘出像素
//!
//! v1 把 PNG 以 base64 内联在 JSON 里：不产生临时文件、不必定谁清理、并发调用互不踩踏，
//! 也不碰 `core::paths` 那条「外部目录一个字节都不碰」的纪律。代价是大图的一行 JSON
//! 会变长，用 [`MAX_PIXELS`] 兜住；真要流式交付像素是阶段 3 的事。
//!
//! ★ m305 订正：上面「不产生临时文件」只覆盖**出像素的三个动词 + 目录输入**。
//! `--list` 吃压缩包时会经 `core::archive::resolve` 落一层到 `<exe>/temp/`，归属见
//! [`cmd_list`] 的注释——这是唯一写盘的一条路，其余三动词仍然零临时文件。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::cli::{Generate, Headless, HeadlessCmd};
use crate::core::action;
use crate::core::ext_protocol::ReadyBlock;
use crate::core::ext_run::{RunId, RunKind, RunOutcome, RunStage};
use crate::core::generator::{
    analyze_input, validate_candidate, CandidateCarrier, CandidateFormat, CandidateImage,
    ExecutionState, GeneratorErrorKind, GeneratorFailure, ResourceBudget, SaveMode, SaveRequest,
};
use crate::core::json;
use crate::core::session::{
    PanelEvent, ProviderStep, ScriptedProvider, SessionError, SessionPermission, SessionRegistry,
    ViewModel,
};
use crate::decoders::Health;
use crate::extensions::generator::{
    commit_save_plan_audited, run_local_generator, LocalGeneratorRequest,
};
use crate::extensions::run::{ActionRegistry, JobOutput};
use crate::extensions::session::{builtin_panel_probe, view_model_from_ready_block};
use crate::platform::pipe;

/// 退出码：成功。
pub const EXIT_OK: i32 = 0;
/// 退出码：参数错（动词出现过但没拿到路径）。
pub const EXIT_ARG: i32 = 2;
/// 退出码：读写 / 解码 / 编码失败。
pub const EXIT_FAIL: i32 = 3;
/// 退出码：上限拒绝（清单过长、像素过大）。
pub const EXIT_LIMIT: i32 = 4;

/// 一次 `list` 最多回多少条：stdout 是一行，不能让一个几万项的目录把适配器撑住。
pub const MAX_LIST_ENTRIES: usize = 10_000;
/// 一次出像素最多多少像素（含 alpha 的 RGBA8 与 PNG 都在内存里，先兜一道）。
pub const MAX_PIXELS: u64 = 32_000_000;

/// 执行一条无头请求：返回 `(退出码, 那一行 JSON)`，**不打印**。
///
/// 纯函数是刻意的：`stdout 恰好一行` 这条契约要能被单测直接盯住，而不是靠
/// 「跑一遍 exe 看输出」；打印只发生在 bin 真入口，lib 里零个打印宏。
pub fn run(req: &Headless) -> (i32, String) {
    // ui-state / ui-input 不走本地解码：连常驻宿主的命名管道。
    match req.cmd {
        HeadlessCmd::UiState => return cmd_ui_state(),
        HeadlessCmd::UiInput => return cmd_ui_input(req),
        HeadlessCmd::UiDrive => return cmd_ui_drive(req),
        HeadlessCmd::EventProvider => return cmd_event_provider(req),
        _ => {}
    }
    match execute(req) {
        Ok(fields) => (EXIT_OK, format_response(Some(req.cmd), EXIT_OK, &fields)),
        Err((code, msg)) => (
            code,
            format_response(Some(req.cmd), code, &format!(",\"error\":{}", quote(&msg))),
        ),
    }
}

/// `--ui-state`：连到常驻宿主的 UI 自测管道，取当前画面状态的一行 JSON。
fn cmd_ui_state() -> (i32, String) {
    probe_roundtrip(HeadlessCmd::UiState, br#"{"cmd":"ui-state"}"#)
}

/// `--ui-input <json>`：把白名单事件送进活动看图窗。
///
/// 事件 JSON 由调用方给出（如 `{"kind":"wheel","dx":0,"dy":120}`），包进
/// `{"cmd":"ui-input","event":<json>}` 发管道；白名单校验在宿主侧
/// `core::ui_probe::parse_event`——CLI 不预先判定，错误由服务端回包统一表达。
fn cmd_ui_input(req: &Headless) -> (i32, String) {
    let Some(event_json) = req.input_json.as_deref() else {
        return (
            EXIT_ARG,
            format_response(
                Some(HeadlessCmd::UiInput),
                EXIT_ARG,
                ",\"error\":\"用法：rupix.exe --ui-input <事件 JSON>\"",
            ),
        );
    };
    // 用自家 JSON 解析器验证输入是合法对象，再把原文嵌进请求——避免拼接出非法 JSON。
    if crate::core::json::parse(event_json).map(|v| matches!(v, crate::core::json::Value::Obj(_)))
        != Ok(true)
    {
        return (
            EXIT_ARG,
            format_response(
                Some(HeadlessCmd::UiInput),
                EXIT_ARG,
                ",\"error\":\"事件必须是 JSON 对象\"",
            ),
        );
    }
    let request = format!("{{\"cmd\":\"ui-input\",\"event\":{event_json}}}");
    probe_roundtrip(HeadlessCmd::UiInput, request.as_bytes())
}

/// `--ui-drive <json>`：把**动作序列**送进活动看图窗（m393 / C10）。
///
/// 序列元素仍逐元素过 `core::ui_probe::parse_event` 的白名单精确键校验（与
/// `--ui-input` 同口径，不额外放宽字段）——序列只是「按序投递一批事件」的容器，
/// 白名单边界在宿主侧 `handle_ui_probe` 的 `cmd:"ui-drive"` 分支里，由
/// [`crate::core::ui_probe::parse_actions`] 统一校验，非法元素回 code=2。
fn cmd_ui_drive(req: &Headless) -> (i32, String) {
    let Some(seq_json) = req.drive_json.as_deref() else {
        return (
            EXIT_ARG,
            format_response(
                Some(HeadlessCmd::UiDrive),
                EXIT_ARG,
                ",\"error\":\"用法：rupix.exe --ui-drive <动作序列 JSON>\",\"required\":true",
            ),
        );
    };
    // 与 --ui-input 同口径：CLI 只做「合法 JSON 对象」校验，白名单在宿主逐元素校验。
    let v =
        match crate::core::json::parse(seq_json) {
            Ok(v) => v,
            Err(_) => return (
                EXIT_ARG,
                format_response(
                    Some(HeadlessCmd::UiDrive),
                    EXIT_ARG,
                    ",\"error\":\"动作序列必须是 JSON 对象（含 actions 数组）\",\"required\":true",
                ),
            ),
        };
    if !matches!(v, crate::core::json::Value::Obj(_)) {
        return (
            EXIT_ARG,
            format_response(
                Some(HeadlessCmd::UiDrive),
                EXIT_ARG,
                ",\"error\":\"动作序列必须是 JSON 对象（含 actions 数组）\",\"required\":true",
            ),
        );
    }
    let request = format!("{{\"cmd\":\"ui-drive\",\"actions\":{seq_json}}}");
    probe_roundtrip(HeadlessCmd::UiDrive, request.as_bytes())
}

/// UI 自测通道的一次请求-响应往返。
///
/// 服务端回的**已经是**完整包络（`ok/cmd/code` + 状态字段），这里原样透传，不再包一层。
/// 宿主没开 `ui_probe=1` ⇒ 管道不存在 ⇒ `code=3` + 人读原因，与「读文件失败」同档。
fn probe_roundtrip(cmd: HeadlessCmd, request: &[u8]) -> (i32, String) {
    use crate::platform::pipe::Connection;
    let name = r"\\.\pipe\rupix-ext-ui-probe";
    let mut conn = match Connection::connect(name, 500) {
        Ok(c) => c,
        Err(e) => {
            return (
                EXIT_FAIL,
                format_response(
                    Some(cmd),
                    EXIT_FAIL,
                    &format!(
                        ",\"error\":{}",
                        quote(&format!("连不上 UI 自测管道（宿主未开 ui_probe=1）: {e}"))
                    ),
                ),
            )
        }
    };
    if let Err(e) = conn.write_frame(request) {
        return (
            EXIT_FAIL,
            format_response(
                Some(cmd),
                EXIT_FAIL,
                &format!(",\"error\":{}", quote(&format!("写请求失败: {e}"))),
            ),
        );
    }
    match conn.read_frame() {
        Ok(resp) => match String::from_utf8(resp) {
            Ok(line) => {
                // 服务端回的是完整包络；用退出码字段决定本进程的退出码，保持 code 同值。
                let code = crate::core::json::parse(&line)
                    .ok()
                    .and_then(|v| v.get("code").cloned())
                    .and_then(|v| match v {
                        crate::core::json::Value::Num(n) => Some(n as i32),
                        _ => None,
                    })
                    .unwrap_or(EXIT_FAIL);
                (code, line)
            }
            Err(_) => (
                EXIT_FAIL,
                format_response(Some(cmd), EXIT_FAIL, ",\"error\":\"响应不是 UTF-8\""),
            ),
        },
        Err(e) => (
            EXIT_FAIL,
            format_response(
                Some(cmd),
                EXIT_FAIL,
                &format!(",\"error\":{}", quote(&format!("读响应失败: {e}"))),
            ),
        ),
    }
}

/// 参数缺路径时用：动词还不知道，回 `cmd:null` + 退出码 2，形状与 `run` 一致。
pub fn arg_error(msg: &str) -> (i32, String) {
    (
        EXIT_ARG,
        format_response(None, EXIT_ARG, &format!(",\"error\":{}", quote(msg))),
    )
}

/// 统一一行 JSON。`fields` 是逗号开头的附加字段串（调用方负责转义与拼装）。
///
/// `code` 恒在：成功 0，失败与退出码同值。把成败判据也放进机器可读的那一行，
/// 而不是让适配器去猜 stderr 里有没有 warn。
pub fn format_response(cmd: Option<HeadlessCmd>, code: i32, fields: &str) -> String {
    format_response_named(cmd.map(HeadlessCmd::name), code, fields)
}

/// 与 [`format_response`] 同款包络，但 `cmd` 是任意稳定字符串（不是 CLI 动词枚举）。
/// 供 UI 自测通道（m353）用：`ui-state` / `ui-input` 走命名管道，不是短命 CLI 动词，
/// 不能塞进 `HeadlessCmd` 枚举——塞进去会让 `rupix.exe --ui-state` 变成一条假动词。
pub fn format_response_named(cmd: Option<&str>, code: i32, fields: &str) -> String {
    let cmd_json = match cmd {
        Some(c) => quote(c),
        None => "null".to_string(),
    };
    format!(
        "{{\"ok\":{},\"cmd\":{cmd_json},\"code\":{code}{fields}}}",
        if code == EXIT_OK { "true" } else { "false" }
    )
}

/// JSON 字符串转义。与 `core::ext_protocol::quote` 同款（那份是私有的，不跨模块复用）。
/// 非 ASCII 原样保留——路径里有中文是常态，转成 `\u` 只会让输出更难读。
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 标准 base64（RFC 4648），只在 PNG 内联这一处用，不引新依赖。
pub fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | data[i + 2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(TABLE[(n >> 6) as usize & 63] as char);
        out.push(TABLE[n as usize & 63] as char);
        i += 3;
    }
    match data.len() - i {
        1 => {
            let n = (data[i] as u32) << 16;
            out.push(TABLE[(n >> 18) as usize & 63] as char);
            out.push(TABLE[(n >> 12) as usize & 63] as char);
            out.push_str("==");
        }
        2 => {
            let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
            out.push(TABLE[(n >> 18) as usize & 63] as char);
            out.push(TABLE[(n >> 12) as usize & 63] as char);
            out.push(TABLE[(n >> 6) as usize & 63] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// 执行动词，成功回「逗号开头的附加字段串」，失败回「退出码 + 人读原因」。
fn execute(req: &Headless) -> Result<String, (i32, String)> {
    match req.cmd {
        HeadlessCmd::List => cmd_list(&req.path),
        HeadlessCmd::Metadata => cmd_metadata(&req.path),
        HeadlessCmd::Thumbnail => cmd_pixels(&req.path, None, true),
        HeadlessCmd::Render => cmd_pixels(&req.path, req.target, false),
        HeadlessCmd::ListFormats => cmd_list_formats(),
        HeadlessCmd::SelfCheck => cmd_self_check(),
        HeadlessCmd::ListActions => cmd_list_actions(),
        HeadlessCmd::SessionProbe => cmd_session_probe(),
        // ui-state / ui-input / ui-drive / event-provider 在 run() 里已走管道客户端；execute()
        // 是纯本地解码路径，到这里只可能是内部误用——明确报错，绝不静默回空。
        HeadlessCmd::UiState
        | HeadlessCmd::UiInput
        | HeadlessCmd::UiDrive
        | HeadlessCmd::EventProvider => Err((EXIT_FAIL, "管道动词必须走专用客户端".to_string())),
    }
}

/// 只读自检：账本是否降级，以及最近至多 20 条已提交记录（原样嵌为 JSON 数组元素）。
/// 不写盘、不联网、不改授权；没有账本目录是正常的新装状态，返回空列表与 ok。
fn cmd_self_check() -> Result<String, (i32, String)> {
    let recent = crate::platform::oplog::recent_records(20).map_err(|e| (EXIT_FAIL, e))?;
    let degraded = crate::platform::oplog::degraded_reason();
    let status = if degraded.is_some() { "degraded" } else { "ok" };
    let reason = degraded.map(|r| quote(&r)).unwrap_or_else(|| "null".into());
    let mut fields = format!(
        ",\"audit\":{{\"status\":{},\"degraded_reason\":{reason},\"recent_count\":{},\"recent\":[",
        quote(status),
        recent.len()
    );
    fields.push_str(&recent.join(","));
    fields.push_str("]}");
    let provider_summary = run_builtin_provider(
        vec![
            ProviderStep::Progress {
                completed: 100,
                total: 100,
            },
            ProviderStep::Terminal {
                outcome: RunOutcome::Succeeded,
                stage: None,
                elapsed_ms: 12,
            },
        ],
        None,
    )
    .unwrap_or_default();
    let panel_event_count = builtin_panel_probe().run().len();
    let mut leases = SessionRegistry::new(1_000, 2);
    let lease = leases.issue("self-check", BTreeSet::new(), 0).ok();
    let crashed_reclaimed = lease.is_some_and(|token| leases.reclaim_crashed(token, 10).is_ok());
    fields.push_str(&format!(
        ",\"session\":{{\"providerSummary\":{},\"panelEventCount\":{},\"leaseCrashedReclaimed\":{}}}",
        quote(&provider_summary),
        panel_event_count,
        crashed_reclaimed
    ));
    Ok(fields)
}

/// 跑一份内置 provider 脚本直到终态；摘要是单行 key=value，便于诊断入口直接读。
fn run_builtin_provider(steps: Vec<ProviderStep>, cancel_at: Option<u64>) -> Option<String> {
    let mut provider =
        ScriptedProvider::new(RunId(9_001), RunKind::Command, Default::default(), steps);
    if let Some(at_ms) = cancel_at {
        let _ack = provider.request_cancel(at_ms);
    }
    while provider.next(0).is_some() {}
    provider.summary().map(|summary| summary.to_string())
}

/// `--session-probe`：真跑事件流、租约迁移与内置面板生命周期，回一行可读 JSON。
fn cmd_session_probe() -> Result<String, (i32, String)> {
    let normal_steps = vec![
        ProviderStep::Progress {
            completed: 25,
            total: 100,
        },
        ProviderStep::Heartbeat { elapsed_ms: 50 },
        ProviderStep::Progress {
            completed: 100,
            total: 100,
        },
        ProviderStep::Terminal {
            outcome: RunOutcome::Succeeded,
            stage: None,
            elapsed_ms: 120,
        },
    ];
    let cancelled_steps = vec![
        ProviderStep::Progress {
            completed: 20,
            total: 100,
        },
        ProviderStep::Heartbeat { elapsed_ms: 40 },
        ProviderStep::Terminal {
            outcome: RunOutcome::Cancelled,
            stage: Some(RunStage::AwaitResponse),
            elapsed_ms: 90,
        },
        ProviderStep::Progress {
            completed: 100,
            total: 100,
        },
        ProviderStep::Heartbeat { elapsed_ms: 200 },
    ];
    let normal = run_builtin_provider(normal_steps, None)
        .ok_or((EXIT_FAIL, "正常 provider 没有终态".to_string()))?;
    let cancelled = run_builtin_provider(cancelled_steps, Some(60))
        .ok_or((EXIT_FAIL, "取消 provider 没有终态".to_string()))?;

    let mut leases = SessionRegistry::new(1_000, 4);
    let issued = leases
        .issue(
            "session-probe",
            BTreeSet::from([SessionPermission::PublishPanelContent]),
            0,
        )
        .ok();
    let renewed = issued.and_then(|token| leases.renew(token, 100, 5_000).ok());
    let stale_rejected =
        issued.is_some_and(|token| leases.revoke(token, 100) == Err(SessionError::StaleToken));
    let revoked = renewed.is_some_and(|token| leases.revoke(token, 200).is_ok());

    let mut reaps = SessionRegistry::new(100, 2);
    let expired = reaps.issue("expire", BTreeSet::new(), 0).ok();
    let expired_reaped = expired.is_some_and(|token| reaps.reap_expired(100) == vec![token.id]);
    let crashed = reaps.issue("crash", BTreeSet::new(), 100).ok();
    let crashed_reclaimed = crashed.is_some_and(|token| reaps.reclaim_crashed(token, 110).is_ok());

    let mut panel = builtin_panel_probe();
    let panel_events = panel.run();
    let panel_text = panel_events
        .iter()
        .find_map(|event| match event {
            PanelEvent::Content(ViewModel::Text(text)) => Some(text.text.clone()),
            _ => None,
        })
        .unwrap_or_default();

    let samples = vec![
        ReadyBlock::Text {
            title: None,
            text: "text".to_string(),
        },
        ReadyBlock::Table {
            title: None,
            rows: vec![("k".to_string(), "v".to_string())],
        },
    ];
    let view_models: Vec<String> = samples
        .into_iter()
        .map(|block| quote(view_model_from_ready_block(block).kind().as_str()))
        .collect();

    Ok(format!(
        ",\"provider\":{{\"normal\":{},\"cancelled\":{}}},\
         \"lease\":{{\"issued\":{},\"renewed\":{},\"stale_rejected\":{},\
         \"revoked\":{},\"expired_reaped\":{},\"crashed_reclaimed\":{}}},\
         \"panel\":{{\"event_count\":{},\"text\":{}}},\
         \"viewModels\":[{}]",
        quote(&normal),
        quote(&cancelled),
        issued.is_some(),
        renewed.is_some(),
        stale_rejected,
        revoked,
        expired_reaped,
        crashed_reclaimed,
        panel_events.len(),
        quote(&panel_text),
        view_models.join(",")
    ))
}

/// 内置测试 provider：作为真子进程连宿主管道，发多帧事件再发最终响应。
/// 只在 `--event-provider` 下启动；老插件完全看不到这条路径。
fn cmd_event_provider(req: &Headless) -> (i32, String) {
    let result = event_provider_roundtrip(req);
    match result {
        Ok(fields) => (
            EXIT_OK,
            format_response(Some(HeadlessCmd::EventProvider), EXIT_OK, &fields),
        ),
        Err(message) => (
            EXIT_FAIL,
            format_response(
                Some(HeadlessCmd::EventProvider),
                EXIT_FAIL,
                &format!(",\"error\":{}", quote(&message)),
            ),
        ),
    }
}

fn event_provider_roundtrip(req: &Headless) -> Result<String, String> {
    let pipe_name = req.path.to_string_lossy();
    if pipe_name.is_empty() {
        return Err("内置事件 provider 缺少管道名".to_string());
    }
    let mut conn = pipe::Connection::connect(&pipe_name, 5_000)?;
    let request_bytes = conn.read_frame()?;
    let request_text =
        String::from_utf8(request_bytes).map_err(|e| format!("请求不是 UTF-8：{e}"))?;
    let request = json::parse(&request_text).map_err(|e| format!("请求不是合法 JSON：{e}"))?;
    let protocol = request
        .get("protocol")
        .and_then(json::Value::as_u64)
        .unwrap_or(2);
    let scenario = request
        .get("args")
        .and_then(json::Value::as_array)
        .and_then(|args| args.first())
        .and_then(json::Value::as_str)
        .unwrap_or("multi_ok");

    let mut frames = 0usize;
    for frame in [
        r#"{"event":"progress","completed":20,"total":100}"#,
        r#"{"event":"heartbeat","elapsed_ms":50}"#,
        r#"{"event":"progress","completed":60,"total":100}"#,
    ] {
        conn.write_frame(frame.as_bytes())?;
        frames += 1;
    }

    let final_frame = if scenario == "multi_cancel" {
        let cancel = conn.read_frame()?;
        let cancel_text =
            String::from_utf8(cancel).map_err(|e| format!("取消帧不是 UTF-8：{e}"))?;
        let cancel_event = json::parse(&cancel_text).ok().and_then(|root| {
            root.get("event")
                .and_then(json::Value::as_str)
                .map(str::to_string)
        });
        if cancel_event.as_deref() != Some("cancel_request") {
            return Err("插件收到非取消请求帧".to_string());
        }
        conn.write_frame(br#"{"event":"cancel_ack","accepted":true}"#)?;
        frames += 1;
        // 故意补发迟到事件：宿主必须在取消 ACK 后忽略它们。
        conn.write_frame(br#"{"event":"progress","completed":100,"total":100}"#)?;
        conn.write_frame(br#"{"event":"heartbeat","elapsed_ms":300}"#)?;
        frames += 2;
        format!("{{\"protocol\":{protocol},\"ok\":false,\"error\":\"cancelled by test\"}}")
    } else {
        format!(
            "{{\"protocol\":{protocol},\"ok\":true,\"text\":\"done\",\"outputs\":[{{\"type\":\"text\",\"text\":\"multi-frame\"}}]}}"
        )
    };
    conn.write_frame(final_frame.as_bytes())?;
    frames += 1;
    Ok(format!(
        ",\"scenario\":{},\"frames\":{}",
        quote(scenario),
        frames
    ))
}

/// `--list-actions`：只读列出已安装插件的动作与工具定义，不建窗、不联网、不写盘。
fn cmd_list_actions() -> Result<String, (i32, String)> {
    let cfg = crate::core::config::Config::load();
    let exts = crate::extensions::discover_configured(&cfg);
    list_actions_json_from(&ActionRegistry::build(&exts))
}

/// 从同一份 [`ActionRegistry`] 投影机器可读动作目录；纯函数，单测可直接盯住。
fn list_actions_json_from(registry: &ActionRegistry) -> Result<String, (i32, String)> {
    let bindings = registry.bindings();
    let mut fields = format!(",\"count\":{},\"actions\":[", bindings.len());
    for (i, binding) in bindings.iter().enumerate() {
        if i > 0 {
            fields.push(',');
        }
        let spec = &binding.spec;
        let reason = match &binding.unsupported_reason {
            Some(r) => quote(r),
            None => "null".into(),
        };
        let schema = action::input_schema_json(spec);
        fields.push_str(&format!(
            "{{\"id\":{},\"version\":{},\"plugin\":{},\"runKey\":{},\"title\":{},\
             \"description\":{},\"mode\":{},\"legacy\":{},\"supported\":{},\
             \"unsupportedReason\":{},\"params\":{},\"inputs\":{},\"outputs\":{},\
             \"toolDefinition\":{{\"name\":{},\"description\":{},\"inputSchema\":{}}}}}",
            quote(&spec.id),
            spec.version,
            quote(&binding.extension.manifest.id),
            quote(&binding.extension.run_key),
            quote(&spec.title),
            quote(&spec.description),
            quote(spec.mode.as_str()),
            binding.legacy,
            binding.supported,
            reason,
            action_params_json(&spec.params),
            action_inputs_json(&spec.inputs),
            action_outputs_json(&spec.outputs),
            quote(&tool_name(&spec.id)),
            quote(&spec.description),
            schema,
        ));
    }
    fields.push(']');
    Ok(fields)
}

fn tool_name(id: &str) -> String {
    let mut out: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if out.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn action_params_json(params: &[action::ParamSpec]) -> String {
    let mut out = String::from("[");
    for (i, p) in params.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let default = match &p.default {
            None => "null".to_string(),
            Some(action::ParamValue::Bool(b)) => b.to_string(),
            Some(action::ParamValue::Int(n)) => n.to_string(),
            Some(action::ParamValue::Text(s)) => quote(s),
        };
        let min = p
            .min
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into());
        let max = p
            .max
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into());
        let choices = p
            .choices
            .iter()
            .map(|s| quote(s))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&format!(
            "{{\"key\":{},\"label\":{},\"type\":{},\"required\":{},\
             \"default\":{},\"min\":{},\"max\":{},\"choices\":[{choices}]}}",
            quote(&p.key),
            quote(&p.label),
            quote(p.ty.as_str()),
            p.required,
            default,
            min,
            max,
        ));
    }
    out.push(']');
    out
}

fn action_inputs_json(inputs: &[action::InputSpec]) -> String {
    let mut out = String::from("[");
    for (i, input) in inputs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let max_pixels = input
            .max_pixels
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into());
        let max_bytes = input
            .max_bytes
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into());
        out.push_str(&format!(
            "{{\"name\":{},\"type\":{},\"required\":{},\"maxPixels\":{},\"maxBytes\":{}}}",
            quote(&input.name),
            quote(input.ty.as_str()),
            input.required,
            max_pixels,
            max_bytes,
        ));
    }
    out.push(']');
    out
}

fn action_outputs_json(outputs: &[action::OutputSpec]) -> String {
    let mut out = String::from("[");
    for (i, output) in outputs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let max_pixels = output
            .max_pixels
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into());
        let max_bytes = output
            .max_bytes
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".into());
        out.push_str(&format!(
            "{{\"type\":{},\"required\":{},\"multiple\":{},\
             \"maxPixels\":{},\"maxBytes\":{},\"mediaType\":{}}}",
            quote(output.ty.as_str()),
            output.required,
            output.multiple,
            max_pixels,
            max_bytes,
            quote(&output.media_type),
        ));
    }
    out.push(']');
    out
}

fn exit_code_for_action_error(code: &str) -> i32 {
    match code {
        "ok" => EXIT_OK,
        "invalid_request" | "unsupported" | "not_found" | "ambiguous" => EXIT_ARG,
        _ => EXIT_FAIL,
    }
}

fn action_error_fields(action: &str, code: &str, message: &str) -> String {
    format!(
        ",\"action\":{},\"status\":{},\"error\":{{\"code\":{},\"message\":{}}}",
        quote(action),
        quote(code),
        quote(code),
        quote(message)
    )
}

fn validated_params_json(values: &[(String, action::ParamValue)]) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let encoded = match value {
            action::ParamValue::Bool(b) => b.to_string(),
            action::ParamValue::Int(n) => n.to_string(),
            action::ParamValue::Text(s) => quote(s),
        };
        out.push_str(&format!("{}:{}", quote(key), encoded));
    }
    out.push('}');
    out
}

/// `--subscription-summary <json>...`：只读解析并合并多份订阅，展示统一目录效果；不联网、不下载。
pub fn subscription_summary(paths: &[PathBuf]) -> (i32, String) {
    if paths.is_empty() {
        return (
            EXIT_ARG,
            format_response_named(
                Some("subscription-summary"),
                EXIT_ARG,
                ",\"error\":\"用法：rupix.exe --subscription-summary <订阅 JSON> [--subscription-summary <订阅 JSON> ...]\"",
            ),
        );
    }
    let mut subs = Vec::with_capacity(paths.len());
    for path in paths {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                return (
                    EXIT_FAIL,
                    format_response_named(
                        Some("subscription-summary"),
                        EXIT_FAIL,
                        &format!(
                            ",\"error\":{}",
                            quote(&format!("读订阅 {} 失败：{e}", path.display()))
                        ),
                    ),
                );
            }
        };
        match crate::core::subscription::parse(&text) {
            Ok(sub) => subs.push(sub),
            Err(e) => {
                return (
                    EXIT_FAIL,
                    format_response_named(
                        Some("subscription-summary"),
                        EXIT_FAIL,
                        &format!(
                            ",\"error\":{}",
                            quote(&format!("订阅 {} 无效：{e}", path.display()))
                        ),
                    ),
                );
            }
        }
    }
    let summary = crate::core::subscription::summary_json(&subs);
    // summary_json 已是一行合法 JSON 对象；剥掉外层花括号后并进统一信封。
    let inner = summary
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or("");
    (EXIT_OK, format!("{{{inner}}}"))
}

/// `--run-plugin <action|run_key> [图片] [--action-arg key=value ...]`：
/// 统一走 [`ActionRegistry`] 的 lookup/execute，复用真实进程与账本；不弹窗、
/// 不写剪贴板/设置、不打开外部文件。无参数调用仍是老 run_key 语义。
pub fn run_plugin(
    plugin_id: &str,
    image_path: Option<&Path>,
    action_args: &[String],
) -> (i32, String) {
    match execute_plugin(plugin_id, image_path, action_args) {
        Ok((code, fields)) => (
            code,
            format_response_named(Some("run-plugin"), code, &fields),
        ),
        Err((code, fields)) => (
            code,
            format_response_named(Some("run-plugin"), code, &fields),
        ),
    }
}

fn needs_image_decode(spec: &action::ActionSpec) -> bool {
    spec.inputs
        .iter()
        .any(|input| input.ty == action::InputType::ImageRgba8)
}

fn run_plugin_identity_fields(ext: &crate::extensions::Extension) -> String {
    format!(
        "\"plugin\":{},\"runKey\":{}",
        quote(&ext.manifest.id),
        quote(&ext.run_key)
    )
}

fn execute_plugin(
    id: &str,
    image_path: Option<&Path>,
    action_args: &[String],
) -> Result<(i32, String), (i32, String)> {
    let fail = |code: &str, message: String| -> (i32, String) {
        (
            exit_code_for_action_error(code),
            action_error_fields(id, code, &message),
        )
    };
    if id.trim().is_empty() {
        return Err(fail(
            "invalid_request",
            "用法：rupix.exe --run-plugin <action 或 run_key> [图片] [--action-arg key=value ...]"
                .into(),
        ));
    }
    let raw_args =
        action::parse_cli_action_args(action_args).map_err(|e| fail("invalid_request", e))?;
    let cfg = crate::core::config::Config::load();
    let exts = crate::extensions::discover_configured(&cfg);
    let registry = ActionRegistry::build(&exts);
    let binding = registry.lookup(id).map_err(|e| fail(e.code, e.message))?;
    if !binding.supported {
        let reason = binding
            .unsupported_reason
            .as_deref()
            .unwrap_or("当前不支持该动作");
        return Err(fail("unsupported", reason.to_string()));
    }
    let declared_image =
        image_path.is_some() && (binding.legacy || needs_image_decode(&binding.spec));
    let effective_image_path = if declared_image {
        image_path.map(Path::to_path_buf)
    } else {
        None
    };

    let pix = match (declared_image, image_path) {
        (true, Some(path)) => {
            let decoded = crate::core::decode::probe_decode(path, 0, 0)
                .map_err(|e| fail("payload_rejected", format!("图片解码失败：{e}")))?;
            if decoded.region.is_some() {
                return Err(fail(
                    "invalid_request",
                    "无头插件只接受整图，不接受切片解码结果".into(),
                ));
            }
            let b = decoded.bitmap;
            if !crate::extensions::run::pixels_within_limit(b.width, b.height) {
                let message = "图片超过插件输入像素上限（8 MP）";
                return Err((
                    EXIT_LIMIT,
                    action_error_fields(id, "payload_rejected", message),
                ));
            }
            Some(crate::core::viewer::ForPlugin {
                path: path.to_path_buf(),
                width: b.width,
                height: b.height,
                rgba: std::sync::Arc::new(b.rgba),
                natural: decoded.natural,
                orient: (0, false, false),
            })
        }
        _ => None,
    };
    let (invocation, events, summary) = registry
        .execute_once_with_events(id, &raw_args, effective_image_path, pix)
        .map_err(|e| fail(e.code, e.message))?;
    let spec = &invocation.binding.spec;
    let JobOutput::Text {
        text,
        outputs,
        output_error,
        ..
    } = invocation.output
    else {
        return Err(fail("host_error", "该插件没有返回命令型结果".into()));
    };
    if let Some(e) = output_error {
        return Err(fail("payload_rejected", format!("插件输出无法显示：{e}")));
    }
    let validated = validated_params_json(&invocation.values);
    let identity = run_plugin_identity_fields(&invocation.binding.extension);
    let mut fields = format!(
        ",\"action\":{},{},\"legacy\":{},\
         \"status\":{},\"params\":{},\"text\":{},\"outputs\":[",
        quote(&spec.id),
        identity,
        invocation.binding.legacy,
        quote("ok"),
        validated,
        quote(&text)
    );
    for (i, block) in outputs.iter().enumerate() {
        if i > 0 {
            fields.push(',');
        }
        match block {
            crate::core::ext_protocol::ReadyBlock::Text { title, text } => {
                let title = title
                    .as_ref()
                    .map(|s| quote(s))
                    .unwrap_or_else(|| "null".into());
                fields.push_str(&format!(
                    "{{\"type\":\"text\",\"title\":{title},\"text\":{}}}",
                    quote(text)
                ));
            }
            crate::core::ext_protocol::ReadyBlock::Table { title, rows } => {
                let title = title
                    .as_ref()
                    .map(|s| quote(s))
                    .unwrap_or_else(|| "null".into());
                fields.push_str(&format!(
                    "{{\"type\":\"table\",\"title\":{title},\"rows\":["
                ));
                for (j, (k, v)) in rows.iter().enumerate() {
                    if j > 0 {
                        fields.push(',');
                    }
                    fields.push_str(&format!("[{},{}]", quote(k), quote(v)));
                }
                fields.push_str("]}");
            }
            crate::core::ext_protocol::ReadyBlock::Image {
                title,
                width,
                height,
                ..
            } => {
                let title = title
                    .as_ref()
                    .map(|s| quote(s))
                    .unwrap_or_else(|| "null".into());
                fields.push_str(&format!(
                    "{{\"type\":\"image\",\"title\":{title},\"width\":{width},\"height\":{height},\"inline\":false}}"
                ));
            }
        }
    }
    fields.push_str("]}");
    let summary_text = summary.map(|s| s.to_string()).unwrap_or_default();
    let view_models: Vec<String> = outputs
        .iter()
        .cloned()
        .map(|block| quote(view_model_from_ready_block(block).kind().as_str()))
        .collect();
    fields.push_str(&format!(
        ",\"eventCount\":{},\"summary\":{},\"viewModels\":[{}]",
        events.len(),
        quote(&summary_text),
        view_models.join(",")
    ));
    Ok((EXIT_OK, fields))
}

/// `--generate <exe 或已安装动作 id> --output <路径>`：真实生成器的无窗口入口。
///
/// 只有候选 PNG 通过生成契约、目标经过显式保存裁决并真实提交后，才回 `status:"ok"`；
/// 失败仍是 stdout 恰好一行 JSON，退出码与 `code` 同值。
pub fn generate(req: &Generate) -> (i32, String) {
    match execute_generate(req) {
        Ok((code, fields)) => (code, format_response_named(Some("generate"), code, &fields)),
        Err((code, fields)) => (code, format_response_named(Some("generate"), code, &fields)),
    }
}

fn generator_exit_code(kind: GeneratorErrorKind) -> i32 {
    match kind {
        GeneratorErrorKind::InvalidRequest
        | GeneratorErrorKind::Unsupported
        | GeneratorErrorKind::AlreadyExists => EXIT_ARG,
        GeneratorErrorKind::BudgetExceeded => EXIT_LIMIT,
        _ => EXIT_FAIL,
    }
}

fn generator_failure_fields(action: &str, failure: GeneratorFailure) -> (i32, String) {
    let code = generator_exit_code(failure.kind);
    (
        code,
        action_error_fields(action, failure.code(), &failure.detail),
    )
}

fn execute_generate(req: &Generate) -> Result<(i32, String), (i32, String)> {
    let fail = |action: &str, kind: GeneratorErrorKind, detail: String| {
        generator_failure_fields(action, GeneratorFailure::new(kind, detail))
    };
    if req.width == 0
        || req.height == 0
        || req.width > 256
        || req.height > 256
        || !matches!(req.scheme.as_str(), "mono" | "ocean" | "sunset")
    {
        return Err(fail(
            &req.action_id,
            GeneratorErrorKind::InvalidRequest,
            "生成参数必须落在 width/height 1..=256 且 scheme 为 mono/ocean/sunset".into(),
        ));
    }
    let Some(parent) = req.output.parent() else {
        return Err(fail(
            &req.action_id,
            GeneratorErrorKind::InvalidRequest,
            "保存目标缺少父目录".into(),
        ));
    };
    if parent.as_os_str().is_empty() || !parent.is_dir() {
        return Err(fail(
            &req.action_id,
            GeneratorErrorKind::InvalidRequest,
            format!("保存目录不存在：{}", parent.display()),
        ));
    }

    let (entry, cwd, action_id) = if req.entry.is_file() {
        let cwd = req.entry.parent().unwrap_or_else(|| Path::new("."));
        (req.entry.clone(), cwd.to_path_buf(), req.action_id.clone())
    } else {
        let cfg = crate::core::config::Config::load();
        let exts = crate::extensions::discover_configured(&cfg);
        let registry = ActionRegistry::build(&exts);
        let key = req.entry.to_string_lossy();
        let binding = registry.lookup(key.as_ref()).map_err(|e| {
            fail(
                &req.action_id,
                GeneratorErrorKind::InvalidRequest,
                e.message,
            )
        })?;
        if !binding.supported {
            return Err(fail(
                &binding.spec.id,
                GeneratorErrorKind::Unsupported,
                binding
                    .unsupported_reason
                    .clone()
                    .unwrap_or_else(|| "该生成动作当前不受支持".into()),
            ));
        }
        (
            binding
                .extension
                .dir
                .join(&binding.extension.manifest.entry),
            binding.extension.dir.clone(),
            binding.spec.id.clone(),
        )
    };

    let budget = ResourceBudget::default();
    let args = vec![
        format!("width={}", req.width),
        format!("height={}", req.height),
        format!("scheme={}", req.scheme),
    ];
    let capture = run_local_generator(
        &LocalGeneratorRequest {
            entry,
            cwd,
            action_id: action_id.clone(),
            protocol: 2,
            args,
        },
        budget,
    )
    .map_err(|e| generator_failure_fields(&action_id, e))?;

    let (width, height, _) =
        crate::core::ext_protocol::decode_png_rgba(&capture.png).map_err(|e| {
            generator_failure_fields(
                &action_id,
                GeneratorFailure::new(GeneratorErrorKind::BadFormat, e),
            )
        })?;
    let candidate = CandidateImage {
        resource_id: format!("{action_id}#1"),
        generation: 1,
        format: CandidateFormat::Png,
        carrier: CandidateCarrier::Inline,
        width,
        height,
        declared_alpha: None,
        bytes: capture.png.clone(),
    };
    let image = validate_candidate(
        &candidate,
        budget,
        ExecutionState {
            elapsed_ms: capture.elapsed_ms,
            cancelled: false,
        },
    )
    .map_err(|e| generator_failure_fields(&action_id, e))?;

    let plan = image
        .save_plan(&SaveRequest {
            target: req.output.clone(),
            mode: if req.overwrite {
                SaveMode::ExplicitOverwrite
            } else {
                SaveMode::NewFile
            },
            target_exists: req.output.exists(),
        })
        .map_err(|e| generator_failure_fields(&action_id, e))?;
    let saved = commit_save_plan_audited(&plan, &capture.png, &action_id)
        .map_err(|e| generator_failure_fields(&action_id, e))?;

    let analysis_fields = if req.analyze {
        let input = image
            .as_input("source")
            .map_err(|e| generator_failure_fields(&action_id, e))?;
        let analysis = analyze_input(&input);
        format!(
            ",\"analysis\":{{\"kind\":{},\"width\":{},\"height\":{},\"pixels\":{},\"alpha_pixels\":{},\"checksum\":{}}}",
            quote("image.rgba8.summary"),
            analysis.width,
            analysis.height,
            analysis.pixels,
            analysis.alpha_pixels,
            analysis.checksum
        )
    } else {
        String::new()
    };
    let generator_id = action_id.split('.').next().unwrap_or("generator");
    let resource = format!(
        "{{\"id\":{},\"generation\":{},\"type\":{},\"width\":{},\"height\":{},\"alpha\":{},\"bytes\":{}}}",
        quote(&image.resource_id),
        image.generation,
        quote(image.format.as_str()),
        image.width,
        image.height,
        image.has_alpha,
        image.byte_len
    );
    let saved_json = format!(
        "{{\"path\":{},\"bytes\":{},\"overwrite\":{},\"committed\":true}}",
        quote(&saved.path.display().to_string()),
        saved.bytes,
        saved.replaced
    );
    let text_field = capture
        .text
        .map(|text| format!(",\"generator_text\":{}", quote(&text)))
        .unwrap_or_default();
    Ok((
        EXIT_OK,
        format!(
            ",\"action\":{},\"generator\":{},\"status\":{},\"pid\":{},\"resource\":{},\"saved\":{},\"elapsed_ms\":{}{}{}",
            quote(&action_id),
            quote(generator_id),
            quote("ok"),
            capture.pid,
            resource,
            saved_json,
            capture.elapsed_ms,
            analysis_fields,
            text_field
        ),
    ))
}

/// `list-formats`：这台机器现在认哪些后缀。
///
/// 数据来源与设置页「解码器」三张卡**同源**：
/// - 内置：`core::formats::builtin_exts()`（今天只有 resvg 的 svg/svgz）；
/// - 解码器：`decoders::list_decoders()` 逐个 DLL 读 `iv_decoder_info()`。
///
/// 三条口径：
/// 1. `decoders` **不隐藏坏条目**——`health` / `enabled` 一并回，坏 DLL 是排查线索，
///    不是「这个格式不存在」。
/// 2. `formats` 只并**启用且加载成功**的自述后缀，与 `declared_exts()` 的「实际能开」
///    同一条判据；`count` 是它的长度。
/// 3. 没有解码器目录 / safe-mode 时**仍然成功**，只回内置两条——这不是错误，是新装状态。
///
/// 只读：不写盘、不建窗、不碰单实例闸门。代价与设置页扫一次解码器目录相同（逐个
/// `LoadLibrary` 读自述），只在用户显式调用时发生，不进启动路径。
fn cmd_list_formats() -> Result<String, (i32, String)> {
    let builtin = crate::core::formats::builtin_exts();
    let mut decoders = crate::decoders::list_decoders();
    decoders.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.file.cmp(&b.file)));

    let mut formats: BTreeSet<String> = builtin.iter().cloned().collect();
    for d in &decoders {
        if d.enabled && matches!(d.health, Health::Ok) {
            formats.extend(d.extensions.iter().cloned());
        }
    }
    let formats: Vec<String> = formats.into_iter().collect();
    let active = decoders
        .iter()
        .filter(|d| d.enabled && matches!(d.health, Health::Ok))
        .count();

    let mut fields = String::from(",\"builtin\":[");
    push_json_list(&mut fields, &builtin);
    fields.push_str("],\"decoders\":[");
    for (i, d) in decoders.iter().enumerate() {
        if i > 0 {
            fields.push(',');
        }
        let mut exts = d.extensions.clone();
        exts.sort();
        exts.dedup();
        fields.push_str(&format!(
            "{{\"id\":{},\"name\":{},\"file\":{},\"abi\":{},\"enabled\":{},\"health\":{},\"health_detail\":{},\"extensions\":[",
            quote(&d.id),
            quote(&d.display_name),
            quote(&d.file),
            d.abi
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".to_string()),
            d.enabled,
            quote(health_code(&d.health)),
            quote(&d.health.label()),
        ));
        push_json_list(&mut fields, &exts);
        fields.push_str("]}");
    }
    fields.push_str("],\"formats\":[");
    push_json_list(&mut fields, &formats);
    fields.push_str(&format!(
        "],\"count\":{},\"decoder_count\":{},\"active_decoder_count\":{}",
        formats.len(),
        decoders.len(),
        active
    ));
    Ok(fields)
}

/// 稳定的机器可读健康码（UI 文案会随语言变，JSON 契约不变）。
fn health_code(h: &Health) -> &'static str {
    match h {
        Health::Ok => "ok",
        Health::AbiMismatch { .. } => "abi-mismatch",
        Health::LoadSkipped => "load-skipped",
        Health::LoadFailed(_) => "load-failed",
    }
}

/// 逗号分隔的 JSON 字符串数组内容（调用方负责写 `[` / `]`）。
fn push_json_list(out: &mut String, items: &[String]) {
    for (i, s) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&quote(s));
    }
}

/// `list`：走与 UI 翻页**同一份** `core::gallery::listing`，所以「RuPix 认哪些图」
/// 在命令面与主窗里逐项一致；非图片不进清单，不另写一套后缀判定。
///
/// ★ m305：五个动词里**只有 `--list` 认压缩包**——它本来就以「目录」为输入，包经
/// [`crate::core::archive::resolve`] 落成真实目录后，这条腿一个字都不用改。像素类动词
/// 仍只吃本机真实路径，不给契约加「包内定位」第二套坐标系；适配器先 `list` 再把
/// `entries[].path` 交给 `--render`。
///
/// ★ **会话目录与 GUI 共用同一份**（`rupix-zip-<包哈希>/L<层哈希>/`），清理仍只有
/// `archive::cleanup_all` 一处（下一次 GUI 退出时收）。这里**绝不在退出时删**：
/// `entries[].path` 要跨进程活到适配器随后那次 `--render`，删了就是死路径；
/// 另起独立命名空间则会让同一个包落两份、并给「清理只有一处」开第二道口子。
fn cmd_list(dir: &Path) -> Result<String, (i32, String)> {
    let layer = crate::core::archive::resolve(dir)
        .map_err(|e| (EXIT_FAIL, format!("打开压缩包失败：{e}")))?;
    let actual = layer.dir.as_path();
    if !actual.is_dir() {
        return Err((EXIT_FAIL, format!("不是目录：{}", dir.display())));
    }
    // CBZ 是漫画容器：页序按「零填充数字段数值序」给（漫画阅读序），并排除 ComicInfo.xml
    // 元数据条目——与通用 ZIP 的「全条目按名字排」不同，这是 CBZ 的专用阅读面。
    let is_comic_cbz = dir.extension() == Some(std::ffi::OsStr::new("cbz"));
    let files: Vec<(PathBuf, u64, u64)> = if is_comic_cbz {
        crate::core::archive::comic_image_entries(actual)
    } else {
        let listing =
            crate::core::gallery::listing(actual, crate::core::gallery::SortSpec::DEFAULT);
        let mut files: Vec<(PathBuf, u64, u64)> = Vec::new();
        match listing {
            Ok(v) => {
                for p in v {
                    files.push((p, 0, 0));
                }
            }
            Err(err) => return Err((EXIT_FAIL, format!("读目录失败：{err:?}"))),
        }
        files
    };
    if files.len() > MAX_LIST_ENTRIES {
        return Err((
            EXIT_LIMIT,
            format!("清单 {} 条超过上限 {MAX_LIST_ENTRIES}", files.len()),
        ));
    }
    let mut s = format!(
        ",\"dir\":{},\"count\":{},\"entries\":[",
        quote(&actual.display().to_string()),
        files.len()
    );
    for (i, (p, _size, _mtime)) in files.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let meta = std::fs::metadata(p).ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = unix_secs(meta.as_ref().and_then(|m| m.modified().ok()));
        s.push_str(&format!(
            "{{\"path\":{},\"size\":{size},\"mtime\":{mtime}}}",
            quote(&p.display().to_string())
        ));
    }
    s.push(']');
    // 只对包追加：目录响应必须与 m293 逐字节一致。新增字段无条件追加会破坏
    // 「换来源后目录行为不变」这条判据，也让老适配器多做一次无谓的分支。
    if layer.from_archive {
        s.push_str(&format!(
            ",\"archive\":true,\"skipped\":{},\"truncated\":{}",
            layer.skipped,
            crate::core::archive::tree_truncated(actual),
        ));
    }
    Ok(s)
}

/// `metadata`：**不解码**。文件大小 / 修改时间 / 后缀 + 属性卡那六行 EXIF。
/// 尺寸与帧数在 `render` / `thumbnail` 的回答里——看元数据不该付一次整解的代价。
fn cmd_metadata(path: &Path) -> Result<String, (i32, String)> {
    let m = std::fs::metadata(path).map_err(|e| (EXIT_FAIL, format!("读文件失败：{e}")))?;
    let size = m.len();
    let mtime = unix_secs(m.modified().ok());
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let x = crate::platform::exif::read_exif(path);
    Ok(format!(
        ",\"path\":{},\"size\":{size},\"mtime\":{mtime},\"ext\":{},\"exif\":{{\
         \"capture_time\":{},\"camera\":{},\"lens\":{},\"exposure\":{},\
         \"focal\":{},\"gps\":{},\"orientation\":{}}}",
        quote(&path.display().to_string()),
        quote(&ext),
        quote(&x.capture_time),
        quote(&x.camera),
        quote(&x.lens),
        quote(&x.exposure),
        quote(&x.focal),
        quote(&x.gps),
        x.orientation,
    ))
}

/// 两个出像素的动词共用一条腿：探针解码 → PNG 编码 → base64 内联。
fn cmd_pixels(
    path: &Path,
    target: Option<(u32, u32)>,
    thumb: bool,
) -> Result<String, (i32, String)> {
    let d = if thumb {
        crate::core::decode::probe_thumb(
            path,
            crate::core::thumbs::THUMB_W,
            crate::core::thumbs::THUMB_H,
        )
    } else {
        let (w, h) = target.unwrap_or((0, 0));
        crate::core::decode::probe_decode(path, w, h)
    }
    .map_err(|e| (EXIT_FAIL, format!("解码失败：{e}")))?;

    let pixels = d.bitmap.width as u64 * d.bitmap.height as u64;
    if pixels > MAX_PIXELS {
        return Err((
            EXIT_LIMIT,
            format!("位图 {pixels} 像素超过上限 {MAX_PIXELS}"),
        ));
    }
    let png =
        crate::platform::clipboard::encode_png(d.bitmap.width, d.bitmap.height, &d.bitmap.rgba)
            .map_err(|e| (EXIT_FAIL, format!("PNG 编码失败：{e}")))?;

    Ok(format!(
        ",\"path\":{},\"natural\":[{},{}],\"width\":{},\"height\":{},\
         \"frames\":{},\"bytes\":{},\"mime\":\"image/png\",\"png_b64\":{}",
        quote(&path.display().to_string()),
        d.natural.0,
        d.natural.1,
        d.bitmap.width,
        d.bitmap.height,
        d.anim.count,
        png.len(),
        quote(&base64(&png)),
    ))
}

fn unix_secs(t: Option<std::time::SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一行 JSON 必须能被自家解析器读回去；`code` 与 `ok` 是同一件事的两种读法。
    #[test]
    fn response_is_parseable_one_line_json() {
        let line = format_response(Some(HeadlessCmd::List), EXIT_OK, ",\"count\":0");
        assert_eq!(line.lines().count(), 1, "stdout 只许一行");
        assert!(!line.contains('\n'));
        let v = crate::core::json::parse(&line).expect("自家 JSON 必须能解析");
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(v.get("cmd").and_then(|x| x.as_str()), Some("list"));
        assert_eq!(v.get("code").and_then(|x| x.as_i64()), Some(0));
        let bad = format_response(None, EXIT_ARG, ",\"error\":\"缺路径\"");
        let v = crate::core::json::parse(&bad).expect("失败响应也必须是一行合法 JSON");
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(false));
        assert_eq!(v.get("code").and_then(|x| x.as_i64()), Some(2));
    }

    /// 负向臂：若有人把日志拼进这行（多一个换行或前缀），判据当场红。
    #[test]
    fn response_has_no_log_prefix_or_trailing_text() {
        let line = format_response(Some(HeadlessCmd::Render), EXIT_OK, "");
        assert!(line.starts_with("{\"ok\":"), "日志不许排在 JSON 前面");
        assert!(line.ends_with('}'), "JSON 后面不许再挂东西");
    }

    /// `list-formats` 不带路径也必须成功；没有解码器时只回内置 svg/svgz。
    /// 这条同时钉住三件事：JSON 可解析、`count` 与 `formats` 同长、内置恒在。
    #[test]
    fn list_formats_reports_builtin_even_without_decoders() {
        let req = Headless {
            cmd: HeadlessCmd::ListFormats,
            path: std::path::PathBuf::new(),
            target: None,
            input_json: None,
            drive_json: None,
        };
        let (code, line) = run(&req);
        assert_eq!(code, EXIT_OK, "没有解码器目录不是错误：{line}");
        assert_eq!(line.lines().count(), 1, "stdout 只许一行");
        let v = crate::core::json::parse(&line).expect("自家 JSON 必须能解析");
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(
            v.get("cmd").and_then(|x| x.as_str()),
            Some("list-formats"),
            "cmd 是稳定契约，不许随 UI 文案改名"
        );
        let builtin: Vec<&str> = v
            .get("builtin")
            .and_then(|x| x.as_array())
            .expect("builtin 必须是数组")
            .iter()
            .filter_map(|x| x.as_str())
            .collect();
        assert_eq!(builtin, vec!["svg", "svgz"], "内置只有 resvg 两条");
        let formats = v
            .get("formats")
            .and_then(|x| x.as_array())
            .expect("formats 必须是数组");
        assert!(
            formats.iter().any(|x| x.as_str() == Some("svg")),
            "内置格式必须进并集"
        );
        assert_eq!(
            v.get("count").and_then(|x| x.as_u64()),
            Some(formats.len() as u64),
            "count 与 formats 必须同长"
        );
        assert!(
            v.get("decoders").and_then(|x| x.as_array()).is_some(),
            "decoders 字段必须在（空目录也要有空数组）"
        );
    }

    /// `quote` 要能扛中文路径、反斜杠、引号和控制字符，且转义后仍可解析。
    #[test]
    fn quote_roundtrips_through_own_parser() {
        let raw = "D:\\照片\\a \"b\".png\n";
        let line = format!("{{\"path\":{}}}", quote(raw));
        let v = crate::core::json::parse(&line).expect("转义后必须合法");
        assert_eq!(v.get("path").and_then(|x| x.as_str()), Some(raw));
    }

    /// base64 三条已知向量（长度 3 的倍数 / 余 1 / 余 2）都要对得上补齐规则。
    #[test]
    fn base64_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    /// 负向臂：换掉字母表或漏掉补齐，上面那条向量必须当场红（这里钉住补齐位）。
    #[test]
    fn base64_padding_is_not_optional() {
        assert!(base64(b"f").ends_with("=="));
        assert!(base64(b"fo").ends_with('='));
        assert!(!base64(b"foo").ends_with('='));
    }

    /// `list` 对空目录回 `count:0` 而不是报错；不依赖解码器 DLL。
    #[test]
    fn list_empty_dir_is_ok_not_error() {
        let dir = crate::core::paths::test_scratch_root().join("headless-empty");
        let _ = std::fs::create_dir_all(&dir);
        let req = Headless {
            cmd: HeadlessCmd::List,
            path: dir,
            target: None,
            input_json: None,
            drive_json: None,
        };
        let fields = cmd_list(&req.path).expect("空目录不该报错");
        let line = format_response(Some(HeadlessCmd::List), EXIT_OK, &fields);
        let v = crate::core::json::parse(&line).expect("合法 JSON");
        assert_eq!(v.get("count").and_then(|x| x.as_u64()), Some(0));
    }

    /// m395 / C12：CBZ 目录（经 resolve 落盘后）按零填充页序列出、排除 ComicInfo.xml 元数据。
    /// 钉住两件事：页面顺序是漫画阅读序（数值 1 < 2 < 3 < 10，即
    /// page-001 < page-02 < page-003 < page-010），且 ComicInfo.xml 不进阅读页清单。
    #[test]
    fn list_comic_cbz_orders_pages_zero_padded_and_excludes_meta() {
        use std::io::Write;
        let root = crate::core::paths::test_scratch_root();
        let cbz_path = root.join("headless-m395.cbz");
        let f = std::fs::File::create(&cbz_path).expect("造 CBZ 样本");
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for name in [
            "ComicInfo.xml",
            "page-001.jpg",
            "page-010.png",
            "page-003.jpg",
            "page-02.gif",
        ] {
            w.start_file(name, opts).expect("条目");
            w.write_all(b"comic").expect("写条目");
        }
        w.finish().expect("收尾");

        let fields = cmd_list(&cbz_path).expect("CBZ 目录该被认出来");
        let line = format_response(Some(HeadlessCmd::List), EXIT_OK, &fields);
        let v = crate::core::json::parse(&line).expect("合法 JSON");
        let entries = v
            .get("entries")
            .and_then(|x| x.as_array())
            .expect("entries 数组");
        let names: Vec<String> = entries
            .iter()
            .map(|e| {
                e.get("path")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string()
            })
            .map(|p| {
                let n = Path::new(&p)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                // 落盘条目带解壳展平前缀 `NNNN__`（archive 层内命名）；断言只比页名，
                // 前缀序号随容器内条目登记序走，写进期望值会脆。
                match n.split_once("__") {
                    Some((pre, rest))
                        if pre.len() == 4 && pre.chars().all(|c| c.is_ascii_digit()) =>
                    {
                        rest.to_string()
                    }
                    _ => n,
                }
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "page-001.jpg".to_string(),
                "page-02.gif".to_string(),
                "page-003.jpg".to_string(),
                "page-010.png".to_string(),
            ],
            "CBZ 阅读页序＝零填充数字段数值序（1<2<3<10），ComicInfo.xml 必须排除"
        );
        assert_eq!(
            v.get("count").and_then(|x| x.as_u64()),
            Some(4),
            "ComicInfo.xml 不许进 count"
        );
        let _ = std::fs::remove_file(&cbz_path).ok();
    }

    /// `metadata` 对不存在的文件回 code 3，且原因里不夹换行（否则 stdout 会多一行）。
    #[test]
    fn metadata_missing_file_is_code_3() {
        let req = Headless {
            cmd: HeadlessCmd::Metadata,
            path: std::path::PathBuf::from("definitely-not-here-9f3a.png"),
            target: None,
            input_json: None,
            drive_json: None,
        };
        let (code, msg) = execute(&req).unwrap_err();
        assert_eq!(code, EXIT_FAIL);
        let line = format_response(Some(req.cmd), code, &format!(",\"error\":{}", quote(&msg)));
        assert_eq!(line.lines().count(), 1);
        assert_eq!(
            crate::core::json::parse(&line)
                .unwrap()
                .get("code")
                .and_then(|x| x.as_i64()),
            Some(3)
        );
    }

    /// m305 负向臂：目录输入的响应不许因为「接了包」多出任何一个字段，
    /// `dir` 也必须是输入目录本身。把新增字段无条件追加、或把 dir 换成层目录，当场红。
    #[test]
    fn list_directory_response_is_unchanged_by_archive_support() {
        let dir = crate::core::paths::test_scratch_root().join("headless-m305-dir");
        let _ = std::fs::create_dir_all(&dir);
        let fields = cmd_list(&dir).expect("目录不该报错");
        assert!(!fields.contains("\"archive\""), "目录响应不许带 archive");
        assert!(!fields.contains("\"skipped\""), "目录响应不许带 skipped");
        assert!(
            !fields.contains("\"truncated\""),
            "目录响应不许带 truncated"
        );
        assert!(
            fields.contains(&format!("\"dir\":{}", quote(&dir.display().to_string()))),
            "dir 必须还是输入目录本身"
        );
        let line = format_response(Some(HeadlessCmd::List), EXIT_OK, &fields);
        assert_eq!(line.lines().count(), 1, "stdout 仍只许一行");
    }

    /// m305 正向臂：包输入经 resolve 落盘，响应带三个溯源字段，`entries[].path`
    /// 是落盘后的真实文件（适配器可直接拿去 `--render`）。
    #[test]
    fn list_archive_reports_provenance_and_real_paths() {
        use std::io::Write;
        let root = crate::core::paths::test_scratch_root();
        let zip_path = root.join("headless-m305.zip");
        let f = std::fs::File::create(&zip_path).expect("造样本包");
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        // 内置认 svg（不依赖运行时装载的解码器 DLL），.png 在 lib 单测里没人认领。
        for name in ["a.svg", "b.svg"] {
            w.start_file(name, opts).expect("条目");
            w.write_all(b"<svg/>").expect("写条目");
        }
        w.finish().expect("收尾");

        let fields = cmd_list(&zip_path).expect("包该被认出来");
        let line = format_response(Some(HeadlessCmd::List), EXIT_OK, &fields);
        let v = crate::core::json::parse(&line).expect("合法 JSON");
        assert_eq!(v.get("archive").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(v.get("count").and_then(|x| x.as_u64()), Some(2));
        assert!(v.get("skipped").is_some(), "跳过数必须有位置");
        assert!(v.get("truncated").is_some(), "树截断标记必须有位置");
        let entries = v
            .get("entries")
            .and_then(|x| x.as_array())
            .expect("entries 数组");
        assert_eq!(entries.len(), 2);
        assert!(
            entries.iter().all(|e| {
                e.get("path")
                    .and_then(|x| x.as_str())
                    .map(Path::new)
                    .is_some_and(|p| p.is_file())
            }),
            "entries[].path 必须是落盘后的真实文件"
        );
    }

    /// m305：无头进程**不许**在退出时删会话目录 —— `entries[].path` 要跨进程
    /// 活到适配器随后那次 `--render`。谁在这里加清理，先看到这条红，
    /// 而不是等适配器报「文件不存在」。
    #[test]
    fn headless_never_cleans_archive_sessions() {
        let all = include_str!("headless.rs");
        let prod = &all[..all.find("\n#[cfg(test)]").unwrap_or(all.len())];
        assert!(!prod.contains("cleanup_all("), "无头不许调全局清理");
        assert!(!prod.contains("remove_dir_all("), "无头不许删包会话目录");
    }

    /// `--ui-drive` 缺动作序列 JSON：回 code 2 的 `required` 错误，不静默成功。
    #[test]
    fn ui_drive_without_drive_json_returns_arg_code() {
        let req = Headless {
            cmd: HeadlessCmd::UiDrive,
            path: std::path::PathBuf::new(),
            target: None,
            input_json: None,
            drive_json: None,
        };
        let (code, line) = run(&req);
        assert_eq!(code, EXIT_ARG);
        let v = crate::core::json::parse(&line).expect("必须是一行合法 JSON");
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(false));
        assert_eq!(v.get("cmd").and_then(|x| x.as_str()), Some("ui-drive"));
        assert_eq!(v.get("code").and_then(|x| x.as_i64()), Some(2));
    }

    fn action_registry_fixture() -> crate::extensions::run::ActionRegistry {
        use crate::core::ext::Manifest;
        use crate::extensions::Extension;
        let manifest = Manifest::parse(
            r#"{"schema":1,"id":"headless.list","name":"列表夹具","version":"1.0.0",
                "protocol":1,"min_host":"0.0.1","kind":"command","entry":"x.exe",
                "capabilities":[],"platforms":["windows-x64"],
                "actions":[{"id":"headless.list.check","version":1,"title":"检查","mode":"once",
                  "params":[{"key":"level","label":"级别","type":"int","min":0,"max":9}],
                  "inputs":[],"outputs":[{"type":"text"}]}]}"#,
        )
        .expect("夹具清单");
        let ext = Extension {
            manifest,
            dir: std::path::PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: "列表夹具".into(),
            package_name: "列表夹具".into(),
            run_key: "headless.list".into(),
        };
        crate::extensions::run::ActionRegistry::build(&[ext])
    }

    #[test]
    fn run_plugin_success_identity_uses_manifest_id_and_run_key() {
        use crate::core::ext::Manifest;
        use crate::extensions::Extension;
        let manifest = Manifest::parse(
            r#"{"schema":1,"id":"fixture.manifest","name":"身份夹具","version":"1.0.0",
                "protocol":1,"min_host":"0.0.1","kind":"command","entry":"x.exe",
                "capabilities":[],"platforms":["windows-x64"]}"#,
        )
        .expect("夹具清单");
        let ext = Extension {
            manifest,
            dir: std::path::PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: "身份夹具".into(),
            package_name: "身份夹具".into(),
            run_key: "fixture.runkey".into(),
        };
        let fields = run_plugin_identity_fields(&ext);
        let line = format!("{{{fields}}}");
        let v = crate::core::json::parse(&line).expect("身份字段必须是合法 JSON");
        assert_eq!(
            v.get("plugin").and_then(|x| x.as_str()),
            Some("fixture.manifest")
        );
        assert_eq!(
            v.get("runKey").and_then(|x| x.as_str()),
            Some("fixture.runkey")
        );
    }

    #[test]
    fn run_plugin_resolves_binding_before_decoding_image() {
        let missing = std::path::Path::new("aud-p2-03-does-not-exist.png");
        let (code, line) = run_plugin("aud.p203.absent.action", Some(missing), &[]);
        assert_eq!(code, EXIT_ARG, "找不到动作应先于图片解码报错");
        let v = crate::core::json::parse(&line).expect("一行合法 JSON");
        let err = v.get("error").expect("error 字段");
        assert_eq!(err.get("code").and_then(|x| x.as_str()), Some("not_found"));
        assert!(
            !err.get("message")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .contains("图片解码失败"),
            "不该为未声明图片输入的动作先解码整图"
        );
    }

    #[test]
    fn run_plugin_image_decode_follows_declared_inputs() {
        let mut spec = action_registry_fixture().bindings()[0].spec.clone();
        assert!(
            !needs_image_decode(&spec),
            "没有 image.rgba8 输入的声明动作不该解码整图"
        );
        spec.inputs.push(action::InputSpec {
            name: "image".into(),
            ty: action::InputType::ImageRgba8,
            required: false,
            max_pixels: None,
            max_bytes: None,
        });
        assert!(needs_image_decode(&spec), "声明了 image.rgba8 才解码整图");
    }

    #[test]
    fn list_actions_json_derives_tool_input_schema_from_one_descriptor() {
        let registry = action_registry_fixture();
        let fields = list_actions_json_from(&registry).expect("列表应是纯只读成功");
        let line = format_response_named(Some("list-actions"), EXIT_OK, &fields);
        assert_eq!(line.lines().count(), 1);
        assert_eq!(
            crate::core::json::parse(&line)
                .expect("一行合法 JSON")
                .get("cmd")
                .and_then(|x| x.as_str()),
            Some("list-actions")
        );
        let v = crate::core::json::parse(&line).expect("一行合法 JSON");
        assert_eq!(v.get("code").and_then(|x| x.as_i64()), Some(0));
        assert_eq!(v.get("count").and_then(|x| x.as_i64()), Some(1));
        let actions = v
            .get("actions")
            .and_then(|x| x.as_array())
            .expect("actions 数组");
        assert_eq!(actions.len(), 1);
        let action = &actions[0];
        assert_eq!(
            action.get("id").and_then(|x| x.as_str()),
            Some("headless.list.check")
        );
        assert_eq!(action.get("legacy").and_then(|x| x.as_bool()), Some(false));
        let tool = action.get("toolDefinition").expect("工具定义字段");
        assert_eq!(
            tool.get("name").and_then(|x| x.as_str()),
            Some("headless_list_check")
        );
        let schema = tool.get("inputSchema").expect("inputSchema 字段");
        let props = schema.get("properties").expect("properties 字段");
        assert!(
            props.get("level").is_some(),
            "同一 descriptor 投影到工具 schema"
        );
    }

    #[test]
    fn action_error_exit_codes_are_stable() {
        assert_eq!(exit_code_for_action_error("ok"), EXIT_OK);
        assert_eq!(exit_code_for_action_error("invalid_request"), EXIT_ARG);
        assert_eq!(exit_code_for_action_error("unsupported"), EXIT_ARG);
        assert_eq!(exit_code_for_action_error("not_found"), EXIT_ARG);
        assert_eq!(exit_code_for_action_error("host_error"), EXIT_FAIL);
    }

    /// ui-drive 序列注入动词同样不许把会话目录清理或删目录（跨进程自测链路要活到后续步骤）。
    #[test]
    fn ui_drive_still_never_cleans_archive_sessions() {
        let all = include_str!("headless.rs");
        let prod = &all[..all.find("\n#[cfg(test)]").unwrap_or(all.len())];
        assert!(!prod.contains("cleanup_all("), "UI 自测动词不许调全局清理");
        assert!(!prod.contains("remove_dir_all("), "UI 自测动词不许删目录");
    }
}
