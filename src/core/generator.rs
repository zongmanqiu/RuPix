//! 生成能力的纯契约：动作声明、候选图片验证、显式保存计划与结果复用。
//!
//! 本模块不读文件、不起进程、不建窗，也不把生成后端嵌进宿主。插件内部用什么脚本、
//! 模型或绘制库，宿主一概不解释；宿主只认动作声明、受预算约束的候选资源和用户
//! 显式指定的提交意图。所有失败都是 [`GeneratorFailure`](crate::core::generator::GeneratorFailure) 的闭合值，不能靠猜字符串。

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::core::action::{self, ActionSpec, InputType, OutputType, ParamType};
use crate::core::ext_protocol;

/// 候选图片的默认字节上限：沿用宿主输出图片块的 4 MiB 口径。
pub const DEFAULT_MAX_CANDIDATE_BYTES: u64 = 4 * 1024 * 1024;
/// 候选图片的默认像素上限：沿用既有图片输出解码上限。
pub const DEFAULT_MAX_PIXELS: u64 = 16_000_000;
/// 一次生成运行的默认时限。
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

const MAX_ID_LEN: usize = 128;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// 闭合的失败原因。`code()` 是给 CLI / 未来 MCP 的稳定机器可读值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratorErrorKind {
    InvalidRequest,
    Unsupported,
    BadFormat,
    BudgetExceeded,
    Timeout,
    Cancelled,
    AlreadyExists,
    PayloadRejected,
}

impl GeneratorErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::Unsupported => "unsupported",
            Self::BadFormat => "bad_format",
            Self::BudgetExceeded => "limit_exceeded",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::AlreadyExists => "already_exists",
            Self::PayloadRejected => "payload_rejected",
        }
    }
}

/// 一次生成失败的单一终态：原因值域闭合，detail 只作人话解释。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorFailure {
    pub kind: GeneratorErrorKind,
    pub detail: String,
}

impl GeneratorFailure {
    pub fn new(kind: GeneratorErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.kind.code()
    }
}

impl fmt::Display for GeneratorFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

/// 候选资源的时间与大小预算：对官方与第三方一视同仁。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceBudget {
    pub max_bytes: u64,
    pub max_pixels: u64,
    pub timeout_ms: u64,
}

impl Default for ResourceBudget {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_CANDIDATE_BYTES,
            max_pixels: DEFAULT_MAX_PIXELS,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

/// 运行态快照。由调用方采样后传入，纯函数不读时钟也不等待。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionState {
    pub elapsed_ms: u64,
    pub cancelled: bool,
}

impl ExecutionState {
    pub fn running() -> Self {
        Self {
            elapsed_ms: 0,
            cancelled: false,
        }
    }
}

/// 取消先认领终态：迟到的超时不得把用户取消改写掉。
pub fn check_runtime(
    state: ExecutionState,
    budget: ResourceBudget,
) -> Result<(), GeneratorFailure> {
    if budget.max_bytes == 0 || budget.max_pixels == 0 || budget.timeout_ms == 0 {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "生成预算必须为正数",
        ));
    }
    if state.cancelled {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::Cancelled,
            "生成已取消",
        ));
    }
    if state.elapsed_ms >= budget.timeout_ms {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::Timeout,
            format!("生成超过 {} ms 时限", budget.timeout_ms),
        ));
    }
    Ok(())
}

/// 候选图片的线格式。宿主只验证已知格式，不替插件猜。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateFormat {
    Png,
    Rgba8,
}

impl CandidateFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Rgba8 => "image.rgba8",
        }
    }
}

/// 小图可内联，大图用受控 blob 引用；两者都必须带可验证字节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateCarrier {
    Inline,
    Blob { reference: String },
}

/// 插件交出的候选图片。它不是正式资源，验证通过前不得被别的动作消费。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateImage {
    pub resource_id: String,
    pub generation: u64,
    pub format: CandidateFormat,
    pub carrier: CandidateCarrier,
    pub width: u32,
    pub height: u32,
    /// 插件自报的 alpha 事实；宿主算出真值后逐位核对。
    pub declared_alpha: Option<bool>,
    pub bytes: Vec<u8>,
}

