//! 统一下载目录的纯视图模型：旧清单归一 + v2 订阅投影成一行一资源。
//!
//! 不碰网络、文件与 UI。旧 `decoders.json` / `plugins.json` / `update.json` 先转成
//! 两条官方镜像订阅，再由 [`subscription::group_mirrors`] 合并端点，避免用户看到重复行。

use std::collections::BTreeMap;

use crate::core::json::{self, Value};
use crate::core::subscription::{
    self, group_mirrors, Effect, GroupedItem, ItemType, Subscription, SubscriptionItem,
};

/// 本体更新条目的用途文案：必须明确替换范围，不暗示动用户数据。
pub const HOST_PURPOSE: &str = "替换宿主 rupix.exe，不改动用户数据";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadKind {
    Decoder,
    Plugin,
    Host,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadEndpoint {
    /// 展示给用户的具体来源名（如「RuPix 解码器(Gitee)」或自定义订阅名）。
    pub label: String,
    pub mirror: Option<String>,
    pub subscription: String,
    pub url: String,
    /// 该来源这一条的名称与说明（切换来源时展示同源信息，m421 H1）。
    pub name: String,
    pub purpose: String,
    /// 该来源那份订阅 JSON 的原始字段（单一下载地址）。
    pub fields: Vec<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadItem {
    pub kind: DownloadKind,
    pub id: String,
    pub name: String,
    pub version: String,
    pub purpose: String,
    /// 原始 JSON 字段（保序），信息窗原样呈现，搜索也覆盖全部字段。
    pub fields: Vec<(String, Value)>,
    pub endpoints: Vec<DownloadEndpoint>,
    pub official: bool,
    pub source: String,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionSource {
    pub id: String,
    pub label: String,
    pub official: bool,
    pub mirror: Option<String>,
    pub enabled: bool,
    pub url: String,
}

/// 当前已安装集合。`decoders` / `plugins` 可填纯 `id`（已装任意版本）或
/// `<id>_<version>`（已装该精确版本，便于上层区分"已安装"与"可升级"）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledSet {
    pub decoders: Vec<String>,
    pub plugins: Vec<String>,
    pub host_version: String,
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("清单缺字段 {key} 或不是字符串"))
}

fn required_u32(v: &Value, key: &str) -> Result<u32, String> {
    match v
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
    {
        Some(n) if n > 0 => Ok(n),
        _ => Err(format!("清单缺合法 {key}")),
    }
}

fn raw_fields(value: &Value) -> Vec<(String, Value)> {
    match value {
        Value::Obj(entries) => entries.clone(),
        _ => Vec::new(),
    }
}

/// 仅用于旧清单归一：把字节数按统一 MB 口径写成订阅 JSON 的「大小」字段。
fn size_to_display(raw: &str) -> String {
    match raw.trim().parse::<u64>() {
        Ok(bytes) => crate::core::util::fmt_mb(bytes),
        Err(_) => raw.to_string(),
    }
}

/// 旧清单每条都带 `gitee` / `github` 两列；归一成单地址订阅时只保留该镜像，
/// 并按默认订阅 JSON 的字段顺序写出核心字段（宿主只照 JSON 顺序显示，不再排序）。
fn mirror_display_fields(entry: &Value) -> Vec<(String, Value)> {
    const ORDER: [&str; 15] = [
        "名称",
        "标识",
        "版本",
        "ABI 版本",
        "协议版本",
        "需要宿主",
        "作者",
        "许可证",
        "发行时间",
        "说明",
        "支持格式",
        "类别",
        "能力",
        "文件",
        "大小",
    ];
    const RENAME: [(&str, &str); 18] = [
        ("id", "标识"),
        ("name", "名称"),
        ("version", "版本"),
        ("abi", "ABI 版本"),
        ("protocol", "协议版本"),
        ("desc", "说明"),
        ("description", "说明"),
        ("formats", "支持格式"),
        ("author", "作者"),
        ("license", "许可证"),
        ("size", "大小"),
        ("released", "发行时间"),
        ("published", "发行时间"),
        ("min_host", "需要宿主"),
        ("kind", "类别"),
        ("capabilities", "能力"),
        ("file", "文件"),
        ("notes", "说明"),
    ];
    let mut values: Vec<(String, Value)> = Vec::new();
    for (key, value) in raw_fields(entry) {
        if matches!(
            key.as_str(),
            "gitee"
                | "github"
                | "urls"
                | "url"
                | "下载地址"
                | "type"
                | "effect"
                | "类型"
                | "作用"
                | "来源"
        ) {
            continue;
        }
        let display_key = RENAME
            .iter()
            .find(|(old, _)| *old == key.as_str())
            .map(|(_, new)| *new)
            .unwrap_or(key.as_str());
        let value = if display_key == "大小" {
            Value::Str(size_to_display(&subscription::display_value(&value)))
        } else {
            value
        };
        if let Some(pos) = values.iter().position(|(k, _)| k == display_key) {
            values[pos].1 = value;
        } else {
            values.push((display_key.to_string(), value));
        }
    }
    let mut out = Vec::new();
    for key in ORDER {
        if let Some(pos) = values.iter().position(|(k, _)| k == key) {
            out.push(values.remove(pos));
        }
    }
    out.extend(values);
    out
}

fn official_mirrors(
    category: &str,
    family: &str,
    gitee: Vec<SubscriptionItem>,
    github: Vec<SubscriptionItem>,
    updated: &str,
) -> Vec<Subscription> {
    vec![
        Subscription {
            id: format!("official-{category}-gitee"),
            label: format!("{family}(Gitee)"),
            official: true,
            mirror: Some("gitee".into()),
            updated: updated.into(),
            items: gitee,
        },
        Subscription {
            id: format!("official-{category}-github"),
            label: format!("{family}(GitHub)"),
            official: true,
            mirror: Some("github".into()),
            updated: updated.into(),
            items: github,
        },
    ]
}

fn decoder_items(entry: &Value) -> Result<(SubscriptionItem, SubscriptionItem), String> {
    let id = field(entry, "id")?;
    let name = field(entry, "name")?;
    let version = field(entry, "version")?;
    let abi = required_u32(entry, "abi")?;
    let purpose = entry.get("desc").and_then(Value::as_str).unwrap_or("");
    let gitee_url = field(entry, "gitee")?.to_string();
    let github_url = field(entry, "github")?.to_string();
    let gitee = SubscriptionItem {
        typ: ItemType::Decoder,
        effect: Effect::InstallDecoderDll,
        id: id.to_string(),
        name: name.to_string(),
        version: version.to_string(),
        purpose: purpose.to_string(),
        url: gitee_url.clone(),
        abi: Some(abi),
        protocol: None,
        fields: mirror_display_fields(entry),
    };
    let github = SubscriptionItem {
        url: github_url.clone(),
        fields: mirror_display_fields(entry),
        ..gitee.clone()
    };
    subscription::validate_item(&gitee)?;
    subscription::validate_item(&github)?;
    Ok((gitee, github))
}

fn plugin_items(entry: &Value) -> Result<(SubscriptionItem, SubscriptionItem), String> {
    let id = field(entry, "id")?;
    let name = field(entry, "name")?;
    let version = field(entry, "version")?;
    let protocol = required_u32(entry, "protocol")?;
    let purpose = entry
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let gitee_url = field(entry, "gitee")?.to_string();
    let github_url = field(entry, "github")?.to_string();
    let gitee = SubscriptionItem {
        typ: ItemType::Plugin,
        effect: Effect::InstallPluginZip,
        id: id.to_string(),
        name: name.to_string(),
        version: version.to_string(),
        purpose: purpose.to_string(),
        url: gitee_url.clone(),
        abi: None,
        protocol: Some(protocol),
        fields: mirror_display_fields(entry),
    };
    let github = SubscriptionItem {
        url: github_url.clone(),
        fields: mirror_display_fields(entry),
        ..gitee.clone()
    };
    subscription::validate_item(&gitee)?;
    subscription::validate_item(&github)?;
    Ok((gitee, github))
}

/// 旧 `decoders.json` 顶层数组 → 两条官方镜像订阅；原始字段全部保留供信息窗与搜索使用。
pub fn normalize_legacy_decoders(text: &str) -> Result<Vec<Subscription>, String> {
    let root = json::parse(text).map_err(|e| format!("解码器清单 JSON：{e}"))?;
    let arr = root.as_array().ok_or("解码器清单顶层必须是数组")?;
    let mut gitee = Vec::with_capacity(arr.len());
    let mut github = Vec::with_capacity(arr.len());
    for (i, entry) in arr.iter().enumerate() {
        let (g, h) = decoder_items(entry).map_err(|e| format!("decoders.json[{i}]：{e}"))?;
        gitee.push(g);
        github.push(h);
    }
    Ok(official_mirrors(
        "decoders",
        "RuPix 解码器",
        gitee,
        github,
        "",
    ))
}

/// 旧 `plugins.json` 顶层数组 → 两条官方镜像订阅。
pub fn normalize_legacy_plugins(text: &str) -> Result<Vec<Subscription>, String> {
    let root = json::parse(text).map_err(|e| format!("插件清单 JSON：{e}"))?;
    let arr = root.as_array().ok_or("插件清单顶层必须是数组")?;
    let mut gitee = Vec::with_capacity(arr.len());
    let mut github = Vec::with_capacity(arr.len());
    for (i, entry) in arr.iter().enumerate() {
        let (g, h) = plugin_items(entry).map_err(|e| format!("plugins.json[{i}]：{e}"))?;
        gitee.push(g);
        github.push(h);
    }
    Ok(official_mirrors("plugins", "RuPix 插件", gitee, github, ""))
}

/// 旧 `update.json` 对象 → 两条官方镜像的 `Host` 订阅。
pub fn normalize_legacy_update(text: &str) -> Result<Vec<Subscription>, String> {
    let root = json::parse(text).map_err(|e| format!("更新清单 JSON：{e}"))?;
    if !matches!(root, Value::Obj(_)) {
        return Err("更新清单顶层必须是对象".into());
    }
    let version = field(&root, "version")?;
    let published = root.get("published").and_then(Value::as_str).unwrap_or("");
    if root.get("notes").is_some_and(|n| n.as_str().is_none()) {
        return Err("更新清单 notes 必须是字符串".into());
    }
    let urls = root.get("urls").ok_or("更新清单缺字段 urls")?;
    let gitee_url = field(urls, "gitee")?.to_string();
    let github_url = field(urls, "github")?.to_string();
    let g = SubscriptionItem {
        typ: ItemType::Host,
        effect: Effect::ApplyHostUpdate,
        id: "rupix".into(),
        name: "RuPix 本体更新".into(),
        version: version.to_string(),
        purpose: HOST_PURPOSE.into(),
        url: gitee_url.clone(),
        abi: None,
        protocol: None,
        fields: mirror_display_fields(&root),
    };
    let h = SubscriptionItem {
        url: github_url.clone(),
        fields: mirror_display_fields(&root),
        ..g.clone()
    };
    subscription::validate_item(&g)?;
    subscription::validate_item(&h)?;
    Ok(official_mirrors(
        "update",
        "RuPix 更新",
        vec![g],
        vec![h],
        published,
    ))
}

fn kind_of(typ: ItemType) -> DownloadKind {
    match typ {
        ItemType::Decoder => DownloadKind::Decoder,
        ItemType::Plugin => DownloadKind::Plugin,
        ItemType::Host => DownloadKind::Host,
    }
}

fn installed_match(entry: &str, id: &str, version: &str) -> bool {
    entry == id || entry == format!("{id}_{version}")
}

fn family_label(typ: ItemType) -> &'static str {
    match typ {
        ItemType::Decoder => "RuPix 解码器",
        ItemType::Plugin => "RuPix 插件",
        ItemType::Host => "RuPix 更新",
    }
}

