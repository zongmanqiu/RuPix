//! 开放动作的窄链管线：候选 ResourceRef、按类型的下一步绑定与失败清理。
//!
//! 这里不做节点图、不执行进程、不写文件。调用方（CLI/MCP/未来 GUI）把
//! [`ActionResult`](crate::core::pipeline::ActionResult) 喂进来，管线只负责“上一步的声明输出能否成为下一步的声明输入”，
//! 以及失败/取消时把候选资源从宿主台账里清掉。每一步最多引用紧邻的上一步，
//! 步数有上限，链内 action id 不许重复，因此不存在隐式循环。

use std::fmt;

use crate::core::action::{ActionSpec, InputType, OutputType};
use crate::core::generator::GeneratedImage;

/// 线性链的最大步数：够覆盖“分析 → 整理 → 消费”，不足以当工作流引擎。
pub const MAX_PIPELINE_STEPS: usize = 8;

/// 候选/正式资源种类。只列宿主能按类型校验的窄集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    TextUtf8,
    TableRows,
    ImageRgba8,
    Region,
    Json,
    Blob,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TextUtf8 => "text.utf8",
            Self::TableRows => "table.rows",
            Self::ImageRgba8 => "image.rgba8",
            Self::Region => "region",
            Self::Json => "json",
            Self::Blob => "blob",
        }
    }

    fn from_input(ty: InputType) -> Self {
        match ty {
            InputType::ImageRgba8 => Self::ImageRgba8,
            InputType::SelectionRegion => Self::Region,
            InputType::TextUtf8 => Self::TextUtf8,
            InputType::TableRows => Self::TableRows,
        }
    }

    fn from_output(ty: OutputType) -> Option<Self> {
        match ty {
            OutputType::Text => Some(Self::TextUtf8),
            OutputType::Table => Some(Self::TableRows),
            OutputType::Image => Some(Self::ImageRgba8),
            OutputType::Region => Some(Self::Region),
            OutputType::Json => Some(Self::Json),
            OutputType::Blob => Some(Self::Blob),
        }
    }

    fn executable(self) -> bool {
        matches!(self, Self::TextUtf8 | Self::TableRows | Self::ImageRgba8)
    }
}

/// 宿主持有的资源引用。大负载不进控制 JSON；`candidate` 为真时只是候选，不是已提交文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRef {
    pub kind: ResourceKind,
    pub id: String,
    pub generation: u64,
    pub candidate: bool,
    pub byte_len: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub media_type: String,
}

impl ResourceRef {
    /// 复用 generator 已验证的图片资源：只有宿主接过候选并验证过，才允许变成下一步输入。
    pub fn from_generated_image(image: &GeneratedImage, name: &str) -> Result<Self, PipelineError> {
        let input = image
            .as_input(name)
            .map_err(|e| PipelineError::new(e.code(), e.detail))?;
        Ok(Self {
            kind: ResourceKind::from_input(input.kind),
            id: input.resource_id,
            generation: input.generation,
            candidate: true,
            byte_len: image.byte_len,
            width: Some(input.width),
            height: Some(input.height),
            media_type: "image.rgba8".into(),
        })
    }
}

/// 一次动作结果携带的载荷。声明决定它的资源类型与预算，载荷本身不自带身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourcePayload {
    Text(String),
    Table(Vec<(String, String)>),
    ImageRgba8 {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        media_type: String,
    },
}

impl ResourcePayload {
    fn kind(&self) -> ResourceKind {
        match self {
            Self::Text(_) => ResourceKind::TextUtf8,
            Self::Table(_) => ResourceKind::TableRows,
            Self::ImageRgba8 { .. } => ResourceKind::ImageRgba8,
        }
    }

    fn metrics(&self) -> (u64, Option<u64>) {
        match self {
            Self::Text(text) => (text.len() as u64, None),
            Self::Table(rows) => {
                let bytes = rows.iter().fold(0u64, |n, (k, v)| {
                    n.saturating_add(k.len() as u64)
                        .saturating_add(v.len() as u64)
                        .saturating_add(4)
                });
                (bytes, None)
            }
            Self::ImageRgba8 {
                width,
                height,
                rgba,
                ..
            } => {
                let pixels = (*width as u64).saturating_mul(*height as u64);
                (rgba.len() as u64, Some(pixels))
            }
        }
    }