/// 宿主验证并接管后的图片资源；尺寸、格式、alpha、字节、代次都有确定值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedImage {
    pub resource_id: String,
    pub generation: u64,
    pub format: CandidateFormat,
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub byte_len: u64,
    pub rgba: Vec<u8>,
}

/// 生成结果作为下一步动作输入的类型化形态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInputResource {
    pub name: String,
    pub kind: InputType,
    pub resource_id: String,
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl GeneratedImage {
    /// 只有宿主验证过的资源才能变成另一动作的输入。
    pub fn as_input(&self, name: &str) -> Result<ImageInputResource, GeneratorFailure> {
        if !is_token(name, MAX_ID_LEN) {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::InvalidRequest,
                "输入名不是合法资源名",
            ));
        }
        Ok(ImageInputResource {
            name: name.to_string(),
            kind: InputType::ImageRgba8,
            resource_id: self.resource_id.clone(),
            generation: self.generation,
            width: self.width,
            height: self.height,
            rgba: self.rgba.clone(),
        })
    }

    /// 只产出提交计划；真正写盘由宿主在显式动作里执行，便于失败保旧与审计。
    pub fn save_plan(&self, request: &SaveRequest) -> Result<SavePlan, GeneratorFailure> {
        if request.mode == SaveMode::NewFile && request.target_exists {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::AlreadyExists,
                format!("目标已存在，未获显式覆盖同意：{}", request.target.display()),
            ));
        }
        validate_target(&request.target)?;
        let parent = request.target.parent().ok_or_else(|| {
            GeneratorFailure::new(GeneratorErrorKind::InvalidRequest, "保存目标缺少父目录")
        })?;
        let stem = request
            .target
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("image");
        let safe_id: String = self
            .resource_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let temp = parent.join(format!(
            ".{stem}.rupix-gen-{safe_id}-{}.tmp",
            self.generation
        ));
        let backup = if request.mode == SaveMode::ExplicitOverwrite && request.target_exists {
            Some(parent.join(format!(
                ".{stem}.rupix-old-{safe_id}-{}.bak",
                self.generation
            )))
        } else {
            None
        };
        let mut steps = vec![SaveStep::WriteTemp, SaveStep::VerifyTemp];
        let failure = if let Some(backup) = backup.as_ref() {
            steps.push(SaveStep::MoveTargetToBackup);
            steps.push(SaveStep::RenameTempToTarget);
            steps.push(SaveStep::RemoveBackup);
            let _ = backup;
            Rollback::RestoreBackup
        } else {
            steps.push(SaveStep::RenameTempToTarget);
            Rollback::RemoveTemp
        };
        Ok(SavePlan {
            source_id: self.resource_id.clone(),
            source_generation: self.generation,
            target: request.target.clone(),
            temp,
            backup,
            mode: request.mode,
            steps,
            failure,
        })
    }
}

/// 宿主动作消费生成结果时得到的最小事实；插件内部细节不进契约。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageAnalysis {
    pub width: u32,
    pub height: u32,
    pub pixels: u64,
    pub alpha_pixels: u64,
    pub checksum: u64,
}

/// 演示 C-05 的最小串联：生成结果直接成为宿主动作的 typed 输入。
pub fn analyze_input(input: &ImageInputResource) -> ImageAnalysis {
    let mut alpha_pixels = 0u64;
    let mut checksum = 0u64;
    for pixel in input.rgba.chunks_exact(4) {
        checksum = checksum
            .wrapping_add(pixel[0] as u64)
            .wrapping_add(pixel[1] as u64)
            .wrapping_add(pixel[2] as u64)
            .wrapping_add(pixel[3] as u64);
        if pixel[3] != 255 {
            alpha_pixels = alpha_pixels.saturating_add(1);
        }
    }
    ImageAnalysis {
        width: input.width,
        height: input.height,
        pixels: (input.width as u64).saturating_mul(input.height as u64),
        alpha_pixels,
        checksum,
    }
}

/// 一份动作声明能作为 generator 使用的前置条件投影。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorAction {
    pub spec: ActionSpec,
    pub script_param: String,
    pub prompt_param: Option<String>,
    pub source_input: Option<String>,
    pub image_output: String,
}

