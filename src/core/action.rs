//! 开放动作层的纯契约：manifest `actions` 解析、参数校验与工具入参投影。
//!
//! 这里只碰 [`crate::core::json::Value`]，不读文件、不起进程、不碰 UI；
//! GUI、CLI 与未来的 MCP 适配器共用同一份 [`ActionSpec`](crate::core::action::ActionSpec)
//! 与 [`validate_args`](crate::core::action::validate_args)，
//! 避免每个入口各抄一遍“哪些参数合法”。旧插件没有 `actions` 时解析结果为空，
//! 由调用方生成 legacy 动作，行为与发布协议完全一致。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::core::json::Value;

const MAX_ACTIONS: usize = 64;
const MAX_ID_LEN: usize = 128;
const MAX_KEY_LEN: usize = 64;
const MAX_LABEL_LEN: usize = 120;

/// 动作节奏。首期只执行 `once`；`session` 可解析但执行前必须明确拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionMode {
    Once,
    Session,
}

impl ActionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Session => "session",
        }
    }
}

/// 一次运行参数的首期类型；与既有 settings 类型同源，不把 hotkey 混进来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    Bool,
    Int,
    Choice,
    Text,
}

impl ParamType {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "bool" => Some(Self::Bool),
            "int" => Some(Self::Int),
            "choice" => Some(Self::Choice),
            "text" => Some(Self::Text),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Choice => "choice",
            Self::Text => "text",
        }
    }

    fn schema_type(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Int => "integer",
            Self::Choice | Self::Text => "string",
        }
    }
}

/// 校验后的参数值（严格区分 bool 与 int）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamValue {
    Bool(bool),
    Int(i64),
    Text(String),
}

/// 一条 typed 参数声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamSpec {
    pub key: String,
    pub label: String,
    pub ty: ParamType,
    pub required: bool,
    pub default: Option<ParamValue>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub choices: Vec<String>,
}

/// 动作输入资源种类（只列宿主已理解的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputType {
    ImageRgba8,
    SelectionRegion,
    TextUtf8,
    TableRows,
}

impl InputType {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "image.rgba8" => Some(Self::ImageRgba8),
            "selection.region" => Some(Self::SelectionRegion),
            "text.utf8" => Some(Self::TextUtf8),
            "table.rows" => Some(Self::TableRows),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImageRgba8 => "image.rgba8",
            Self::SelectionRegion => "selection.region",
            Self::TextUtf8 => "text.utf8",
            Self::TableRows => "table.rows",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputSpec {
    pub name: String,
    pub ty: InputType,
    pub required: bool,
    pub max_pixels: Option<u64>,
    pub max_bytes: Option<u64>,
}

/// 候选输出种类。`region/json/blob` 可解析，但首期不执行、不导出为写工具。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputType {
    Text,
    Table,
    Image,
    Region,
    Json,
    Blob,
}

impl OutputType {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "text" => Some(Self::Text),
            "table" => Some(Self::Table),
            "image" => Some(Self::Image),
            "region" => Some(Self::Region),
            "json" => Some(Self::Json),
            "blob" => Some(Self::Blob),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Table => "table",
            Self::Image => "image",
            Self::Region => "region",
            Self::Json => "json",
            Self::Blob => "blob",
        }
    }

    fn executable(self) -> bool {
        matches!(self, Self::Text | Self::Table | Self::Image)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSpec {
    pub ty: OutputType,
    pub required: bool,
    pub multiple: bool,
    pub max_pixels: Option<u64>,
    pub max_bytes: Option<u64>,
    pub media_type: String,
}

/// 一份动作契约。字段与 `.plan/插件架构调研/契约草案/action-descriptor.schema.json` 对齐。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionSpec {
    pub id: String,
    pub version: u32,
    pub title: String,
    pub description: String,
    pub mode: ActionMode,
    pub params: Vec<ParamSpec>,
    pub inputs: Vec<InputSpec>,
    pub outputs: Vec<OutputSpec>,
}

/// `Manifest::parse` 解析出的动作表。
///
/// 不能给 `Manifest` 直接加字段：插件仓的夹具在宿主仓之外直接构造它，
/// 本轮允许写的文件里碰不到那些构造点。这里按 `run_key` 存解析结果：
/// schema 1 就是包 id，schema 2 是 `包:命令`，同包不同命令不会互相覆盖。
static DECLARED: OnceLock<Mutex<HashMap<String, Vec<ActionSpec>>>> = OnceLock::new();