    fn media_type(&self) -> &str {
        match self {
            Self::Text(_) => "text/plain",
            Self::Table(_) => "application/x.rupix-table",
            Self::ImageRgba8 { media_type, .. } => media_type,
        }
    }
}

/// 闭合的动作终态；与 `RunOutcome` 语义一致，但成功/失败本身不携带人话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionStatus {
    Ok,
    Rejected,
    InvalidRequest,
    Unsupported,
    Cancelled,
    Timeout,
    ProtocolError,
    TransportError,
    PayloadRejected,
    HostError,
}

impl ActionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Rejected => "rejected",
            Self::InvalidRequest => "invalid_request",
            Self::Unsupported => "unsupported",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
            Self::ProtocolError => "protocol_error",
            Self::TransportError => "transport_error",
            Self::PayloadRejected => "payload_rejected",
            Self::HostError => "host_error",
        }
    }

    pub fn is_ok(self) -> bool {
        self == Self::Ok
    }
}

/// 一次闭合结果。成功输出全部是候选资源；失败/取消没有输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionResult {
    pub action_id: String,
    pub run_id: u64,
    pub status: ActionStatus,
    pub outputs: Vec<ResourceRef>,
    pub error: Option<String>,
}

impl ActionResult {
    /// 按动作的输出声明生成资源引用：类型、数量、字节/像素上限都要过。
    pub fn from_outputs(
        action_id: &str,
        run_id: u64,
        spec: &ActionSpec,
        payloads: Vec<ResourcePayload>,
    ) -> Result<Self, PipelineError> {
        if spec.id != action_id {
            return Err(PipelineError::new(
                "invalid_request",
                "结果的 action id 与契约不一致",
            ));
        }
        let mut refs = Vec::with_capacity(payloads.len());
        let mut slot_index = 0usize;
        let mut occurrences = vec![0usize; spec.outputs.len()];
        for payload in payloads {
            loop {
                let slot = spec.outputs.get(slot_index).ok_or_else(|| {
                    PipelineError::new("invalid_request", "输出数量超过动作声明的槽位")
                })?;
                let declared = ResourceKind::from_output(slot.ty).ok_or_else(|| {
                    PipelineError::new("unsupported", "声明了宿主尚未实现的输出资源类型")
                })?;
                if !declared.executable() {
                    return Err(PipelineError::new(
                        "unsupported",
                        "声明的输出类型尚不能作为资源复用",
                    ));
                }
                if payload.kind() != declared {
                    if slot.multiple && slot_index + 1 < spec.outputs.len() {
                        slot_index += 1;
                        continue;
                    }
                    return Err(PipelineError::new(
                        "type_mismatch",
                        "载荷类型与输出声明不一致",
                    ));
                }
                let (byte_len, pixels) = payload.metrics();
                if let Some(max) = slot.max_bytes {
                    if byte_len > max {
                        return Err(PipelineError::new(
                            "limit_exceeded",
                            "输出字节数超过声明上限",
                        ));
                    }
                }
                if let (Some(max), Some(got)) = (slot.max_pixels, pixels) {
                    if got > max {
                        return Err(PipelineError::new("limit_exceeded", "输出像素超过声明上限"));
                    }
                }
                if !slot.media_type.is_empty() && slot.media_type != payload.media_type() {
                    return Err(PipelineError::new(
                        "invalid_request",
                        "载荷 media_type 与输出声明不一致",
                    ));
                }
                let (width, height) = match &payload {
                    ResourcePayload::ImageRgba8 { width, height, .. } => {
                        (Some(*width), Some(*height))
                    }
                    _ => (None, None),
                };
                refs.push(ResourceRef {
                    kind: declared,
                    id: format!(
                        "{}:{}:{}:{}",
                        action_id, run_id, slot_index, occurrences[slot_index]
                    ),
                    generation: 1,
                    candidate: true,
                    byte_len,
                    width,
                    height,
                    media_type: payload.media_type().into(),
                });
                occurrences[slot_index] += 1;
                if !slot.multiple {
                    slot_index += 1;
                }
                break;
            }
        }
        for (index, slot) in spec.outputs.iter().enumerate() {
            if slot.required && occurrences[index] == 0 {
                return Err(PipelineError::new(
                    "invalid_request",
                    format!("必填输出槽位 {index} 没有载荷"),
                ));
            }
        }
        Ok(Self {
            action_id: action_id.into(),
            run_id,
            status: ActionStatus::Ok,
            outputs: refs,
            error: None,
        })
    }

