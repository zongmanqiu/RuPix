//! 统一订阅目录纯模型（原型）：一份 JSON 描述 decoder/plugin/host 三类可下载资源。
//!
//! 不碰网络、文件与时钟；官方 Gitee / GitHub 是两条镜像订阅，由 [`group_mirrors`](crate::core::subscription::group_mirrors)
//! 把同 `(type, id, version)` 的端点合并成一条逻辑资源，避免用户看到重复行或手切来源。

use std::collections::BTreeMap;

use crate::core::json::{self, Value};

/// 当前只实现 v2 统一订阅；旧 decoders.json / plugins.json / update.json 由发布侧生成镜像订阅文件。
pub const SUBSCRIPTION_SCHEMA: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemType {
    Decoder,
    Plugin,
    Host,
}

impl ItemType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decoder => "decoder",
            Self::Plugin => "plugin",
            Self::Host => "host",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "decoder" | "解码器" => Some(Self::Decoder),
            "plugin" | "插件" => Some(Self::Plugin),
            "host" | "本体更新" | "更新" => Some(Self::Host),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    InstallDecoderDll,
    InstallPluginZip,
    ApplyHostUpdate,
}

impl Effect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InstallDecoderDll => "install_decoder_dll",
            Self::InstallPluginZip => "install_plugin_zip",
            Self::ApplyHostUpdate => "apply_host_update",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "install_decoder_dll" | "安装解码器" | "安装解码器DLL" => {
                Some(Self::InstallDecoderDll)
            }
            "install_plugin_zip" | "安装插件" | "安装插件ZIP" => {
                Some(Self::InstallPluginZip)
            }
            "apply_host_update" | "应用本体更新" | "更新本体" => {
                Some(Self::ApplyHostUpdate)
            }
            _ => None,
        }
    }

    fn matches(self, typ: ItemType) -> bool {
        matches!(
            (typ, self),
            (ItemType::Decoder, Self::InstallDecoderDll)
                | (ItemType::Plugin, Self::InstallPluginZip)
                | (ItemType::Host, Self::ApplyHostUpdate)
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionItem {
    pub typ: ItemType,
    pub effect: Effect,
    pub id: String,
    pub name: String,
    pub version: String,
    pub purpose: String,
    pub url: String,
    pub abi: Option<u32>,
    pub protocol: Option<u32>,
    /// 原始 JSON 对象的全部字段（保序，含未来扩展与用户自定义字段），供信息窗原样呈现与搜索。
    pub fields: Vec<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    pub id: String,
    pub label: String,
    pub official: bool,
    pub mirror: Option<String>,
    pub updated: String,
    pub items: Vec<SubscriptionItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub subscription: String,
    pub mirror: Option<String>,
    pub url: String,
    /// 该来源这一条的名称与说明（切换来源时展示同源信息，m421 H1）。
    pub name: String,
    pub purpose: String,
    /// 该镜像/订阅那份 JSON 的原始字段（每个文件只带一条下载地址）。
    pub fields: Vec<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupedItem {
    pub typ: ItemType,
    pub id: String,
    pub name: String,
    pub version: String,
    pub purpose: String,
    pub official: bool,
    pub endpoints: Vec<Endpoint>,
    /// 首个提供该条目的订阅项的原始字段。
    pub fields: Vec<(String, Value)>,
}

/// 核心字段允许英文键或中文别名；同一语义只取第一个命中的键。
fn str_field<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a str, String> {
    for key in keys {
        if let Some(s) = v.get(key).and_then(Value::as_str) {
            return Ok(s);
        }
    }
    Err(format!("订阅缺字段 {}", keys[0]))
}

/// 可选字符串字段：键不存在给 `None`；键一旦存在就必须真是字符串，
/// 类型错误（数字/数组/null）直接报错，不再被 `unwrap_or("")` 静默吞掉（m421 H3）。
fn opt_str_field<'a>(v: &'a Value, keys: &[&str]) -> Result<Option<&'a str>, String> {
    for key in keys {
        if let Some(val) = v.get(key) {
            return val
                .as_str()
                .map(Some)
                .ok_or_else(|| format!("订阅可选字段 {key} 必须是字符串"));
        }
    }
    Ok(None)
}

fn u32_field(v: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter().find_map(|key| {
        v.get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    })
}

/// 订阅 id 与条目版本共用插件侧唯一真源（v1 P2-4 / m421 J1：
/// 解析放行、安装拒绝的落差由此消除）。
fn safe_id(s: &str) -> Result<(), String> {
    // 与插件/解码器清单共用 Windows 安全词干判据，但订阅条目的短 id（如 `"d"`）
    // 与短版本号不受 `validate_id` 的 3 位下限约束；这里同样兼校版本字符串。
    if s.len() > 64 || !crate::core::ext::is_safe_windows_stem(s) {
        return Err(format!("订阅 id/版本不合法：{s}"));
    }
    Ok(())
}

/// 版本词干唯一真源：允许 `1.1.0-beta` 这类预发行后缀（升级择优走 `version_cmp`），
/// 但必须能安全拼进文件名——禁 `..`、路径分隔符、尾点与空白。
/// 订阅解析与扩展清单/安装入口共用这一把尺，避免「解析放行、安装拒绝」的落差。
pub(crate) fn safe_version(s: &str) -> Result<(), String> {
    if s.is_empty()
        || s.len() > 64
        || !s.as_bytes()[0].is_ascii_alphanumeric()
        || s.contains("..")
        || s.ends_with('.')
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!("订阅版本不合法：{s}"));
    }
    Ok(())
}