fn declared() -> &'static Mutex<HashMap<String, Vec<ActionSpec>>> {
    DECLARED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_map() -> MutexGuard<'static, HashMap<String, Vec<ActionSpec>>> {
    declared().lock().unwrap_or_else(|e| e.into_inner())
}

fn object_entries<'a>(v: &'a Value, at: &str) -> Result<&'a [(String, Value)], String> {
    let Value::Obj(entries) = v else {
        return Err(format!("{at} 必须是对象"));
    };
    let mut seen = BTreeSet::new();
    for (key, _) in entries {
        if !seen.insert(key.as_str()) {
            return Err(format!("{at} 出现重复字段 `{key}`"));
        }
    }
    Ok(entries)
}

fn reject_unknown(v: &Value, allowed: &[&str], at: &str) -> Result<(), String> {
    for (key, _) in object_entries(v, at)? {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{at} 出现未知字段 `{key}`"));
        }
    }
    Ok(())
}

fn bool_field(v: &Value, key: &str, default: bool, at: &str) -> Result<bool, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{at}.{key} 必须是布尔值")),
    }
}

fn positive_u64_field(v: &Value, key: &str, at: &str) -> Result<Option<u64>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let n = value
                .as_u64()
                .ok_or_else(|| format!("{at}.{key} 必须是正整数"))?;
            if n == 0 {
                return Err(format!("{at}.{key} 必须大于 0"));
            }
            Ok(Some(n))
        }
    }
}

fn text_field(v: &Value, key: &str, at: &str) -> Result<String, String> {
    let s = v
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{at}.{key} 必须是字符串"))?;
    Ok(s.to_string())
}

fn optional_text_field(v: &Value, key: &str, at: &str) -> Result<String, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::Str(s)) if s.chars().count() <= MAX_LABEL_LEN => Ok(s.clone()),
        Some(Value::Str(_)) => Err(format!("{at}.{key} 超过 {MAX_LABEL_LEN} 字符")),
        Some(_) => Err(format!("{at}.{key} 必须是字符串")),
    }
}

fn is_token(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn action_id_shape_ok(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return false;
    }
    let Some(dot) = id.rfind('.') else {
        return false;
    };
    let (prefix, suffix) = (&id[..dot], &id[dot + 1..]);
    let first = prefix.as_bytes().first().copied();
    let second = suffix.as_bytes().first().copied();
    first.is_some_and(|b| b.is_ascii_alphanumeric())
        && second.is_some_and(|b| b.is_ascii_alphanumeric())
        && is_token(id, MAX_ID_LEN)
}