    /// 非成功终态：没有候选输出，只有稳定 code 与人话解释。
    pub fn failed(
        action_id: &str,
        run_id: u64,
        status: ActionStatus,
        message: impl Into<String>,
    ) -> Self {
        Self {
            action_id: action_id.into(),
            run_id,
            status,
            outputs: Vec::new(),
            error: Some(message.into()),
        }
    }
}

/// 管线失败：机器码 + 人话，不靠字符串匹配调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineError {
    code: &'static str,
    message: String,
}

impl PipelineError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PipelineError {}

/// 一条输入绑定：下一步的某个输入名引用紧邻上一步的某个输出槽位。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub from_step: usize,
    pub from_output: usize,
}

/// 线性链的一步；`spec` 由 ActionRegistry 提供，调用方不能自带契约。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineStep {
    pub action_id: String,
    pub bindings: Vec<Binding>,
    spec: ActionSpec,
}

impl PipelineStep {
    pub fn new(action_id: &str) -> Self {
        Self {
            action_id: action_id.into(),
            bindings: Vec::new(),
            spec: ActionSpec {
                id: action_id.into(),
                version: 1,
                title: String::new(),
                description: String::new(),
                mode: crate::core::action::ActionMode::Once,
                params: Vec::new(),
                inputs: Vec::new(),
                outputs: Vec::new(),
            },
        }
    }

    pub fn bind(mut self, from_step: usize, from_output: usize, name: &str) -> Self {
        self.bindings.push(Binding {
            name: name.into(),
            from_step,
            from_output,
        });
        self
    }

    pub fn spec(&self) -> &ActionSpec {
        &self.spec
    }
}

/// 绑定后的输入：资源引用 + 下一步声明的输入名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundInput {
    pub name: String,
    pub resource: ResourceRef,
}

/// 最小窄链管线：线性、有界、无分支，不保存插件进程句柄。
#[derive(Debug, Clone)]
pub struct ActionPipeline {
    steps: Vec<PipelineStep>,
    results: Vec<ActionResult>,
    candidates: Vec<ResourceRef>,
}

