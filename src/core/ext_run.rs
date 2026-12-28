//! 一次插件运行的结构化身份、结果与失败阶段（纯数据，可无头测）。
//!
//! 插件层过去的失败只有一句自由文本和一个 `cancelled` 位；日志、界面与后续操作账本
//! 只能各自猜。这里把「哪一次运行」「属于哪类任务」「结果是什么」「停在哪一步」定成
//! 闭合词汇：人话仍由 `extensions::run::Failure::text` 保留，路由与统计只看这里的值。

/// 宿主为一次插件调用签发的身份；每次新发，不复用插件 id / run_key。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunId(pub u64);

/// 一次调用属于哪类插件任务。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Command,
    Editor,
    Settings,
}

impl RunKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Editor => "editor",
            Self::Settings => "settings",
        }
    }
}

/// 单次运行的结果分类，闭合且互斥；宿主后续处置（三振、隔离、回滚）另记。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Succeeded,
    /// 插件按协议正常回答 `ok:false`；是业务拒绝，不等于插件坏了。
    PluginReportedFailure,
    /// 响应帧/UTF-8/JSON/协议字段不合法，或连接者身份不对。
    ProtocolError,
    /// 启动、管道连接、发送、接收或进程退出通道失败。
    TransportError,
    /// 连接或响应等待超过声明/宿主上限。
    Timeout,
    /// 用户或宿主主动取消。
    Cancelled,
    /// 插件答复了，但载荷本身不可接受（空图、尺寸不符、读回映射失败）。
    PayloadRejected,
    /// 宿主准备输入、共享内存、内部回传通道等自身失败。
    HostError,
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::PluginReportedFailure => "plugin_reported_failure",
            Self::ProtocolError => "protocol_error",
            Self::TransportError => "transport_error",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::PayloadRejected => "payload_rejected",
            Self::HostError => "host_error",
        }
    }
}

/// 失败停止的阶段；成功时没有失败阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStage {
    PrepareInput,
    Launch,
    Connect,
    Send,
    AwaitResponse,
    ReceiveResponse,
    DecodeResponse,
    ValidateResponse,
    PostProcess,
    Commit,
    Unknown,
}

impl RunStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrepareInput => "prepare_input",
            Self::Launch => "launch",
            Self::Connect => "connect",
            Self::Send => "send",
            Self::AwaitResponse => "await_response",
            Self::ReceiveResponse => "receive_response",
            Self::DecodeResponse => "decode_response",
            Self::ValidateResponse => "validate_response",
            Self::PostProcess => "post_process",
            Self::Commit => "commit",
            Self::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_vocabulary_has_stable_nonempty_names() {
        for o in [
            RunOutcome::Succeeded,
            RunOutcome::PluginReportedFailure,
            RunOutcome::ProtocolError,
            RunOutcome::TransportError,
            RunOutcome::Timeout,
            RunOutcome::Cancelled,
            RunOutcome::PayloadRejected,
            RunOutcome::HostError,
        ] {
            assert!(!o.as_str().is_empty());
        }
        for k in [RunKind::Command, RunKind::Editor, RunKind::Settings] {
            assert!(!k.as_str().is_empty());
        }
        for s in [
            RunStage::PrepareInput,
            RunStage::Launch,
            RunStage::Connect,
            RunStage::Send,
            RunStage::AwaitResponse,
            RunStage::ReceiveResponse,
            RunStage::DecodeResponse,
            RunStage::ValidateResponse,
            RunStage::PostProcess,
            RunStage::Commit,
            RunStage::Unknown,
        ] {
            assert!(!s.as_str().is_empty());
        }
    }
}