fn parse_param(v: &Value, at: &str) -> Result<ParamSpec, String> {
    reject_unknown(
        v,
        &[
            "key", "label", "type", "required", "default", "min", "max", "choices",
        ],
        at,
    )?;
    let key = text_field(v, "key", at)?;
    if !is_token(&key, MAX_KEY_LEN) {
        return Err(format!(
            "{at}.key 只允许 ASCII 字母/数字/点/下划线/短横线（≤{MAX_KEY_LEN}）"
        ));
    }
    let label = text_field(v, "label", at)?;
    if label.is_empty() || label.chars().count() > MAX_LABEL_LEN {
        return Err(format!("{at}.label 长度必须 1..={MAX_LABEL_LEN}"));
    }
    let type_s = text_field(v, "type", at)?;
    let ty = ParamType::parse(&type_s)
        .ok_or_else(|| format!("{at}.type=\"{type_s}\" 不受支持（只认 bool/int/choice/text）"))?;
    let required = bool_field(v, "required", false, at)?;

    let min = match v.get("min") {
        None | Some(Value::Null) => None,
        Some(value) => {
            if ty != ParamType::Int {
                return Err(format!("{at}.min 只能用于 int"));
            }
            Some(
                value
                    .as_i64()
                    .ok_or_else(|| format!("{at}.min 必须是整数"))?,
            )
        }
    };
    let max = match v.get("max") {
        None | Some(Value::Null) => None,
        Some(value) => {
            if ty != ParamType::Int {
                return Err(format!("{at}.max 只能用于 int"));
            }
            Some(
                value
                    .as_i64()
                    .ok_or_else(|| format!("{at}.max 必须是整数"))?,
            )
        }
    };
    if min.is_some() != max.is_some() {
        return Err(format!("{at} 的 min/max 必须成对出现"));
    }
    if let (Some(a), Some(b)) = (min, max) {
        if a > b {
            return Err(format!("{at} 的 min 不能大于 max"));
        }
    }

    let choices = match v.get("choices") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => {
            if ty != ParamType::Choice {
                return Err(format!("{at}.choices 只能用于 choice"));
            }
            let arr = value
                .as_array()
                .ok_or_else(|| format!("{at}.choices 必须是字符串数组"))?;
            if arr.is_empty() || arr.len() > 64 {
                return Err(format!("{at}.choices 长度必须 1..=64"));
            }
            let mut seen = BTreeSet::new();
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| format!("{at}.choices 只能放字符串"))?;
                if !seen.insert(s) {
                    return Err(format!("{at}.choices 出现重复值 `{s}`"));
                }
                out.push(s.to_string());
            }
            out
        }
    };
    if ty == ParamType::Choice && choices.is_empty() {
        return Err(format!("{at} 是 choice，必须给非空 choices"));
    }

    let default = match v.get("default") {
        None | Some(Value::Null) => None,
        Some(value) => Some(match ty {
            ParamType::Bool => ParamValue::Bool(
                value
                    .as_bool()
                    .ok_or_else(|| format!("{at}.default 必须是布尔值"))?,
            ),
            ParamType::Int => {
                let n = value
                    .as_i64()
                    .ok_or_else(|| format!("{at}.default 必须是整数"))?;
                if let (Some(a), Some(b)) = (min, max) {
                    if n < a || n > b {
                        return Err(format!("{at}.default 不在 min/max 范围内"));
                    }
                }
                ParamValue::Int(n)
            }
            ParamType::Choice => {
                let s = value
                    .as_str()
                    .ok_or_else(|| format!("{at}.default 必须是字符串"))?;
                if !choices.iter().any(|c| c == s) {
                    return Err(format!("{at}.default 不在 choices 中"));
                }
                ParamValue::Text(s.to_string())
            }
            ParamType::Text => ParamValue::Text(
                value
                    .as_str()
                    .ok_or_else(|| format!("{at}.default 必须是字符串"))?
                    .to_string(),
            ),
        }),
    };

    Ok(ParamSpec {
        key,
        label,
        ty,
        required,
        default,
        min,
        max,
        choices,
    })
}

fn parse_input(v: &Value, at: &str) -> Result<InputSpec, String> {
    reject_unknown(
        v,
        &["name", "type", "required", "max_pixels", "max_bytes"],
        at,
    )?;
    let name = text_field(v, "name", at)?;
    if !is_token(&name, MAX_KEY_LEN) {
        return Err(format!("{at}.name 不是合法资源名"));
    }
    let type_s = text_field(v, "type", at)?;
    let ty = InputType::parse(&type_s).ok_or_else(|| format!("{at}.type=\"{type_s}\" 不受支持"))?;
    Ok(InputSpec {
        name,
        ty,
        required: bool_field(v, "required", false, at)?,
        max_pixels: positive_u64_field(v, "max_pixels", at)?,
        max_bytes: positive_u64_field(v, "max_bytes", at)?,
    })
}

fn parse_output(v: &Value, at: &str) -> Result<OutputSpec, String> {
    reject_unknown(
        v,
        &[
            "type",
            "required",
            "multiple",
            "max_pixels",
            "max_bytes",
            "media_type",
        ],
        at,
    )?;
    let type_s = text_field(v, "type", at)?;
    let ty =
        OutputType::parse(&type_s).ok_or_else(|| format!("{at}.type=\"{type_s}\" 不受支持"))?;
    Ok(OutputSpec {
        ty,
        required: bool_field(v, "required", false, at)?,
        multiple: bool_field(v, "multiple", false, at)?,
        max_pixels: positive_u64_field(v, "max_pixels", at)?,
        max_bytes: positive_u64_field(v, "max_bytes", at)?,
        media_type: optional_text_field(v, "media_type", at)?,
    })
}