/// 校验订阅 / 安装下载地址：只许 http(s)，主机非空、不含凭据与空白/控制字符。
/// 唯一真源：订阅解析、自定义订阅输入与安装器入口统一调它，避免各层抄出不同口径。
pub fn safe_url(s: &str) -> Result<(), String> {
    if !(s.starts_with("https://") || s.starts_with("http://")) {
        return Err("下载地址只许 http/https".into());
    }
    let authority = s.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let authority = authority.split(['/', '?', '#']).next().unwrap_or("");
    // 凭据检测必须在按 ':' 切主机之前做：`user:pass@host` 若先切 host 会得到 "user"，
    // `@` 落在被丢弃的段里而漏检（m421 D1）。
    if authority.contains('@') {
        return Err("下载地址不许含凭据".into());
    }
    let host = authority.split(':').next().unwrap_or("");
    if host.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("下载地址不许含凭据、空白或空主机".into());
    }
    Ok(())
}

/// 校验一条已构造的订阅项（旧清单归一直接构造结构体时复用同一套规则）。
pub fn validate_item(item: &SubscriptionItem) -> Result<(), String> {
    crate::core::ext::validate_id(&item.id)?;
    safe_version(&item.version)?;
    safe_url(&item.url)?;
    if item.typ == ItemType::Decoder && item.abi.is_none() {
        return Err(format!("解码器 {} 缺合法 abi", item.id));
    }
    if item.typ == ItemType::Plugin && item.protocol.is_none() {
        return Err(format!("插件 {} 缺合法 protocol", item.id));
    }
    Ok(())
}

