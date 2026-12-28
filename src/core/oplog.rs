//! 操作账本的纯事件模型与单行 JSON 编码（无文件系统、无时钟，可无头测）。
//!
//! 账本只记信任边界上的结构化事实，不复制逐帧诊断日志：运行开始由宿主签发 `run_id`，
//! 运行结束只写最终胜出的闭合结果与失败阶段；安装、宿主实际副作用、解码器生命周期
//! 后续按同一信封追加。人话日志仍归 `platform::logging`。

use crate::core::ext_run::{RunKind, RunOutcome, RunStage};

pub const SCHEMA_VERSION: u32 = 1;

/// 插件运行开始：记录宿主这次准备以哪个包/版本/命令发起，以及 manifest 声明的能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRunStarted {
    pub run_id: u64,
    pub run_key: String,
    pub plugin_id: String,
    pub version: String,
    pub kind: RunKind,
    pub capabilities: Vec<String>,
}

/// 插件运行结束：结果、阶段、耗时由宿主观测；`text` 人话只留在界面/诊断日志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRunFinished {
    pub run_id: u64,
    pub run_key: String,
    pub plugin_id: String,
    pub version: String,
    pub kind: RunKind,
    pub outcome: RunOutcome,
    pub stage: Option<RunStage>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostActionKind {
    ClipboardWrite,
    OpenUrl,
    OpenImage,
    EditApply,
    SettingsWrite,
    GeneratorSave,
    /// 本体自更新提交/失败的账本事实（追加在末尾，旧编码逐字不变）。
    HostUpdate,
}

impl HostActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClipboardWrite => "clipboard_write",
            Self::OpenUrl => "open_url",
            Self::OpenImage => "open_image",
            Self::EditApply => "edit_apply",
            Self::SettingsWrite => "settings_write",
            Self::GeneratorSave => "generator_save",
            Self::HostUpdate => "host_update",
        }
    }
}

/// 宿主动作实际发生的结果：只记承诺已提交或已失败，不把插件“请求了”当成功。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAction {
    pub op_id: u64,
    pub run_id: Option<u64>,
    pub plugin_id: String,
    pub action: HostActionKind,
    pub committed: bool,
    pub detail: Option<String>,
}

/// 插件安装/升级线程的最终结果；`upgrade=true` 表示替换已有版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInstallFinished {
    pub op_id: u64,
    pub plugin_id: String,
    pub version: String,
    pub upgrade: bool,
    pub succeeded: bool,
    pub detail: Option<String>,
}

/// 解码器加载/拒载/挂死熔断等可信计算节点，不记每次普通渲染。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderEvent {
    Loaded,
    Rejected,
    HungDisabled,
}

impl DecoderEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loaded => "loaded",
            Self::Rejected => "rejected",
            Self::HungDisabled => "hung_disabled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoderLifecycle {
    pub op_id: u64,
    pub decoder_id: String,
    pub event: DecoderEvent,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditEvent {
    PluginRunStarted(PluginRunStarted),
    PluginRunFinished(PluginRunFinished),
    HostAction(HostAction),
    PluginInstallFinished(PluginInstallFinished),
    DecoderLifecycle(DecoderLifecycle),
}

fn json_opt(s: &Option<String>) -> String {
    s.as_deref()
        .map(json_string)
        .unwrap_or_else(|| "null".into())
}