impl GeneratorAction {
    pub fn from_spec(spec: ActionSpec) -> Result<Self, GeneratorFailure> {
        if spec.mode != action::ActionMode::Once {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::Unsupported,
                "生成动作当前只支持 once 模式",
            ));
        }
        if let Some(reason) = action::unsupported_reason(&spec) {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::Unsupported,
                format!("动作声明当前不可执行：{reason}"),
            ));
        }
        let script_param = find_text_param(&spec, "script")
            .or_else(|| find_text_param(&spec, "prompt"))
            .ok_or_else(|| {
                GeneratorFailure::new(
                    GeneratorErrorKind::InvalidRequest,
                    "生成动作至少需要 script 或 prompt 文本参数",
                )
            })?;
        let prompt_param = find_text_param(&spec, "prompt");
        let source_input = spec
            .inputs
            .iter()
            .find(|input| input.ty == InputType::ImageRgba8)
            .map(|input| input.name.clone());
        let image_output = spec
            .outputs
            .iter()
            .find(|output| output.ty == OutputType::Image)
            .map(|output| output.ty.as_str().to_string())
            .ok_or_else(|| {
                GeneratorFailure::new(
                    GeneratorErrorKind::Unsupported,
                    "生成动作必须声明 image 输出",
                )
            })?;
        Ok(Self {
            spec,
            script_param,
            prompt_param,
            source_input,
            image_output,
        })
    }

    pub fn script_param(&self) -> &str {
        &self.script_param
    }

    pub fn prompt_param(&self) -> Option<&str> {
        self.prompt_param.as_deref()
    }

    pub fn source_input(&self) -> Option<&str> {
        self.source_input.as_deref()
    }

    pub fn image_output(&self) -> &str {
        &self.image_output
    }

    pub fn arg_keys(&self) -> Vec<String> {
        self.spec.params.iter().map(|p| p.key.clone()).collect()
    }

    /// 与 `--list-actions` 同源的 inputSchema；GUI/CLI/未来 MCP 不另抄一份。
    pub fn tool_schema_json(&self) -> String {
        action::input_schema_json(&self.spec)
    }
}

fn find_text_param(spec: &ActionSpec, key: &str) -> Option<String> {
    spec.params
        .iter()
        .find(|p| p.ty == ParamType::Text && p.key == key)
        .map(|p| p.key.clone())
}