fn source_label(g: &GroupedItem, labels: &BTreeMap<&str, &str>) -> String {
    if g.official && g.endpoints.iter().all(|e| e.mirror.is_some()) {
        return family_label(g.typ).to_string();
    }
    let mut names: Vec<String> = Vec::new();
    for e in &g.endpoints {
        let name = labels
            .get(e.subscription.as_str())
            .copied()
            .unwrap_or(&e.subscription)
            .to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join("+")
}

fn endpoint_label(
    _g: &GroupedItem,
    e: &subscription::Endpoint,
    labels: &BTreeMap<&str, &str>,
) -> String {
    labels
        .get(e.subscription.as_str())
        .copied()
        .unwrap_or(&e.subscription)
        .to_string()
}

/// 把任意 v2 订阅合并为统一目录；按 `InstalledSet` 标安装态，按订阅标签保留来源。
pub fn from_subscriptions(subs: &[Subscription], installed: &InstalledSet) -> Vec<DownloadItem> {
    let labels: BTreeMap<&str, &str> = subs
        .iter()
        .map(|s| (s.id.as_str(), s.label.as_str()))
        .collect();
    group_mirrors(subs)
        .into_iter()
        .map(|g| {
            let is_installed = match g.typ {
                ItemType::Decoder => installed
                    .decoders
                    .iter()
                    .any(|s| installed_match(s, &g.id, &g.version)),
                ItemType::Plugin => installed
                    .plugins
                    .iter()
                    .any(|s| installed_match(s, &g.id, &g.version)),
                ItemType::Host => installed.host_version == g.version,
            };
            DownloadItem {
                kind: kind_of(g.typ),
                id: g.id.clone(),
                name: g.name.clone(),
                version: g.version.clone(),
                purpose: g.purpose.clone(),
                fields: g.fields.clone(),
                endpoints: g
                    .endpoints
                    .iter()
                    .map(|e| DownloadEndpoint {
                        label: endpoint_label(&g, e, &labels),
                        mirror: e.mirror.clone(),
                        subscription: e.subscription.clone(),
                        url: e.url.clone(),
                        name: e.name.clone(),
                        purpose: e.purpose.clone(),
                        fields: e.fields.clone(),
                    })
                    .collect(),
                official: g.official,
                source: source_label(&g, &labels),
                installed: is_installed,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_size_normalizes_to_mb_in_subscription_json() {
        assert_eq!(size_to_display("2323968"), "2.22 MB");
        assert_eq!(size_to_display("207916"), "0.20 MB");
        assert_eq!(size_to_display("4096"), "0.00 MB");
        assert_eq!(size_to_display("512"), "0.00 MB");
        assert_eq!(size_to_display("自定义"), "自定义");
    }
}