fn parse_item(v: &Value) -> Result<SubscriptionItem, String> {
    let typ =
        ItemType::parse(str_field(v, &["type", "类型"])?).ok_or("订阅条目 类型/type 不认识")?;
    let effect = Effect::parse(str_field(v, &["effect", "作用", "效果"])?)
        .ok_or("订阅条目 作用/effect 不认识")?;
    if !effect.matches(typ) {
        return Err(format!(
            "订阅条目 type={} 与 effect={} 不匹配",
            typ.as_str(),
            effect.as_str()
        ));
    }
    let id = str_field(v, &["id", "标识"])?.to_string();
    // 条目 id 最终要过插件/解码器安装的 `validate_id`（3..=64 位小写词干），
    // 解析期就用同一把尺，消除「解析放行、安装拒绝」（m421 J1）。
    crate::core::ext::validate_id(&id)?;
    let name = str_field(v, &["name", "名称"])?.to_string();
    let version = str_field(v, &["version", "版本"])?.to_string();
    safe_version(&version)?;
    let purpose = opt_str_field(v, &["purpose", "description", "说明", "用途", "描述"])?
        .unwrap_or("")
        .to_string();
    let url = str_field(v, &["url", "下载地址", "地址", "下载链接"])?.to_string();
    safe_url(&url)?;
    let abi = u32_field(v, &["abi", "ABI", "ABI 版本", "接口版本"]);
    let protocol = u32_field(v, &["protocol", "协议", "协议版本"]);
    if typ == ItemType::Decoder && abi.is_none() {
        return Err(format!("解码器 {id} 缺合法 ABI"));
    }
    if typ == ItemType::Plugin && protocol.is_none() {
        return Err(format!("插件 {id} 缺合法协议版本"));
    }
    // 下载地址由当前选中的订阅来源决定，属机器字段，不进入信息窗展示集合。
    const MACHINE_KEYS: [&str; 6] = ["url", "下载地址", "地址", "下载链接", "gitee", "github"];
    let fields = match v {
        Value::Obj(entries) => entries
            .iter()
            .filter(|(k, _)| !MACHINE_KEYS.contains(&k.as_str()))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    Ok(SubscriptionItem {
        typ,
        effect,
        id,
        name,
        version,
        purpose,
        url,
        abi,
        protocol,
        fields,
    })
}

/// 解析 v2 统一订阅 JSON。
pub fn parse(text: &str) -> Result<Subscription, String> {
    let root = json::parse(text).map_err(|e| format!("订阅 JSON：{e}"))?;
    let schema = root
        .get("schema")
        .or_else(|| root.get("结构版本"))
        .and_then(Value::as_u64)
        .ok_or("订阅缺字段 schema / 结构版本")?;
    if schema != SUBSCRIPTION_SCHEMA as u64 {
        return Err(format!(
            "订阅 schema={schema}，当前仅支持 {SUBSCRIPTION_SCHEMA}"
        ));
    }
    let id = str_field(&root, &["id", "标识"])?.to_string();
    safe_id(&id)?;
    let label = opt_str_field(&root, &["label", "名称", "订阅名称", "解码器名"])?
        .unwrap_or(&id)
        .to_string();
    let official = match root.get("official").or_else(|| root.get("官方")) {
        None => false,
        Some(v) => v.as_bool().ok_or("订阅字段 official 必须是布尔值")?,
    };
    let mirror = opt_str_field(&root, &["mirror", "镜像"])?.map(str::to_string);
    if let Some(m) = mirror.as_deref() {
        safe_id(m)?;
    }
    let updated = opt_str_field(&root, &["updated", "更新日期", "更新于"])?
        .unwrap_or("")
        .to_string();
    let arr = root
        .get("items")
        .or_else(|| root.get("条目"))
        .or_else(|| root.get("列表"))
        .and_then(Value::as_array)
        .ok_or("订阅缺条目数组")?;
    let mut items = Vec::with_capacity(arr.len());
    for (i, entry) in arr.iter().enumerate() {
        items.push(parse_item(entry).map_err(|e| format!("items[{i}]：{e}"))?);
    }
    Ok(Subscription {
        id,
        label,
        official,
        mirror,
        updated,
        items,
    })
}

/// 把多份订阅按 `(type, id, version)` 合并；官方镜像同条目只留一条逻辑资源，端点保留全部来源。
pub fn group_mirrors(subs: &[Subscription]) -> Vec<GroupedItem> {
    let mut map: BTreeMap<String, GroupedItem> = BTreeMap::new();
    for sub in subs {
        for item in &sub.items {
            let key = format!("{}|{}|{}", item.typ.as_str(), item.id, item.version);
            let entry = map.entry(key).or_insert_with(|| GroupedItem {
                typ: item.typ,
                id: item.id.clone(),
                name: item.name.clone(),
                version: item.version.clone(),
                purpose: item.purpose.clone(),
                official: false,
                endpoints: Vec::new(),
                fields: item.fields.clone(),
            });
            entry.official |= sub.official;
            if entry.fields.is_empty() && !item.fields.is_empty() {
                entry.fields = item.fields.clone();
            }
            if !entry
                .endpoints
                .iter()
                .any(|e| e.subscription == sub.id && e.url == item.url)
            {
                entry.endpoints.push(Endpoint {
                    subscription: sub.id.clone(),
                    mirror: sub.mirror.clone(),
                    url: item.url.clone(),
                    name: item.name.clone(),
                    purpose: item.purpose.clone(),
                    fields: item.fields.clone(),
                });
            }
        }
    }
    let mut out: Vec<GroupedItem> = map.into_values().collect();
    for g in &mut out {
        g.endpoints.sort_by(|a, b| {
            a.mirror
                .cmp(&b.mirror)
                .then_with(|| a.subscription.cmp(&b.subscription))
        });
    }
    out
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

/// 把任意 JSON 字段值转成供信息窗显示的文本：字符串原样，数组逐项、对象逐键展开。
pub fn display_value(v: &Value) -> String {
    match v {
        Value::Null => "（空）".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => {
            if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9.007_199_254_740_992e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        Value::Str(s) => {
            if s.is_empty() {
                "（空）".into()
            } else {
                s.clone()
            }
        }
        Value::Arr(items) => items
            .iter()
            .map(display_value)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Obj(entries) => entries
            .iter()
            .map(|(k, v)| format!("{k}: {}", display_value(v)))
            .collect::<Vec<_>>()
            .join("; "),
    }
}

/// 把任意 JSON 字段值原样序列化回 JSON 文本（缓存回写用，保留自定义字段与类型）。
pub fn value_json(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => {
            if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9.007_199_254_740_992e15 {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        Value::Str(s) => json_string(s),
        Value::Arr(items) => {
            let body = items.iter().map(value_json).collect::<Vec<_>>().join(",");
            format!("[{body}]")
        }
        Value::Obj(entries) => {
            let body = entries
                .iter()
                .map(|(k, v)| format!("{}:{}", json_string(k), value_json(v)))
                .collect::<Vec<_>>()
                .join(",");
            format!("{{{body}}}")
        }
    }
}

/// 一行机器可读摘要，供命令行预览；不下载、不安装。
pub fn summary_json(subs: &[Subscription]) -> String {
    let groups = group_mirrors(subs);
    let mut decoder = 0usize;
    let mut plugin = 0usize;
    let mut host = 0usize;
    for g in &groups {
        match g.typ {
            ItemType::Decoder => decoder += 1,
            ItemType::Plugin => plugin += 1,
            ItemType::Host => host += 1,
        }
    }
    let mut out = format!(
        "{{\"ok\":true,\"cmd\":\"subscription-summary\",\"code\":0,\"subscriptions\":{},\"items\":{},\"grouped\":{},\"byType\":{{\"decoder\":{decoder},\"plugin\":{plugin},\"host\":{host}}},\"groups\":[",
        subs.len(),
        subs.iter().map(|s| s.items.len()).sum::<usize>(),
        groups.len()
    );
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let mirror = g
            .endpoints
            .iter()
            .filter_map(|e| e.mirror.as_deref())
            .collect::<Vec<_>>()
            .join("+");
        out.push_str(&format!(
            "{{\"type\":{},\"id\":{},\"name\":{},\"version\":{},\"purpose\":{},\"official\":{},\"mirrors\":{},\"endpoints\":{}}}",
            json_string(g.typ.as_str()),
            json_string(&g.id),
            json_string(&g.name),
            json_string(&g.version),
            json_string(&g.purpose),
            g.official,
            json_string(&mirror),
            g.endpoints.len()
        ));
    }
    out.push_str("]}");
    out
}