fn be_u32(bytes: &[u8], at: usize) -> Result<u32, String> {
    let raw = bytes
        .get(at..at + 4)
        .ok_or_else(|| "PNG 头不完整".to_string())?;
    Ok(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

/// 先只读 IHDR：谎报尺寸不能先换来一块按声明尺寸分配的大缓冲。
fn png_header_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.get(..PNG_MAGIC.len()) != Some(PNG_MAGIC.as_slice()) {
        return Err("候选图片不是合法 PNG".to_string());
    }
    if be_u32(bytes, 8)? != 13 {
        return Err("PNG IHDR 长度不合法".to_string());
    }
    if bytes.get(12..16) != Some(b"IHDR".as_slice()) {
        return Err("PNG 缺少 IHDR".to_string());
    }
    let width = be_u32(bytes, 16)?;
    let height = be_u32(bytes, 20)?;
    if width == 0 || height == 0 {
        return Err("PNG IHDR 尺寸不能为 0".to_string());
    }
    if bytes.get(24).copied() != Some(8) {
        return Err("候选 PNG 只接受 8 bit".to_string());
    }
    Ok((width, height))
}

/// 校验候选图片；失败原因不靠解析人话，直接由 [`GeneratorFailure::kind`] 判定。
pub fn validate_candidate(
    candidate: &CandidateImage,
    budget: ResourceBudget,
    state: ExecutionState,
) -> Result<GeneratedImage, GeneratorFailure> {
    check_runtime(state, budget)?;
    if !is_token(&candidate.resource_id, MAX_ID_LEN) || candidate.generation == 0 {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "候选资源 id 或代次不合法",
        ));
    }
    if let CandidateCarrier::Blob { reference } = &candidate.carrier {
        if !is_token(reference, MAX_ID_LEN) {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::InvalidRequest,
                "blob 引用不是合法资源名",
            ));
        }
    }
    if candidate.width == 0 || candidate.height == 0 {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::BadFormat,
            "候选图片尺寸不能为 0",
        ));
    }
    let declared_pixels = (candidate.width as u64).saturating_mul(candidate.height as u64);
    if declared_pixels > budget.max_pixels {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::BudgetExceeded,
            format!(
                "候选图片 {declared_pixels} 像素超过上限 {}",
                budget.max_pixels
            ),
        ));
    }
    let input_bytes = candidate.bytes.len() as u64;

    let (width, height, rgba) = match candidate.format {
        CandidateFormat::Png => {
            let (header_w, header_h) = png_header_dimensions(&candidate.bytes)
                .map_err(|e| GeneratorFailure::new(GeneratorErrorKind::BadFormat, e))?;
            let real_pixels = (header_w as u64).saturating_mul(header_h as u64);
            if real_pixels > budget.max_pixels {
                return Err(GeneratorFailure::new(
                    GeneratorErrorKind::BudgetExceeded,
                    format!("候选图片 {real_pixels} 像素超过上限 {}", budget.max_pixels),
                ));
            }
            let projected = real_pixels.checked_mul(4).ok_or_else(|| {
                GeneratorFailure::new(GeneratorErrorKind::BudgetExceeded, "RGBA 体积溢出")
            })?;
            if projected > budget.max_bytes {
                return Err(GeneratorFailure::new(
                    GeneratorErrorKind::BudgetExceeded,
                    format!(
                        "候选图片 {projected} RGBA 字节超过上限 {}",
                        budget.max_bytes
                    ),
                ));
            }
            if header_w != candidate.width || header_h != candidate.height {
                return Err(GeneratorFailure::new(
                    GeneratorErrorKind::BadFormat,
                    format!(
                        "声明尺寸 {}×{} 与 IHDR 尺寸 {header_w}×{header_h} 不一致",
                        candidate.width, candidate.height
                    ),
                ));
            }
            let (w, h, rgba) = ext_protocol::decode_png_rgba(&candidate.bytes)
                .map_err(|e| GeneratorFailure::new(GeneratorErrorKind::BadFormat, e))?;
            if rgba.len() as u64 != projected {
                return Err(GeneratorFailure::new(
                    GeneratorErrorKind::BadFormat,
                    "PNG 解码字节数与 IHDR 尺寸不一致",
                ));
            }
            (w, h, rgba)
        }
        CandidateFormat::Rgba8 => {
            let expected = declared_pixels.checked_mul(4).ok_or_else(|| {
                GeneratorFailure::new(GeneratorErrorKind::BudgetExceeded, "像素体积溢出")
            })?;
            if input_bytes > budget.max_bytes {
                return Err(GeneratorFailure::new(
                    GeneratorErrorKind::BudgetExceeded,
                    format!("候选图片 {input_bytes} 字节超过上限 {}", budget.max_bytes),
                ));
            }
            if input_bytes != expected {
                return Err(GeneratorFailure::new(
                    GeneratorErrorKind::BadFormat,
                    format!("RGBA8 字节数应为 {expected}，收到 {input_bytes}"),
                ));
            }
            (candidate.width, candidate.height, candidate.bytes.clone())
        }
    };
    if width != candidate.width || height != candidate.height {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::BadFormat,
            format!(
                "声明尺寸 {}×{} 与真实尺寸 {width}×{height} 不一致",
                candidate.width, candidate.height
            ),
        ));
    }
    let byte_len = rgba.len() as u64;
    let has_alpha = rgba.chunks_exact(4).any(|px| px[3] != 255);
    if let Some(declared) = candidate.declared_alpha {
        if declared != has_alpha {
            return Err(GeneratorFailure::new(
                GeneratorErrorKind::BadFormat,
                "声明的 alpha 事实与像素不一致",
            ));
        }
    }
    Ok(GeneratedImage {
        resource_id: candidate.resource_id.clone(),
        generation: candidate.generation,
        format: candidate.format,
        width,
        height,
        has_alpha,
        byte_len,
        rgba,
    })
}