impl ActionPipeline {
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            results: Vec::new(),
            candidates: Vec::new(),
        }
    }

    pub fn steps(&self) -> &[PipelineStep] {
        &self.steps
    }

    pub fn results(&self) -> &[ActionResult] {
        &self.results
    }

    pub fn candidates(&self) -> &[ResourceRef] {
        &self.candidates
    }

    /// 追加一步。只能引用紧邻上一步的输出，且类型必须严格匹配下一步的输入声明。
    pub fn push_step(
        &mut self,
        spec: &ActionSpec,
        mut step: PipelineStep,
    ) -> Result<(), PipelineError> {
        if self.steps.len() >= MAX_PIPELINE_STEPS {
            return Err(PipelineError::new(
                "limit_exceeded",
                format!("管线最多 {MAX_PIPELINE_STEPS} 步"),
            ));
        }
        if spec.id != step.action_id {
            return Err(PipelineError::new(
                "invalid_request",
                "步骤 action id 与契约不一致",
            ));
        }
        if self.steps.iter().any(|s| s.action_id == spec.id) {
            return Err(PipelineError::new(
                "invalid_request",
                "同一条链里不许重复 action id",
            ));
        }
        for binding in &step.bindings {
            if binding.from_step + 1 != self.steps.len() {
                return Err(PipelineError::new(
                    "invalid_request",
                    "输入只能引用紧邻上一步，管线不做跳转或分支",
                ));
            }
            let prev = &self.steps[binding.from_step];
            let output = prev
                .spec
                .outputs
                .get(binding.from_output)
                .ok_or_else(|| PipelineError::new("invalid_request", "引用的输出槽位不存在"))?;
            let target = spec
                .inputs
                .iter()
                .find(|i| i.name == binding.name)
                .ok_or_else(|| PipelineError::new("invalid_request", "输入名不在下一步契约中"))?;
            let output_kind = ResourceKind::from_output(output.ty).ok_or_else(|| {
                PipelineError::new("unsupported", "上游输出类型尚不能作为资源复用")
            })?;
            if output_kind != ResourceKind::from_input(target.ty) {
                return Err(PipelineError::new("type_mismatch", "上下游资源类型不一致"));
            }
        }
        step.spec = spec.clone();
        self.steps.push(step);
        Ok(())
    }

    /// 记录当前步骤的闭合结果。成功输出进入候选台账；失败/取消清掉所有候选。
    pub fn accept(&mut self, result: ActionResult) -> Result<(), PipelineError> {
        let index = self.results.len();
        let step = self
            .steps
            .get(index)
            .ok_or_else(|| PipelineError::new("invalid_request", "没有等待结果的管线步骤"))?;
        if step.action_id != result.action_id {
            return Err(PipelineError::new("invalid_request", "结果不属于当前步骤"));
        }
        if result.status.is_ok() {
            for resource in &result.outputs {
                self.candidates.retain(|r| r.id != resource.id);
                self.candidates.push(resource.clone());
            }
        } else {
            self.candidates.clear();
        }
        self.results.push(result);
        Ok(())
    }

    /// 取某一步已绑定、且仍存活的输入资源；未执行的上下游或已清理候选都会拒绝。
    pub fn inputs_for(&self, step_index: usize) -> Result<Vec<BoundInput>, PipelineError> {
        let step = self
            .steps
            .get(step_index)
            .ok_or_else(|| PipelineError::new("not_found", "管线步骤不存在"))?;
        for target in &step.spec.inputs {
            if target.required && !step.bindings.iter().any(|b| b.name == target.name) {
                return Err(PipelineError::new(
                    "invalid_request",
                    format!("必填输入 `{}` 没有绑定", target.name),
                ));
            }
        }
        let mut out = Vec::with_capacity(step.bindings.len());
        for binding in &step.bindings {
            let result = self
                .results
                .get(binding.from_step)
                .ok_or_else(|| PipelineError::new("invalid_request", "上游步骤还没有闭合结果"))?;
            if !result.status.is_ok() {
                return Err(PipelineError::new(
                    "invalid_request",
                    "上游失败或取消，候选输入已清理",
                ));
            }
            let resource = result
                .outputs
                .get(binding.from_output)
                .ok_or_else(|| PipelineError::new("invalid_request", "上游结果没有这个输出槽位"))?;
            if !self.candidates.iter().any(|r| r.id == resource.id) {
                return Err(PipelineError::new(
                    "invalid_request",
                    "候选资源已被清理，不能继续复用",
                ));
            }
            let target = step
                .spec
                .inputs
                .iter()
                .find(|i| i.name == binding.name)
                .ok_or_else(|| PipelineError::new("invalid_request", "输入名不在当前步骤契约中"))?;
            if let Some(max) = target.max_bytes {
                if resource.byte_len > max {
                    return Err(PipelineError::new("limit_exceeded", "输入字节超过声明上限"));
                }
            }
            let pixels = resource
                .width
                .zip(resource.height)
                .map(|(w, h)| (w as u64).saturating_mul(h as u64));
            if let (Some(max), Some(got)) = (target.max_pixels, pixels) {
                if got > max {
                    return Err(PipelineError::new("limit_exceeded", "输入像素超过声明上限"));
                }
            }
            out.push(BoundInput {
                name: binding.name.clone(),
                resource: resource.clone(),
            });
        }
        Ok(out)
    }

    /// 显式终止整条链：候选只是候选，宿主随时能收回，绝不当作已提交结果。
    pub fn abort(&mut self) {
        self.candidates.clear();
    }
}

impl Default for ActionPipeline {
    fn default() -> Self {
        Self::new()
    }
}