fn parse_action(v: &Value, package_id: &str, index: usize) -> Result<ActionSpec, String> {
    let at = format!("actions[{index}]");
    reject_unknown(
        v,
        &[
            "id",
            "version",
            "title",
            "description",
            "mode",
            "params",
            "inputs",
            "outputs",
        ],
        &at,
    )?;
    let id = text_field(v, "id", &at)?;
    if !action_id_shape_ok(&id) {
        return Err(format!("{at}.id 不符合命名空间 id 格式"));
    }
    let prefix = format!("{package_id}.");
    let suffix = id
        .strip_prefix(&prefix)
        .ok_or_else(|| format!("{at}.id 不在包 `{package_id}` 的命名空间内"))?;
    if suffix.is_empty() {
        return Err(format!("{at}.id 缺少动作名"));
    }
    let version = v
        .get("version")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1)
        .ok_or_else(|| format!("{at}.version 必须是 1..=u32::MAX 的整数"))?;
    let mode_s = text_field(v, "mode", &at)?;
    let mode = match mode_s.as_str() {
        "once" => ActionMode::Once,
        "session" => ActionMode::Session,
        _ => return Err(format!("{at}.mode=\"{mode_s}\" 不受支持")),
    };

    let parse_vec = |key: &str| -> Result<Vec<Value>, String> {
        match v.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(value) => value
                .as_array()
                .map(<[Value]>::to_vec)
                .ok_or_else(|| format!("{at}.{key} 必须是数组")),
        }
    };
    let params = parse_vec("params")?;
    let inputs = parse_vec("inputs")?;
    let outputs = parse_vec("outputs")?;
    if params.len() > 64 || inputs.len() > 32 || outputs.len() > 32 {
        return Err(format!("{at} 的 params/inputs/outputs 数量超过上限"));
    }
    let params = params
        .iter()
        .enumerate()
        .map(|(i, item)| parse_param(item, &format!("{at}.params[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    for p in &params {
        if !seen.insert(p.key.as_str()) {
            return Err(format!("{at} 出现重复参数 key `{}`", p.key));
        }
    }
    let inputs = inputs
        .iter()
        .enumerate()
        .map(|(i, item)| parse_input(item, &format!("{at}.inputs[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    for input in &inputs {
        if !seen.insert(input.name.as_str()) {
            return Err(format!("{at} 出现重复输入 `{}`", input.name));
        }
    }
    let outputs = outputs
        .iter()
        .enumerate()
        .map(|(i, item)| parse_output(item, &format!("{at}.outputs[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(ActionSpec {
        id,
        version,
        title: optional_text_field(v, "title", &at)?,
        description: match v.get("description") {
            None | Some(Value::Null) => String::new(),
            Some(Value::Str(s)) if s.chars().count() <= 2000 => s.clone(),
            Some(Value::Str(_)) => return Err(format!("{at}.description 超过 2000 字符")),
            Some(_) => return Err(format!("{at}.description 必须是字符串")),
        },
        mode,
        params,
        inputs,
        outputs,
    })
}

/// 解析 `manifest.actions`。字段缺席 / `null` = 老插件，返回空表。
///
/// `command_ids` 给 schema 2 用：动作 id 的后缀必须落在某个命令 id 上，
/// 否则一个包级声明会不知该由哪枚 exe 执行，必须在解析期拒绝。
pub fn parse_actions(
    root: &Value,
    package_id: &str,
    command_ids: Option<&[String]>,
) -> Result<Vec<ActionSpec>, String> {
    let Some(value) = root.get("actions") else {
        return Ok(Vec::new());
    };
    if matches!(value, Value::Null) {
        return Ok(Vec::new());
    }
    let arr = value
        .as_array()
        .ok_or_else(|| "actions 必须是数组".to_string())?;
    if arr.len() > MAX_ACTIONS {
        return Err(format!("actions 最多 {MAX_ACTIONS} 条"));
    }
    let mut out = Vec::with_capacity(arr.len());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (i, item) in arr.iter().enumerate() {
        let spec = parse_action(item, package_id, i)?;
        if !seen.insert(spec.id.clone()) {
            return Err(format!("actions 出现重复 id `{}`", spec.id));
        }
        if let Some(ids) = command_ids {
            let prefix = format!("{package_id}.");
            let suffix = spec.id.strip_prefix(&prefix).unwrap_or("");
            let owned = ids
                .iter()
                .any(|id| suffix == id || suffix.starts_with(&format!("{id}.")));
            if !owned {
                return Err(format!(
                    "actions[{}] 的 id `{}` 不落在任何已声明命令上",
                    i, spec.id
                ));
            }
        }
        out.push(spec);
    }
    Ok(out)
}

/// `Manifest::parse` 的成功路径调用：覆盖同名包的动作表。
pub fn parse_and_store_actions(
    root: &Value,
    package_id: &str,
    command_ids: Option<&[String]>,
) -> Result<(), String> {
    let specs = parse_actions(root, package_id, command_ids)?;
    let mut map = lock_map();
    match command_ids {
        None => {
            map.remove(package_id);
            if !specs.is_empty() {
                map.insert(package_id.to_string(), specs);
            }
        }
        Some(ids) => {
            for id in ids {
                map.remove(&format!("{package_id}:{id}"));
            }
            let id_prefix = format!("{package_id}.");
            let mut by_command: BTreeMap<String, Vec<ActionSpec>> = BTreeMap::new();
            for spec in specs {
                let suffix = spec.id.strip_prefix(&id_prefix).unwrap_or("");
                let command = ids
                    .iter()
                    .filter(|id| suffix == id.as_str() || suffix.starts_with(&format!("{id}.")))
                    .max_by_key(|id| id.len())
                    .ok_or_else(|| format!("actions[{}] 无法归属到命令", spec.id))?;
                by_command.entry((*command).clone()).or_default().push(spec);
            }
            for (command, list) in by_command {
                map.insert(format!("{package_id}:{command}"), list);
            }
        }
    }
    Ok(())
}

/// 取某个已解析包（或其中某条命令）的动作声明。
pub fn declared_actions(package_id: &str, command_id: Option<&str>) -> Vec<ActionSpec> {
    let map = lock_map();
    let Some(command_id) = command_id else {
        let mut all = map.get(package_id).cloned().unwrap_or_default();
        let run_key_prefix = format!("{package_id}:");
        for (run_key, specs) in map.iter() {
            if run_key.starts_with(&run_key_prefix) {
                all.extend(specs.iter().cloned());
            }
        }
        return all;
    };
    let all = map
        .get(&format!("{package_id}:{command_id}"))
        .cloned()
        .unwrap_or_default();
    let id_prefix = format!("{package_id}.");
    let command_prefix = format!("{command_id}.");
    all.into_iter()
        .filter(|spec| match spec.id.strip_prefix(&id_prefix) {
            Some(suffix) => suffix == command_id || suffix.starts_with(&command_prefix),
            None => false,
        })
        .collect()
}

/// 无 `actions` 声明的命令维持旧身份：`run_key` 就是动作 id。
pub fn legacy_action(run_key: &str, title: &str) -> ActionSpec {
    ActionSpec {
        id: run_key.to_string(),
        version: 1,
        title: title.to_string(),
        description: "旧插件兼容动作：沿用 manifest 的 kind / 设置 / 默认行为".to_string(),
        mode: ActionMode::Once,
        params: Vec::new(),
        inputs: Vec::new(),
        outputs: vec![OutputSpec {
            ty: OutputType::Text,
            required: true,
            multiple: false,
            max_pixels: None,
            max_bytes: None,
            media_type: String::new(),
        }],
    }
}

/// `--action-arg key=value` 的原始串拆成键值对；值的类型转换交给 [`validate_args`]。
pub fn parse_cli_action_args(raw: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let (key, value) = item
            .split_once('=')
            .ok_or_else(|| format!("--action-arg 必须是 key=value：`{item}`"))?;
        if !is_token(key, MAX_KEY_LEN) {
            return Err(format!("--action-arg 的 key 不合法：`{key}`"));
        }
        out.push((key.to_string(), value.to_string()));
    }
    Ok(out)
}

/// 按 `ActionSpec` 严格校验一次运行参数：未知键、类型、范围、必填缺项全部拒绝。
pub fn validate_args(
    spec: &ActionSpec,
    args: &[(String, String)],
) -> Result<Vec<(String, ParamValue)>, String> {
    let mut out = Vec::with_capacity(args.len());
    let mut seen = BTreeSet::new();
    for (key, raw) in args {
        if !seen.insert(key.as_str()) {
            return Err(format!("未知参数重复出现：`{key}`"));
        }
        let param = spec
            .params
            .iter()
            .find(|p| p.key == *key)
            .ok_or_else(|| format!("未知参数：`{key}`"))?;
        let value = match param.ty {
            ParamType::Bool => ParamValue::Bool(match raw.as_str() {
                "true" => true,
                "false" => false,
                _ => {
                    return Err(format!(
                        "参数 `{key}` 必须是 bool（true/false），不能是 `{raw}`"
                    ))
                }
            }),
            ParamType::Int => {
                let n = raw
                    .parse::<i64>()
                    .map_err(|_| format!("参数 `{key}` 必须是整数，不能是 `{raw}`"))?;
                if let (Some(min), Some(max)) = (param.min, param.max) {
                    if n < min || n > max {
                        return Err(format!("参数 `{key}` 超出范围 {min}..={max}：{n}"));
                    }
                }
                ParamValue::Int(n)
            }
            ParamType::Choice => {
                if !param.choices.iter().any(|c| c == raw) {
                    return Err(format!("参数 `{key}` 不在 choices 中：`{raw}`"));
                }
                ParamValue::Text(raw.clone())
            }
            ParamType::Text => ParamValue::Text(raw.clone()),
        };
        out.push((key.clone(), value));
    }
    for param in &spec.params {
        if param.required && !seen.contains(param.key.as_str()) {
            return Err(format!("缺少必填参数：`{}`", param.key));
        }
    }
    Ok(out)
}

/// 首期实现不了的动作在此明确说“不支持”，不猜、不静默成功。
pub fn unsupported_reason(spec: &ActionSpec) -> Option<&'static str> {
    if spec.mode == ActionMode::Session {
        return Some("session 模式尚未实现，当前只执行 once 动作");
    }
    if let Some(input) = spec.inputs.iter().find(|i| i.ty != InputType::ImageRgba8) {
        if input.required {
            return Some("必填输入资源类型尚未通过命令行提供");
        }
        return Some("声明了尚未通过命令行提供的输入资源类型");
    }
    if let Some(output) = spec.outputs.iter().find(|o| !o.ty.executable()) {
        let _ = output;
        return Some("声明了尚未实现的输出资源类型（仅支持 text/table/image）");
    }
    None
}

/// 从同一份 descriptor 投影 MCP 工具 `inputSchema`，不另抄第二份参数说明。
pub fn input_schema_json(spec: &ActionSpec) -> String {
    let mut properties = Vec::with_capacity(spec.params.len());
    let mut required = Vec::new();
    for param in &spec.params {
        let mut fields: Vec<(String, Value)> = vec![
            ("type".into(), Value::Str(param.ty.schema_type().into())),
            ("title".into(), Value::Str(param.label.clone())),
        ];
        match param.ty {
            ParamType::Int => {
                if let Some(min) = param.min {
                    fields.push(("minimum".into(), Value::Num(min as f64)));
                }
                if let Some(max) = param.max {
                    fields.push(("maximum".into(), Value::Num(max as f64)));
                }
            }
            ParamType::Choice => {
                fields.push((
                    "enum".into(),
                    Value::Arr(param.choices.iter().cloned().map(Value::Str).collect()),
                ));
            }
            ParamType::Bool | ParamType::Text => {}
        }
        if let Some(default) = &param.default {
            let value = match default {
                ParamValue::Bool(b) => Value::Bool(*b),
                ParamValue::Int(n) => Value::Num(*n as f64),
                ParamValue::Text(s) => Value::Str(s.clone()),
            };
            fields.push(("default".into(), value));
        }
        properties.push((param.key.clone(), Value::Obj(fields)));
        if param.required {
            required.push(Value::Str(param.key.clone()));
        }
    }
    let schema = Value::Obj(vec![
        ("type".into(), Value::Str("object".into())),
        ("properties".into(), Value::Obj(properties)),
        ("required".into(), Value::Arr(required)),
        ("additionalProperties".into(), Value::Bool(false)),
    ]);
    to_json(&schema)
}

fn quote(s: &str) -> String {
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

fn to_json(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => n.to_string(),
        Value::Str(s) => quote(s),
        Value::Arr(items) => {
            let body = items.iter().map(to_json).collect::<Vec<_>>().join(",");
            format!("[{body}]")
        }
        Value::Obj(entries) => {
            let body = entries
                .iter()
                .map(|(k, v)| format!("{}:{}", quote(k), to_json(v)))
                .collect::<Vec<_>>()
                .join(",");
            format!("{{{body}}}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_root(text: &str) -> crate::core::json::Value {
        crate::core::json::parse(text).expect("测试 JSON 必须合法")
    }

    fn descriptor(mode: &str, params: &str, inputs: &str, outputs: &str) -> String {
        format!(
            r#"{{"actions":[{{"id":"demo.tools","version":1,"title":"演示","mode":"{mode}",
                "params":{params},"inputs":{inputs},"outputs":{outputs}}}]}}"#
        )
    }

    #[test]
    fn parses_supported_param_types_and_projects_tool_input_schema() {
        let root = parse_root(&descriptor(
            "once",
            r#"[{"key":"flag","label":"开关","type":"bool","default":false},
                 {"key":"level","label":"级别","type":"int","min":0,"max":10,"default":5},
                 {"key":"mode","label":"模式","type":"choice","choices":["a","b"],"required":true},
                 {"key":"note","label":"备注","type":"text"}]"#,
            "[]",
            r#"[{"type":"text","required":true}]"#,
        ));
        let specs = parse_actions(&root, "demo", None).expect("合法动作必须解析");
        assert_eq!(specs.len(), 1);
        let args = vec![
            ("flag".to_string(), "true".to_string()),
            ("level".to_string(), "7".to_string()),
            ("mode".to_string(), "a".to_string()),
            ("note".to_string(), "中文".to_string()),
        ];
        let validated = validate_args(&specs[0], &args).expect("四类参数都应校验通过");
        assert_eq!(validated.len(), 4);
        let schema = crate::core::json::parse(&input_schema_json(&specs[0]))
            .expect("工具入参必须是合法 JSON");
        let props = schema.get("properties").expect("properties 字段必须存在");
        assert!(
            props.get("flag").is_some()
                && props.get("level").is_some()
                && props.get("mode").is_some()
                && props.get("note").is_some(),
            "四类参数都要进 inputSchema"
        );
        assert_eq!(unsupported_reason(&specs[0]), None);
    }

    #[test]
    fn rejects_action_id_outside_the_package_namespace() {
        let root =
            parse_root(&descriptor("once", "[]", "[]", "[]").replace("demo.tools", "other.tools"));
        let err = parse_actions(&root, "demo", None).expect_err("跨包 id 必须拒绝");
        assert!(err.contains("命名空间"), "{err}");
    }

    #[test]
    fn rejects_unknown_descriptor_and_param_fields() {
        let root = parse_root(
            r#"{"actions":[{"id":"demo.tools","version":1,"mode":"once",
                "permissions":[],"params":[],"inputs":[],"outputs":[]}]}"#,
        );
        let err = parse_actions(&root, "demo", None).expect_err("未知字段必须拒绝");
        assert!(err.contains("未知字段"), "{err}");

        let root = parse_root(
            r#"{"actions":[{"id":"demo.tools","version":1,"mode":"once",
                "params":[{"key":"x","label":"X","type":"text","hint":"nope"}],
                "inputs":[],"outputs":[]}]}"#,
        );
        let err = parse_actions(&root, "demo", None).expect_err("参数未知字段必须拒绝");
        assert!(err.contains("未知字段"), "{err}");
    }

    #[test]
    fn rejects_wrong_types_out_of_range_and_unknown_arguments() {
        let root = parse_root(&descriptor(
            "once",
            r#"[{"key":"flag","label":"开关","type":"bool"},
                 {"key":"level","label":"级别","type":"int","min":0,"max":10}]"#,
            "[]",
            "[]",
        ));
        let spec = parse_actions(&root, "demo", None)
            .expect("descriptor")
            .remove(0);
        let err = validate_args(
            &spec,
            &[("flag".into(), "1".into()), ("level".into(), "5".into())],
        )
        .expect_err("int 不能冒充 bool");
        assert!(err.contains("bool"), "{err}");

        let err = validate_args(
            &spec,
            &[
                ("flag".into(), "true".into()),
                ("level".into(), "11".into()),
            ],
        )
        .expect_err("越界必须拒绝");
        assert!(err.contains("范围"), "{err}");

        let err = validate_args(
            &spec,
            &[
                ("flag".into(), "true".into()),
                ("level".into(), "5".into()),
                ("extra".into(), "x".into()),
            ],
        )
        .expect_err("未声明参数必须拒绝");
        assert!(err.contains("未知参数"), "{err}");
    }

    #[test]
    fn schema2_actions_must_belong_to_a_declared_command() {
        let root = parse_root(&descriptor("once", "[]", "[]", "[]"));
        let err = parse_actions(&root, "demo", Some(&["other".into()]))
            .expect_err("动作 id 不归任何命令时必须拒绝");
        assert!(err.contains("命令"), "{err}");
    }

    #[test]
    fn session_action_parses_but_execution_is_unsupported() {
        let root = parse_root(&descriptor("session", "[]", "[]", "[]"));
        let spec = parse_actions(&root, "demo", None)
            .expect("session 可解析")
            .remove(0);
        assert_eq!(spec.mode, ActionMode::Session);
        assert!(
            unsupported_reason(&spec).is_some_and(|s| s.contains("session")),
            "session 只解析、不执行"
        );
    }

    #[test]
    fn legacy_action_keeps_run_key_identity_and_empty_parameters() {
        let spec = legacy_action("analyze:levels", "色阶分析");
        assert_eq!(spec.id, "analyze:levels");
        assert!(spec.params.is_empty());
        assert_eq!(unsupported_reason(&spec), None);
        assert!(validate_args(&spec, &[]).is_ok());
    }

    #[test]
    fn cli_arg_parser_keeps_equals_in_the_value() {
        let args = parse_cli_action_args(&["note=a=b".into(), "level=3".into()])
            .expect("key=value 只按第一个等号切");
        assert_eq!(args[0].1, "a=b");
        assert!(parse_cli_action_args(&["oops".into()]).is_err());
    }

    #[test]
    fn input_schema_uses_json_schema_types_and_defaults() {
        let root = parse_root(&descriptor(
            "once",
            r#"[{"key":"flag","label":"开关","type":"bool","default":true},
                 {"key":"level","label":"级别","type":"int","default":5},
                 {"key":"mode","label":"模式","type":"choice","choices":["a","b"],"default":"a"},
                 {"key":"note","label":"备注","type":"text","default":"hi"}]"#,
            "[]",
            "[]",
        ));
        let specs = parse_actions(&root, "demo", None).expect("合法动作必须解析");
        let schema = crate::core::json::parse(&input_schema_json(&specs[0]))
            .expect("inputSchema 必须是合法 JSON");
        let props = schema.get("properties").expect("properties 必须存在");

        assert_eq!(
            props
                .get("flag")
                .and_then(|p| p.get("type"))
                .and_then(|v| v.as_str()),
            Some("boolean")
        );
        assert_eq!(
            props
                .get("flag")
                .and_then(|p| p.get("default"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            props
                .get("level")
                .and_then(|p| p.get("type"))
                .and_then(|v| v.as_str()),
            Some("integer")
        );
        assert_eq!(
            props
                .get("level")
                .and_then(|p| p.get("default"))
                .and_then(|v| v.as_u64()),
            Some(5)
        );
        assert_eq!(
            props
                .get("mode")
                .and_then(|p| p.get("type"))
                .and_then(|v| v.as_str()),
            Some("string")
        );
        assert_eq!(
            props
                .get("mode")
                .and_then(|p| p.get("default"))
                .and_then(|v| v.as_str()),
            Some("a")
        );
        assert_eq!(
            props
                .get("note")
                .and_then(|p| p.get("type"))
                .and_then(|v| v.as_str()),
            Some("string")
        );
        assert_eq!(
            props
                .get("note")
                .and_then(|p| p.get("default"))
                .and_then(|v| v.as_str()),
            Some("hi")
        );
    }
}