/// 保存意图必须显式：默认只新建，覆盖需要调用方确认。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SaveMode {
    #[default]
    NewFile,
    ExplicitOverwrite,
}

/// 计划里的提交步骤；纯数据，实际执行由宿主提交点负责。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveStep {
    WriteTemp,
    VerifyTemp,
    MoveTargetToBackup,
    RenameTempToTarget,
    RemoveBackup,
}

/// 任一步失败时旧文件的保全策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rollback {
    RemoveTemp,
    RestoreBackup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRequest {
    pub target: PathBuf,
    pub mode: SaveMode,
    /// 宿主在调用前采样；纯函数不读盘。
    pub target_exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavePlan {
    pub source_id: String,
    pub source_generation: u64,
    pub target: PathBuf,
    pub temp: PathBuf,
    pub backup: Option<PathBuf>,
    pub mode: SaveMode,
    pub steps: Vec<SaveStep>,
    pub failure: Rollback,
}

fn is_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'#'))
}

fn validate_target(target: &Path) -> Result<(), GeneratorFailure> {
    let Some(name) = target.file_name().and_then(|s| s.to_str()) else {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "保存目标缺少文件名",
        ));
    };
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "保存目标文件名不合法",
        ));
    }
    let Some(parent) = target.parent() else {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "保存目标缺少父目录",
        ));
    };
    if parent.as_os_str().is_empty()
        || parent
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(GeneratorFailure::new(
            GeneratorErrorKind::InvalidRequest,
            "保存目标必须给出明确目录，且不得含上级跳转",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("测试 PNG 头");
            writer.write_image_data(rgba).expect("测试 PNG 像素");
        }
        out
    }

    fn png_candidate(width: u32, height: u32, bytes: Vec<u8>) -> CandidateImage {
        CandidateImage {
            resource_id: "gen.test.image".into(),
            generation: 1,
            format: CandidateFormat::Png,
            carrier: CandidateCarrier::Inline,
            width,
            height,
            declared_alpha: None,
            bytes,
        }
    }

    #[test]
    fn png_candidate_byte_len_uses_decoded_rgba_bytes() {
        let rgba = vec![255, 0, 0, 255, 0, 0, 255, 128];
        let png = rgba_png(2, 1, &rgba);
        assert!(png.len() > 16, "夹具必须让压缩长度与 RGBA 长度不同");
        let budget = ResourceBudget {
            max_bytes: 16,
            max_pixels: 8,
            timeout_ms: 1_000,
        };
        let image =
            validate_candidate(&png_candidate(2, 1, png), budget, ExecutionState::running())
                .expect("预算按解码后 RGBA 字节判定");
        assert_eq!(image.byte_len, 8);
        assert_eq!(image.rgba.len(), 8);
    }

    #[test]
    fn png_header_budget_is_checked_before_full_decode() {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, 100, 100);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let _writer = encoder.write_header().expect("测试 PNG 头");
        }
        let budget = ResourceBudget {
            max_bytes: 64,
            max_pixels: 4,
            timeout_ms: 1_000,
        };
        let err = validate_candidate(&png_candidate(1, 1, out), budget, ExecutionState::running())
            .expect_err("IHDR 的真实尺寸超预算必须在解码前拒绝");
        assert_eq!(err.kind, GeneratorErrorKind::BudgetExceeded);
    }

    #[test]
    fn cancel_wins_over_a_late_timeout() {
        let budget = ResourceBudget {
            max_bytes: 16,
            max_pixels: 4,
            timeout_ms: 10,
        };
        let err = check_runtime(
            ExecutionState {
                elapsed_ms: 10,
                cancelled: true,
            },
            budget,
        )
        .expect_err("取消先认领后不能被超时改写");
        assert_eq!(err.kind, GeneratorErrorKind::Cancelled);
        assert_eq!(err.code(), "cancelled");
    }

    #[test]
    fn zero_budget_is_rejected_before_any_candidate_work() {
        let err = check_runtime(
            ExecutionState::running(),
            ResourceBudget {
                max_bytes: 0,
                max_pixels: 4,
                timeout_ms: 10,
            },
        )
        .expect_err("零预算不是合法配置");
        assert_eq!(err.kind, GeneratorErrorKind::InvalidRequest);
    }
}