impl AuditEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::PluginRunStarted(_) => "plugin_run_started",
            Self::PluginRunFinished(_) => "plugin_run_finished",
            Self::HostAction(_) => "host_action",
            Self::PluginInstallFinished(_) => "plugin_install_finished",
            Self::DecoderLifecycle(_) => "decoder_lifecycle",
        }
    }

    /// 编码为一行 JSON（不含换行）；由单写者追加 `\n` 落成 JSONL。
    pub fn encode_line(&self, ts_ms: u64) -> String {
        match self {
            Self::PluginRunStarted(e) => {
                let caps = e
                    .capabilities
                    .iter()
                    .map(|c| json_string(c))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "{{\"v\":{SCHEMA_VERSION},\"ts_ms\":{ts_ms},\"event\":\"{}\",\"run_id\":{},\"run_key\":{},\"plugin_id\":{},\"version\":{},\"kind\":{},\"capabilities\":[{}]}}",
                    self.name(),
                    e.run_id,
                    json_string(&e.run_key),
                    json_string(&e.plugin_id),
                    json_string(&e.version),
                    json_string(e.kind.as_str()),
                    caps
                )
            }
            Self::PluginRunFinished(e) => {
                let stage = e
                    .stage
                    .map(|s| json_string(s.as_str()))
                    .unwrap_or_else(|| "null".into());
                format!(
                    "{{\"v\":{SCHEMA_VERSION},\"ts_ms\":{ts_ms},\"event\":\"{}\",\"run_id\":{},\"run_key\":{},\"plugin_id\":{},\"version\":{},\"kind\":{},\"outcome\":{},\"stage\":{},\"elapsed_ms\":{}}}",
                    self.name(),
                    e.run_id,
                    json_string(&e.run_key),
                    json_string(&e.plugin_id),
                    json_string(&e.version),
                    json_string(e.kind.as_str()),
                    json_string(e.outcome.as_str()),
                    stage,
                    e.elapsed_ms
                )
            }
            Self::HostAction(e) => {
                let run_id = e.run_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
                format!(
                    "{{\"v\":{SCHEMA_VERSION},\"ts_ms\":{ts_ms},\"event\":\"host_action\",\"op_id\":{},\"run_id\":{run_id},\"plugin_id\":{},\"action\":{},\"outcome\":{},\"detail\":{}}}",
                    e.op_id,
                    json_string(&e.plugin_id),
                    json_string(e.action.as_str()),
                    json_string(if e.committed { "committed" } else { "failed" }),
                    json_opt(&e.detail)
                )
            }
            Self::PluginInstallFinished(e) => format!(
                "{{\"v\":{SCHEMA_VERSION},\"ts_ms\":{ts_ms},\"event\":\"plugin_install_finished\",\"op_id\":{},\"plugin_id\":{},\"version\":{},\"operation\":{},\"outcome\":{},\"detail\":{}}}",
                e.op_id,
                json_string(&e.plugin_id),
                json_string(&e.version),
                json_string(if e.upgrade { "upgrade" } else { "install" }),
                json_string(if e.succeeded { "succeeded" } else { "failed" }),
                json_opt(&e.detail)
            ),
            Self::DecoderLifecycle(e) => format!(
                "{{\"v\":{SCHEMA_VERSION},\"ts_ms\":{ts_ms},\"event\":\"decoder_lifecycle\",\"op_id\":{},\"decoder_id\":{},\"action\":{},\"detail\":{}}}",
                e.op_id,
                json_string(&e.decoder_id),
                json_string(e.event.as_str()),
                json_opt(&e.detail)
            ),
        }
    }
}

fn json_string(s: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn started_line_is_flat_json_with_host_ids_and_escaped_strings() {
        let ev = AuditEvent::PluginRunStarted(PluginRunStarted {
            run_id: 7,
            run_key: "analyze:levels".into(),
            plugin_id: "analyze".into(),
            version: "1.0.0".into(),
            kind: RunKind::Command,
            capabilities: vec!["image.read".into(), "ui.panel".into()],
        });
        let line = ev.encode_line(1_700_000_000_000);
        assert!(
            line.starts_with("{\"v\":1,\"ts_ms\":1700000000000,\"event\":\"plugin_run_started\"")
        );
        assert!(line.contains("\"run_id\":7"));
        assert!(line.contains("\"run_key\":\"analyze:levels\""));
        assert!(line.contains("\"capabilities\":[\"image.read\",\"ui.panel\"]"));
        assert!(!line.contains('\n'));
    }

    #[test]
    fn finished_line_keeps_closed_outcome_and_null_stage_for_success() {
        let ev = AuditEvent::PluginRunFinished(PluginRunFinished {
            run_id: 7,
            run_key: "analyze:levels".into(),
            plugin_id: "analyze".into(),
            version: "1.0.0".into(),
            kind: RunKind::Command,
            outcome: RunOutcome::Succeeded,
            stage: None,
            elapsed_ms: 123,
        });
        let line = ev.encode_line(42);
        assert!(line.contains("\"event\":\"plugin_run_finished\""));
        assert!(line.contains("\"outcome\":\"succeeded\""));
        assert!(line.contains("\"stage\":null"));
        assert!(line.contains("\"elapsed_ms\":123"));
    }

    #[test]
    fn string_escaping_handles_quotes_backslash_and_controls() {
        assert_eq!(
            json_string("a\"b\\c\n\t\u{0001}中文"),
            "\"a\\\"b\\\\c\\n\\t\\u0001中文\""
        );
    }

    #[test]
    fn host_action_kinds_encode_distinct_names_and_keep_legacy_edit_apply() {
        let line_for = |action| {
            AuditEvent::HostAction(HostAction {
                op_id: 3,
                run_id: None,
                plugin_id: "com.demo".into(),
                action,
                committed: true,
                detail: None,
            })
            .encode_line(9)
        };
        assert!(line_for(HostActionKind::SettingsWrite).contains("\"action\":\"settings_write\""));
        assert!(line_for(HostActionKind::GeneratorSave).contains("\"action\":\"generator_save\""));
        assert!(line_for(HostActionKind::EditApply).contains("\"action\":\"edit_apply\""));
        assert!(line_for(HostActionKind::HostUpdate).contains("\"action\":\"host_update\""));
        assert_eq!(HostActionKind::HostUpdate.as_str(), "host_update");
    }
}
