//! 「下载」页：官方锁定订阅 + 用户自定义订阅，以及统一资源目录与显式下载动作。
//!
//! 进页只读本地缓存，不联网；联网只由显式「刷新 / 下载 / 升级 / 替换宿主本体」触发。
//! 订阅开放：不做签名、审批、白名单；官方解码器 / 插件 Gitee / GitHub 四镜锁定不可删。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windui::core::EventCtx;
use windui::signal::signal;

use super::*;
use crate::core::download::{
    DownloadEndpoint, DownloadItem, DownloadKind, InstalledSet, SubscriptionSource,
};
use crate::core::subscription::{self, Subscription};
use crate::extensions::remote::SubscriptionStore;

const MAX_SUBSCRIPTION_BYTES: usize = 1 << 20;

fn current_source_id(sources: Vec<SubscriptionSource>, index: usize) -> String {
    sources
        .get(index)
        .map(|s| s.id.clone())
        .unwrap_or_else(|| "official-decoders-gitee".to_string())
}

fn fallback_endpoint(url: &str) -> DownloadEndpoint {
    DownloadEndpoint {
        label: String::new(),
        mirror: None,
        subscription: String::new(),
        url: url.to_string(),
        name: String::new(),
        purpose: String::new(),
        fields: Vec::new(),
    }
}

/// 下载页的三类动作：安装两型带 `(id, version, 下载地址)`，本体更新带选中的下载地址。
/// 版本随命令一起冻结，避免按 id 回读时把同 id 的其它版本套到本行端点上。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadCommand {
    InstallDecoder(String, String, String),
    InstallPlugin(String, String, String),
    ApplyHostUpdate(String),
}

/// 下载页的常驻信号（与 `shortcuts_ui` 同款：窗口外建、不随 SignalScope 回收）。
#[derive(Clone, Copy)]
pub struct DownloadSignals {
    pub items: Signal<Vec<DownloadItem>>,
    pub view: Signal<Vec<DownloadItem>>,
    /// 当前可选来源列表与下拉选中序号（均为设置窗外根信号，不随 SignalScope 回收）。
    pub sources: Signal<Vec<SubscriptionSource>>,
    /// 当前自定义订阅（显示名取自成功解析到的订阅 JSON `label`，解析不到时才回退链接）。
    pub custom_sources: Signal<Vec<SubscriptionSource>>,
    pub source: Signal<usize>,
    /// 最近已按来源触发过刷新的 source id，避免重复联网。
    pub last_refreshed: Signal<String>,
    pub search: Signal<String>,
    pub sub_url: Signal<String>,
    /// 当前来源可下载数的红色状态文本，显示在下载列表工具行下方；不占用搜索框占位符。
    pub status: Signal<String>,
    /// 刷新瞬时提示，失败另走 `push_notice`；不占界面状态行。
    pub notice: Signal<String>,
    /// 本体更新二步确认：`(版本, 端点序号)`；None = 尚未确认。
    pub host_confirm: Signal<Option<(String, usize)>>,
}

impl DownloadSignals {
    fn new() -> Self {
        let items = signal(Vec::<DownloadItem>::new());
        let sources = signal(Vec::<SubscriptionSource>::new());
        let source = signal(0usize);
        let search = signal(String::new());
        let view = search.map(move |q| {
            let id = current_source_id(sources.get(), source.get());
            filter_download_items(&items.get(), &id, q)
        });
        let status = search.map(move |q| {
            let n = view.get().len();
            if q.trim().is_empty() {
                format!("{n} 个可下载")
            } else {
                format!("匹配 {n} 个")
            }
        });
        Self {
            items,
            view,
            sources,
            custom_sources: signal(Vec::new()),
            source,
            last_refreshed: signal(String::new()),
            search,
            sub_url: signal(String::new()),
            status,
            notice: signal(String::new()),
            host_confirm: signal(None),
        }
    }

    pub fn bump(&self) {
        let q = self.search.get();
        self.search.set(q);
    }

    pub fn source_id(&self) -> String {
        current_source_id(self.sources.get(), self.source.get())
    }

    pub fn set_source(&self, id: &str) {
        if let Some(idx) = self.sources.get().iter().position(|s| s.id == id) {
            self.source.set(idx);
            self.bump();
        }
    }

    pub fn set_notice(&self, text: impl Into<String>) {
        self.notice.set(text.into());
    }

    /// 在线订阅只在抓取并 `subscription::parse` 成功、且属于本次待添加 URL 时写配置。
    pub fn commit_custom_refresh_result(
        cfg: &mut Config,
        pending_add: Option<String>,
        url: &str,
        result: &Result<Subscription, String>,
    ) -> bool {
        let Some(pending) = pending_add else {
            return false;
        };
        if pending != url || result.is_err() {
            return false;
        }
        add_custom_subscription(cfg, url).is_ok()
    }

    pub fn set_subscriptions(&self, subs: &[Subscription], installed: &InstalledSet) {
        self.items
            .set(crate::core::download::from_subscriptions(subs, installed));
        self.bump();
    }

    /// 进「下载」页：只读本地缓存，不自动联网。
    pub fn enter(&self, config: &Config) {
        enter_downloads(*self, config);
    }

    /// 设置窗 250 ms 轮询：只消费显式刷新的后台结果，不自动发起请求。
    pub fn poll(&self, config: &Rc<RefCell<Config>>) -> bool {
        poll_download(*self, config)
    }
}

std::thread_local! {
    static DOWNLOAD: DownloadSignals = DownloadSignals::new();
}

/// 下载页的信号单例（进程级线程私有一份，界面/测试读同一处）。
pub fn download_signals() -> DownloadSignals {
    DOWNLOAD.with(|d| *d)
}

fn source_mirror(source_id: &str) -> Option<&'static str> {
    if source_id.ends_with("-gitee") {
        Some("gitee")
    } else if source_id.ends_with("-github") {
        Some("github")
    } else {
        None
    }
}

fn official_category(source_id: &str) -> Option<&'static str> {
    if source_id.starts_with("official-decoders-") {
        Some("decoders")
    } else if source_id.starts_with("official-plugins-") {
        Some("plugins")
    } else {
        None
    }
}

/// 取某个条目在指定来源下的唯一端点；官方四份订阅与自定义订阅均按订阅 id 精确匹配。
pub fn endpoint_for_source(
    item: &DownloadItem,
    source_id: &str,
) -> Option<crate::core::download::DownloadEndpoint> {
    item.endpoints
        .iter()
        .find(|e| e.subscription == source_id)
        .cloned()
}

/// 由已冻结的行身份直接构造下载命令，不再回读 `dl.items` 按 id 猜版本。
/// 同 id 多版本时，版本与端点必须来自同一行（跨边界状态冻结纪律）。
pub fn row_download_command(item: &DownloadItem, source_id: &str) -> Option<DownloadCommand> {
    let endpoint = endpoint_for_source(item, source_id)?;
    match item.kind {
        DownloadKind::Decoder => Some(DownloadCommand::InstallDecoder(
            item.id.clone(),
            item.version.clone(),
            endpoint.url,
        )),
        DownloadKind::Plugin => Some(DownloadCommand::InstallPlugin(
            item.id.clone(),
            item.version.clone(),
            endpoint.url,
        )),
        // 本体更新走二步显式确认，不直接投递命令。
        DownloadKind::Host => None,
    }
}

/// 信息窗单实例键：必须含版本，否则同 id 多版本会共用一扇窗、显示错版本信息。
pub fn download_info_key(item: &DownloadItem) -> String {
    let kind_key = match item.kind {
        DownloadKind::Decoder => "decoder",
        DownloadKind::Plugin => "plugin",
        DownloadKind::Host => "host",
    };
    format!("download-info-{kind_key}-{}-{}", item.id, item.version)
}

/// 按当前来源过滤并收敛端点，再按搜索词过滤（不按类型分栏）。
pub fn filter_download_items(
    items: &[DownloadItem],
    source_id: &str,
    query: &str,
) -> Vec<DownloadItem> {
    let q = query.trim().to_lowercase();
    items
        .iter()
        .filter_map(|item| {
            let endpoint = endpoint_for_source(item, source_id)?;
            let mut out = item.clone();
            out.endpoints = vec![endpoint];
            // 信息窗与搜索只看当前选中来源那份订阅 JSON 的字段/名称/说明；来源无字段时也必须清空，
            // 不能回退到 `group_mirrors` 保留的其它来源字段（m421 H1）。
            if let Some(ep) = out.endpoints.first() {
                out.fields = ep.fields.clone();
                if !ep.name.is_empty() {
                    out.name = ep.name.clone();
                }
                if !ep.purpose.is_empty() {
                    out.purpose = ep.purpose.clone();
                }
            }
            if !q.is_empty() {
                let ep = &out.endpoints[0];
                let hit = out.name.to_lowercase().contains(&q)
                    || out.id.to_lowercase().contains(&q)
                    || out.purpose.to_lowercase().contains(&q)
                    || out.source.to_lowercase().contains(&q)
                    || ep.label.to_lowercase().contains(&q)
                    || ep.url.to_lowercase().contains(&q)
                    || out.fields.iter().any(|(key, value)| {
                        key.to_lowercase().contains(&q)
                            || subscription::display_value(value)
                                .to_lowercase()
                                .contains(&q)
                    });
                if !hit {
                    return None;
                }
            }
            Some(out)
        })
        .collect()
}

fn fnv_hash(text: &str) -> String {
    let mut h = 0xcbf29ce484222325u64;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:012x}")
}

fn subscriptions_dir(docs: &Path) -> PathBuf {
    docs.join("subscriptions")
}

/// 订阅缓存原子落盘：先写同目录 `.json.part` 再 rename 覆盖目标，失败清临时件。
/// 避免并发读（或进程中断）读到半截 JSON，与导入路径共用一套写法。
fn atomic_write(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("建订阅目录失败：{e}"))?;
    }
    let part = target.with_extension("json.part");
    std::fs::write(&part, bytes).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("写订阅缓存失败：{e}")
    })?;
    std::fs::rename(&part, target).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("订阅缓存落盘失败：{e}")
    })
}

/// 导入本地 v2 订阅 JSON：解析校验后落 `<exe>/docs/subscriptions/local-<hash>.json`，
/// 并把 `local:<hash>` 追加进 `subscription_custom`（ini 键：subscription_custom）。
pub fn import_local_json(path: &str, cfg: &mut Config, docs: &Path) -> Result<String, String> {
    // 同步在 UI 线程读 + 解析，必须像在线抓取一样有界；先 metadata 预筛，
    // 再用 take(max+1) 兜住 TOCTOU（文件在两次读之间被换大）。
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("读本地订阅失败：{e}"))?;
    let too_big = || format!("本地订阅超过 {} MiB", MAX_SUBSCRIPTION_BYTES / (1 << 20));
    if file
        .metadata()
        .map(|m| m.len() > MAX_SUBSCRIPTION_BYTES as u64)
        .unwrap_or(false)
    {
        return Err(too_big());
    }
    let mut buf = Vec::new();
    file.take((MAX_SUBSCRIPTION_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读本地订阅失败：{e}"))?;
    if buf.len() > MAX_SUBSCRIPTION_BYTES {
        return Err(too_big());
    }
    let text = String::from_utf8(buf).map_err(|_| "本地订阅不是合法 UTF-8".to_string())?;
    let _ = subscription::parse(&text)?;
    let key = format!("local:{}", fnv_hash(&text));
    let target =
        subscriptions_dir(docs).join(format!("local-{}.json", key.trim_start_matches("local:")));
    atomic_write(&target, text.as_bytes()).map_err(|e| format!("本地订阅落盘失败：{e}"))?;
    if !cfg.subscription_custom.contains(&key) {
        cfg.subscription_custom.push(key.clone());
        crate::core::config::mark_dirty();
    }
    Ok(key)
}

/// 添加自定义订阅 URL（或已导入的 `local:<hash>`）；只写 `subscription_custom`
/// （ini 键：subscription_custom），官方两镜不在此列。
pub fn add_custom_subscription(cfg: &mut Config, input: &str) -> Result<(), String> {
    let url = input.trim();
    if !url.starts_with("local:") {
        subscription::safe_url(url)?;
    } else if url.len() <= 6 || !url[6..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("本地订阅标识不合法".into());
    }
    if cfg.subscription_custom.iter().any(|x| x == url) {
        return Ok(());
    }
    cfg.subscription_custom.push(url.to_string());
    crate::core::config::mark_dirty();
    Ok(())
}

/// 删除自定义订阅，并清理它在禁用表里的 id（ini 键：subscription_custom / subscription_disabled）。
pub fn remove_subscription(cfg: &mut Config, id: &str) -> Result<(), String> {
    if SubscriptionStore::official_sources()
        .iter()
        .any(|s| s.id == id)
    {
        return Err("RuPix 内置来源锁定，不可删除".into());
    }
    let Some(src) = SubscriptionStore::custom_sources(cfg)
        .into_iter()
        .find(|s| s.id == id)
    else {
        return Err("找不到这条自定义订阅".into());
    };
    cfg.subscription_custom.retain(|x| x != &src.url);
    cfg.subscription_disabled.retain(|x| x != id);
    crate::core::config::mark_dirty();
    // 同步删掉缓存正文（m421 F1）：只删这一条对应的缓存，不碰其它订阅与官方夹具。
    if let Some(docs) = crate::core::paths::docs_dir() {
        let dir = subscriptions_dir(&docs);
        let cache = if let Some(rest) = src.url.strip_prefix("local:") {
            dir.join(format!("local-{rest}.json"))
        } else {
            dir.join(format!("custom-{}.json", fnv_hash(&src.url)))
        };
        let _ = std::fs::remove_file(&cache);
    }
    Ok(())
}

/// 自定义 URL 刷新结果的进程级槽位：后台只落订阅与本地缓存，UI 250 ms 轮询取走。
#[derive(Default)]
struct CustomRefresh {
    running: bool,
    done: Option<(String, Result<Subscription, String>)>,
    pending_add: Option<String>,
}

static CUSTOM_REFRESH: Mutex<CustomRefresh> = Mutex::new(CustomRefresh {
    running: false,
    done: None,
    pending_add: None,
});

static CUSTOM_CACHE: Mutex<BTreeMap<String, Subscription>> = Mutex::new(BTreeMap::new());

/// 显式「刷新」一条自定义 http(s) 订阅；`local:` 订阅直接本地读取，绝不联网。
pub fn start_refresh_custom(url: &str, docs: Option<PathBuf>) -> Result<(), String> {
    if url.starts_with("local:") {
        return Ok(());
    }
    spawn_custom_refresh(url, docs, None)
}

/// 添加在线订阅：后台抓取并解析，成功回投后才写 `subscription_custom`。
pub fn start_add_online_subscription(url: &str, docs: Option<PathBuf>) -> Result<(), String> {
    let url = url.trim();
    subscription::safe_url(url)?;
    spawn_custom_refresh(url, docs, Some(url.to_string()))
}

fn spawn_custom_refresh(
    url: &str,
    docs: Option<PathBuf>,
    pending_add: Option<String>,
) -> Result<(), String> {
    subscription::safe_url(url)?;
    {
        let mut g = CUSTOM_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        if g.running {
            return Err("正在刷新订阅".into());
        }
        g.running = true;
        g.pending_add = pending_add;
    }
    let job = url.to_string();
    let spawned = std::thread::Builder::new()
        .name("subscription-refresh".into())
        .spawn(move || {
            let result = crate::platform::http::get(&job, MAX_SUBSCRIPTION_BYTES)
                .and_then(|bytes| {
                    let text =
                        String::from_utf8(bytes).map_err(|_| "订阅不是合法 UTF-8".to_string())?;
                    subscription::parse(&text)
                })
                .inspect(|sub| {
                    if let Some(dir) = docs.as_deref().map(subscriptions_dir) {
                        let target = dir.join(format!("custom-{}.json", fnv_hash(&job)));
                        let _ = atomic_write(&target, subscription_json(sub).as_bytes());
                    }
                });
            let mut g = CUSTOM_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
            g.running = false;
            g.done = Some((job, result));
        });
    if let Err(e) = spawned {
        let mut g = CUSTOM_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        g.running = false;
        g.pending_add = None;
        return Err(format!("起不来刷新线程：{e}"));
    }
    Ok(())
}

/// 缓存回写按原 JSON 字段顺序写出；仅当解析必需的核心键缺席时才补齐，不重排、不复制。
fn subscription_json(sub: &Subscription) -> String {
    let items: Vec<String> = sub
        .items
        .iter()
        .map(|i| {
            let has = |keys: &[&str]| i.fields.iter().any(|(k, _)| keys.contains(&k.as_str()));
            let mut parts = Vec::new();
            if !has(&["类型", "type"]) {
                parts.push(format!(
                    r#""类型":{}"#,
                    json_str(match i.typ {
                        crate::core::subscription::ItemType::Decoder => "解码器",
                        crate::core::subscription::ItemType::Plugin => "插件",
                        crate::core::subscription::ItemType::Host => "本体更新",
                    })
                ));
            }
            if !has(&["作用", "effect", "效果"]) {
                parts.push(format!(
                    r#""作用":{}"#,
                    json_str(match i.effect {
                        crate::core::subscription::Effect::InstallDecoderDll => "安装解码器",
                        crate::core::subscription::Effect::InstallPluginZip => "安装插件",
                        crate::core::subscription::Effect::ApplyHostUpdate => "应用本体更新",
                    })
                ));
            }
            if !has(&["标识", "id"]) {
                parts.push(format!(r#""标识":{}"#, json_str(&i.id)));
            }
            if !has(&["名称", "name"]) {
                parts.push(format!(r#""名称":{}"#, json_str(&i.name)));
            }
            if !has(&["版本", "version"]) {
                parts.push(format!(r#""版本":{}"#, json_str(&i.version)));
            }
            if let Some(abi) = i.abi {
                if !has(&["ABI 版本", "ABI", "abi", "接口版本"]) {
                    parts.push(format!(r#""ABI 版本":{abi}"#));
                }
            }
            if let Some(protocol) = i.protocol {
                if !has(&["协议版本", "protocol", "协议"]) {
                    parts.push(format!(r#""协议版本":{protocol}"#));
                }
            }
            if !has(&["说明", "purpose", "description", "用途", "描述"]) {
                parts.push(format!(r#""说明":{}"#, json_str(&i.purpose)));
            }
            if !has(&["下载地址", "url", "地址", "下载链接"]) {
                parts.push(format!(r#""下载地址":{}"#, json_str(&i.url)));
            }
            for (key, value) in &i.fields {
                parts.push(format!(
                    "{}:{}",
                    json_str(key),
                    subscription::value_json(value)
                ));
            }
            format!("{{{}}}", parts.join(","))
        })
        .collect();
    let mirror = sub
        .mirror
        .as_deref()
        .map(|m| format!(r#","镜像":{}"#, json_str(m)))
        .unwrap_or_default();
    format!(
        r#"{{"结构版本":2,"标识":{},"名称":{},"官方":{},"更新日期":{}{},"条目":[{}]}}"#,
        json_str(&sub.id),
        json_str(&sub.label),
        if sub.official { "true" } else { "false" },
        json_str(&sub.updated),
        mirror,
        items.join(","),
    )
}

fn json_str(s: &str) -> String {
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

fn read_subscription(path: &Path) -> Option<Subscription> {
    let text = std::fs::read_to_string(path).ok()?;
    subscription::parse(&text).ok()
}

const OFFICIAL_SUBSCRIPTION_FILES: [(&str, &str, &str); 4] = [
    (
        "official-decoders-gitee.json",
        "official-decoders-gitee",
        "RuPix 解码器(Gitee)",
    ),
    (
        "official-decoders-github.json",
        "official-decoders-github",
        "RuPix 解码器(GitHub)",
    ),
    (
        "official-plugins-gitee.json",
        "official-plugins-gitee",
        "RuPix 插件(Gitee)",
    ),
    (
        "official-plugins-github.json",
        "official-plugins-github",
        "RuPix 插件(GitHub)",
    ),
];

fn legacy_official_subscriptions(docs: &Path) -> Vec<Subscription> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(docs.join("decoders.json")) {
        if let Ok(subs) = crate::core::download::normalize_legacy_decoders(&text) {
            out.extend(subs);
        }
    }
    if let Ok(text) = std::fs::read_to_string(docs.join("plugins.json")) {
        if let Ok(subs) = crate::core::download::normalize_legacy_plugins(&text) {
            out.extend(subs);
        }
    }
    out
}

/// 只读本地缓存构造当前订阅集合：官方四份（解码器 / 插件按镜像拆分的 v2 文件，或旧两清单归一）+ 自定义订阅。
/// 完全不联网；自定义 http(s) 只取上次刷新落下的缓存，`local:<hash>` 读导入的文件。
pub fn load_local_subscriptions(cfg: &Config, docs: Option<&Path>) -> Vec<Subscription> {
    let mut out = Vec::new();
    if let Some(docs) = docs {
        let dir = subscriptions_dir(docs);
        let mut official = Vec::new();
        for &(name, id, label) in &OFFICIAL_SUBSCRIPTION_FILES {
            if let Some(mut sub) = read_subscription(&dir.join(name)) {
                sub.id = id.into();
                if sub.label.trim().is_empty() {
                    sub.label = label.into();
                }
                sub.official = true;
                official.push(sub);
            }
        }
        if official.len() == OFFICIAL_SUBSCRIPTION_FILES.len() {
            out.extend(official);
        } else {
            out.extend(legacy_official_subscriptions(docs));
        }
    }
    let memory = CUSTOM_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    for source in SubscriptionStore::custom_sources(cfg)
        .into_iter()
        .filter(|s| s.enabled)
    {
        let url = source.url.as_str();
        let sub = if let Some(rest) = url.strip_prefix("local:") {
            docs.and_then(|d| {
                read_subscription(&d.join("subscriptions").join(format!("local-{rest}.json")))
            })
        } else {
            let hash = fnv_hash(url);
            docs.and_then(|d| {
                read_subscription(&d.join("subscriptions").join(format!("custom-{hash}.json")))
            })
            .or_else(|| {
                memory
                    .values()
                    .find(|s| s.id == format!("custom-{hash}"))
                    .cloned()
            })
        };
        if let Some(mut sub) = sub {
            sub.official = false;
            sub.id = source.id.clone();
            if sub.label.trim().is_empty() {
                sub.label = source.url.clone();
            }
            out.push(sub);
        }
    }
    out
}

/// 从 `<exe>/docs` 下的 DLL 文件名提取 `<id>_<version>`。
/// Windows 文件名大小写不敏感，`.DLL` 也得认；只剥最后一个扩展名，不像
/// `trim_end_matches` 那样反复剥掉名字里所有的 `.dll` 片段。
pub fn installed_decoder_id(name: &str) -> Option<String> {
    if name.len() <= 4 || !name.to_ascii_lowercase().ends_with(".dll") {
        return None;
    }
    Some(name[..name.len() - 4].to_string())
}

/// 由本地文件计算当前安装集合，仅用于标灰 / 显示「升级」。
pub fn installed_set(config: &Config) -> InstalledSet {
    let mut decoders = Vec::new();
    if let Some(dir) = crate::decoders::catalog::dir() {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(id) = installed_decoder_id(&name) {
                    decoders.push(id);
                }
            }
        }
    }
    InstalledSet {
        decoders,
        plugins: crate::extensions::discover_configured(config)
            .iter()
            .map(|e| format!("{}_{}", e.manifest.id, e.manifest.version))
            .collect(),
        host_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// 进「下载」页：只读本地缓存并重算目录，零网络。
pub fn enter_downloads(dl: DownloadSignals, config: &Config) {
    let subs = load_local_subscriptions(config, crate::core::paths::docs_dir().as_deref());
    // 官方与自定义来源名称都取成功解析的订阅 JSON `名称/label`，不另写死。
    let mut sources: Vec<SubscriptionSource> = subs
        .iter()
        .filter(|s| s.official)
        .map(|s| SubscriptionSource {
            id: s.id.clone(),
            label: s.label.clone(),
            official: true,
            mirror: s.mirror.clone(),
            enabled: true,
            url: String::new(),
        })
        .collect();
    if sources.is_empty() {
        sources = SubscriptionStore::official_sources();
    }
    let mut custom = SubscriptionStore::custom_sources(config);
    // 自定义订阅显示名来自成功解析的 JSON `label`；首次/解析失败才退回链接本身。
    for source in &mut custom {
        if let Some(sub) = subs.iter().find(|s| !s.official && s.id == source.id) {
            if !sub.label.trim().is_empty() {
                source.label = sub.label.clone();
            }
        }
    }
    let previous_id = dl.source_id();
    sources.extend(custom.iter().cloned());
    let idx = sources
        .iter()
        .position(|s| s.id == previous_id)
        .or_else(|| {
            sources
                .iter()
                .position(|s| s.id == "official-decoders-gitee")
        })
        .unwrap_or(0);
    dl.sources.set(sources);
    dl.custom_sources.set(custom);
    dl.source.set(idx);
    let installed = installed_set(config);
    dl.set_subscriptions(&subs, &installed);
    // 进页只读本地缓存：把当前来源标记为「已呈现」，否则 250 ms 轮询会把首次选中
    // 误判成一次来源切换，自动联网刷新（与页头「进页只读本地缓存」承诺相悖）。
    // 用户随后在下拉里换来源时 `dl.source` 改变而这里不动，仍会触发该来源刷新。
    dl.last_refreshed.set(dl.source_id());
}

/// 按当前选中的来源刷新该来源的可下载内容：用户切换来源即一次显式触发。
fn refresh_selected_source(
    dl: DownloadSignals,
    config: &Config,
    source_id: &str,
) -> Result<(), String> {
    if let (Some(category), Some(mirror)) = (official_category(source_id), source_mirror(source_id))
    {
        let src = match mirror {
            "gitee" => crate::core::config::SourceId::Gitee,
            _ => crate::core::config::SourceId::Github,
        };
        let mut cfg = config.clone();
        cfg.download_source = src;
        let result = match category {
            "decoders" => crate::decoders::remote::start_refresh_for(&cfg)
                .map_err(|e| e.ui_text().to_string()),
            "plugins" => crate::extensions::remote::start_refresh_for(&cfg)
                .map_err(|e| e.ui_text().to_string()),
            _ => Err("未知官方订阅类别".into()),
        };
        result.map(|()| {
            dl.last_refreshed.set(source_id.to_string());
            dl.set_notice("更新中…")
        })
    } else {
        let source = SubscriptionStore::custom_sources(config)
            .into_iter()
            .find(|s| s.id == source_id)
            .ok_or_else(|| "当前来源已不存在".to_string())?;
        if source.url.starts_with("local:") {
            enter_downloads(dl, config);
            dl.set_notice("已读取本地订阅");
            Ok(())
        } else {
            start_refresh_custom(&source.url, crate::core::paths::docs_dir())?;
            dl.last_refreshed.set(source_id.to_string());
            dl.set_notice("更新中…");
            Ok(())
        }
    }
}

/// 设置窗 250 ms 轮询：切换来源后刷新该来源；并取走显式刷新的自定义订阅结果。
pub fn poll_download(dl: DownloadSignals, config: &Rc<RefCell<Config>>) -> bool {
    let mut changed = false;
    let source_id = dl.source_id();
    if dl.last_refreshed.get() != source_id {
        dl.last_refreshed.set(source_id.clone());
        if let Err(e) = refresh_selected_source(dl, &config.borrow(), &source_id) {
            log::warn!("切换来源刷新失败（{source_id}）：{e}");
            dl.set_notice("更新失败");
            push_notice("更新失败".to_string(), true);
        }
        changed = true;
    }
    let (done, pending_add) = {
        let mut g = CUSTOM_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        let done = g.done.take();
        let pending_add = if done.is_some() {
            g.pending_add.take()
        } else {
            None
        };
        (done, pending_add)
    };
    let Some((url, result)) = done else {
        return changed;
    };
    DownloadSignals::commit_custom_refresh_result(
        &mut config.borrow_mut(),
        pending_add,
        &url,
        &result,
    );
    match result {
        Ok(mut sub) => {
            sub.id = format!("custom-{}", fnv_hash(&url));
            let mut g = CUSTOM_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            g.insert(sub.id.clone(), sub);
            drop(g);
            enter_downloads(dl, &config.borrow());
        }
        Err(e) => {
            log::warn!("自定义订阅刷新失败：{e}");
            dl.set_notice("更新失败");
            push_notice("更新失败".to_string(), true);
        }
    }
    true
}

/// 「替换宿主本体」第一下：只进入二步显式确认，不下载、不覆盖。
pub fn host_confirm(item: &DownloadItem, endpoint_index: usize) {
    download_signals()
        .host_confirm
        .set(Some((item.version.clone(), endpoint_index)));
}

/// 按 `(kind, id, version)` 精确匹配条目；同 id 多版本时绝不回退到其它版本。
fn find_item(
    items: &[DownloadItem],
    kind: DownloadKind,
    id: &str,
    version: &str,
) -> Option<DownloadItem> {
    items
        .iter()
        .find(|i| i.kind == kind && i.id == id && i.version == version)
        .cloned()
}

/// 三种下载动作的唯一分发口；解码器与插件走既有后台安装链路，本体走 `core::update::Request`。
pub fn dispatch_download(cmd: DownloadCommand, dl: DownloadSignals) -> Result<(), String> {
    let items = dl.items.get();
    match cmd {
        DownloadCommand::InstallDecoder(id, version, endpoint) => {
            let item =
                find_item(&items, DownloadKind::Decoder, &id, &version).unwrap_or(DownloadItem {
                    kind: DownloadKind::Decoder,
                    id: id.clone(),
                    name: id.clone(),
                    version: version.clone(),
                    purpose: String::new(),
                    fields: Vec::new(),
                    endpoints: vec![fallback_endpoint(&endpoint)],
                    official: false,
                    source: String::new(),
                    installed: false,
                });
            let r = crate::decoders::install::start_from_download(&item, &endpoint);
            if let Err(e) = &r {
                log::warn!("解码器下载未能开始（{}）：{e}", item.id);
                push_notice("下载失败".to_string(), true);
            }
            r
        }
        DownloadCommand::InstallPlugin(id, version, endpoint) => {
            let item =
                find_item(&items, DownloadKind::Plugin, &id, &version).unwrap_or(DownloadItem {
                    kind: DownloadKind::Plugin,
                    id: id.clone(),
                    name: id.clone(),
                    version: version.clone(),
                    purpose: String::new(),
                    fields: Vec::new(),
                    endpoints: vec![fallback_endpoint(&endpoint)],
                    official: false,
                    source: String::new(),
                    installed: false,
                });
            let r = crate::extensions::install::start_from_download(&item, &endpoint);
            if let Err(e) = &r {
                log::warn!("插件下载未能开始（{}）：{e}", item.id);
                push_notice("下载失败".to_string(), true);
            }
            r
        }
        DownloadCommand::ApplyHostUpdate(endpoint) => {
            let item = items
                .iter()
                .find(|i| i.kind == DownloadKind::Host && i.id == "rupix")
                .cloned()
                .unwrap_or(DownloadItem {
                    kind: DownloadKind::Host,
                    id: "rupix".into(),
                    name: "RuPix 本体更新".into(),
                    version: String::new(),
                    purpose: crate::core::download::HOST_PURPOSE.into(),
                    fields: Vec::new(),
                    endpoints: vec![fallback_endpoint(&endpoint)],
                    official: true,
                    source: "RuPix 更新".into(),
                    installed: false,
                });
            let fallback = item
                .endpoints
                .iter()
                .find(|e| e.url != endpoint)
                .map(|e| e.url.clone())
                .unwrap_or_default();
            let plan = crate::core::update::Plan {
                version: item.version.clone(),
                notes: item.purpose.clone(),
                urls: [endpoint, fallback],
            };
            let r = crate::core::update::request(crate::core::update::Request::Download(plan));
            if let Err(e) = &r {
                log::warn!("本体更新投递失败：{e}");
                push_notice("下载失败".to_string(), true);
            }
            r
        }
    }
}

/// 「下载」页：两张卡——订阅源管理 + 统一资源目录。
pub fn download_page(config: &Rc<RefCell<Config>>, h: &Handles) -> Element {
    let dl = download_signals();
    Element::scroll()
        .fill()
        .padding_xy(16, PAGE_TOP_MARGIN)
        .child(
            Element::col()
                .fill()
                .spacing(GAP)
                .child(section_card(
                    "订阅源",
                    h.card(Card::DownloadSubscriptions),
                    subscriptions_body(config, dl),
                ))
                .child(section_card(
                    "下载列表",
                    h.card(Card::DownloadCatalog),
                    catalog_body(config, dl),
                )),
        )
}

fn subscriptions_body(config: &Rc<RefCell<Config>>, dl: DownloadSignals) -> Element {
    let official_rows = Element::host_signal(
        dl.sources.map(|v| vec![v.clone()]),
        move |sources: Vec<SubscriptionSource>| {
            let mut col = Element::col().fill().spacing(0);
            for s in sources.iter().filter(|s| s.official) {
                col = col.child(
                    Element::row()
                        .fill()
                        .height(ROW_H)
                        .cross(Align::Center)
                        .spacing(8)
                        .padding_xy(16, 0)
                        .child(
                            Element::label(s.label.clone())
                                .font_size(SIZE_BODY)
                                .fg(to_color(TEXT))
                                .weight(1.0),
                        )
                        .child(
                            Element::label("锁定")
                                .font_size(SIZE_BODY)
                                .fg(to_color(TEXT_SECONDARY)),
                        ),
                );
            }
            col
        },
    );
    let custom_rows = Element::host_signal(dl.custom_sources, {
        let config = config.clone();
        move |s: SubscriptionSource| custom_subscription_row(&config, dl, s)
    });

    let add_row = Element::row()
        .fill()
        .height(ROW_H)
        .cross(Align::Center)
        .spacing(8)
        .padding_xy(16, 0)
        .child(
            Element::col().weight(1.0).child(
                Element::text_input(dl.sub_url, "URL 或本地 JSON 路径")
                    .height(CONTROL_H)
                    .width_match(),
            ),
        )
        .child(btn("订阅").on_click({
            let config = config.clone();
            move |ctx: &mut EventCtx| {
                let input = dl.sub_url.get();
                let trimmed = input.trim();
                if trimmed.is_empty() {
                    push_notice("请输入订阅链接或本地 JSON 路径".to_string(), true);
                    ctx.mark_dirty();
                    return;
                }
                match subscription_input_kind(trimmed) {
                    SubscriptionInputKind::Url => {
                        match start_add_online_subscription(trimmed, crate::core::paths::docs_dir())
                        {
                            Ok(()) => {
                                dl.sub_url.set(String::new());
                                dl.set_notice("更新中…");
                            }
                            Err(e) => {
                                log::warn!("添加在线订阅失败：{e}");
                                push_notice("添加失败".to_string(), true);
                            }
                        }
                    }
                    SubscriptionInputKind::LocalId => {
                        let r = {
                            let mut c = config.borrow_mut();
                            add_custom_subscription(&mut c, trimmed)
                        };
                        match r {
                            Ok(()) => {
                                dl.sub_url.set(String::new());
                                dl.set_notice("已加入本地订阅".to_string());
                            }
                            Err(e) => {
                                log::warn!("添加本地订阅标识失败：{e}");
                                push_notice("添加失败".to_string(), true);
                            }
                        }
                    }
                    SubscriptionInputKind::LocalPath => {
                        let docs = crate::core::paths::docs_dir();
                        let r = {
                            let mut c = config.borrow_mut();
                            docs.as_deref()
                                .ok_or_else(|| "拿不到便携目录".to_string())
                                .and_then(|d| import_local_json(trimmed, &mut c, d))
                        };
                        match r {
                            Ok(_) => {
                                dl.sub_url.set(String::new());
                                dl.enter(&config.borrow());
                            }
                            Err(e) => {
                                log::warn!("导入本地订阅失败：{e}");
                                push_notice("导入失败".to_string(), true);
                            }
                        }
                    }
                }
                ctx.mark_dirty();
            }
        }));

    Element::col()
        .fill()
        .child(official_rows)
        .child(divider())
        .child(custom_rows)
        .child(add_row)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubscriptionInputKind {
    Url,
    /// 已导入本地订阅的 `local:<hex>` 标识（代码支持，输入框也应可达）。
    LocalId,
    LocalPath,
}

/// 同一个「订阅」入口自动分流：http(s) 走联网抓取，`local:<hex>` 走标识登记，其余按本地 JSON 路径读取。
fn subscription_input_kind(input: &str) -> SubscriptionInputKind {
    let input = input.trim();
    if input.starts_with("http://") || input.starts_with("https://") {
        SubscriptionInputKind::Url
    } else if input
        .strip_prefix("local:")
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit()))
    {
        SubscriptionInputKind::LocalId
    } else {
        SubscriptionInputKind::LocalPath
    }
}

fn custom_subscription_row(
    config: &Rc<RefCell<Config>>,
    dl: DownloadSignals,
    s: SubscriptionSource,
) -> Element {
    let id = s.id.clone();
    Element::row()
        .fill()
        .height(ROW_H)
        .cross(Align::Center)
        .spacing(8)
        .padding_xy(16, 0)
        .child(
            Element::label(s.label.clone())
                .font_size(SIZE_BODY)
                .fg(to_color(TEXT))
                .weight(1.0)
                .max_lines(1)
                .truncate(Truncate::End),
        )
        .child(btn_danger("删除").on_click({
            let config = config.clone();
            move |ctx: &mut EventCtx| {
                let removed = remove_subscription(&mut config.borrow_mut(), &id);
                if let Err(e) = removed {
                    log::warn!("删除订阅失败：{e}");
                } else {
                    dl.enter(&config.borrow());
                }
                ctx.mark_dirty();
            }
        }))
}

fn catalog_body(config: &Rc<RefCell<Config>>, dl: DownloadSignals) -> Element {
    let config_for_refresh = config.clone();
    let tool_row = Element::host_signal(
        dl.sources.map(|v| vec![v.clone()]),
        move |sources: Vec<SubscriptionSource>| {
            let labels: Vec<String> = sources.iter().map(|s| s.label.clone()).collect();
            Element::row()
                .fill()
                .height(ROW_H)
                .cross(Align::Center)
                .spacing(8)
                .padding_xy(16, 0)
                .child(
                    Element::label("来源")
                        .font_size(SIZE_BODY)
                        .fg(to_color(TEXT_SECONDARY)),
                )
                .child(Element::dropdown(labels, dl.source).weight(1.0))
                .child(
                    Element::col().weight(1.0).child(
                        Element::text_input(dl.search, "搜索...")
                            .leading_icon('\u{E71E}')
                            .height(CONTROL_H)
                            .width_match(),
                    ),
                )
                .child(btn("刷新").on_click({
                    let config = config_for_refresh.clone();
                    move |ctx: &mut EventCtx| {
                        let id = dl.source_id();
                        if let Err(e) = refresh_selected_source(dl, &config.borrow(), &id) {
                            log::warn!("刷新来源失败（{id}）：{e}");
                            dl.set_notice("更新失败");
                            push_notice("更新失败".to_string(), true);
                        }
                        ctx.mark_dirty();
                    }
                }))
        },
    );

    let confirm = dl.host_confirm.get().and_then(|(version, _)| {
        let host = dl
            .items
            .get()
            .into_iter()
            .find(|i| i.kind == DownloadKind::Host && i.version == version)?;
        let ep = endpoint_for_source(&host, &dl.source_id())?.url;
        Some((version, ep))
    });
    let confirm_bar = confirm.map(|(version, ep)| {
        Element::row()
            .fill()
            .height(ROW_H)
            .cross(Align::Center)
            .spacing(8)
            .padding_xy(16, 0)
            .child(
                Element::label(format!("确认替换宿主本体？v{version}"))
                    .font_size(SIZE_BODY)
                    .fg(to_color(TEXT)),
            )
            .child(Element::flex_spacer())
            .child(btn_action("确认替换", ActionTone::Warning).on_click({
                move |ctx: &mut EventCtx| {
                    dl.host_confirm.set(None);
                    if let Err(e) =
                        dispatch_download(DownloadCommand::ApplyHostUpdate(ep.clone()), dl)
                    {
                        log::warn!("本体更新确认失败：{e}");
                    }
                    ctx.mark_dirty();
                }
            }))
            .child(btn("取消").on_click({
                move |ctx: &mut EventCtx| {
                    dl.host_confirm.set(None);
                    ctx.mark_dirty();
                }
            }))
    });

    let status_row = Element::row()
        .fill()
        .height(24)
        .cross(Align::Center)
        .padding_xy(16, 0)
        .child(
            Element::label_signal(dl.status)
                .font_size(SIZE_BODY)
                .fg(to_color(TEXT_ACCENT))
                .weight(1.0)
                .max_lines(1)
                .truncate(Truncate::End),
        );

    let mut body = Element::col()
        .fill()
        .spacing(0)
        .child(tool_row)
        .child(status_row);
    body = body.child(Element::leaf().height(GAP));
    if let Some(bar) = confirm_bar {
        body = body.child(bar).child(Element::leaf().height(GAP));
    }
    body.child(Element::host_signal(dl.view, {
        let config = config.clone();
        move |item: DownloadItem| catalog_row(&config, dl, item)
    }))
}

fn catalog_row(config: &Rc<RefCell<Config>>, dl: DownloadSignals, item: DownloadItem) -> Element {
    let tone = if item.kind == DownloadKind::Host {
        ActionTone::Warning
    } else if item.installed {
        ActionTone::Idle
    } else {
        ActionTone::Primary
    };
    let action_label = if item.kind == DownloadKind::Host {
        "替换"
    } else if item.installed {
        "已安装"
    } else {
        "下载"
    };
    // 冻结本行完整身份（含版本与当前来源收敛后的端点），点击时不再回读 dl.items 按 id 猜版本。
    let frozen = item.clone();
    let info = item.clone();
    Element::row()
        .fill()
        .height(ROW_H)
        .cross(Align::Center)
        .spacing(8)
        .padding_xy(16, 0)
        .child(
            Element::label(item.name.clone())
                .font_size(SIZE_BODY)
                .fg(to_color(TEXT))
                .weight(1.0)
                .max_lines(1)
                .truncate(Truncate::End),
        )
        .child(version_cell(&item.version))
        .child(btn("!").on_click(move |ctx: &mut EventCtx| {
            open_download_info(ctx, &info);
        }))
        .child(action_slot(btn_action(action_label, tone).on_click({
            let _config = config;
            move |ctx: &mut EventCtx| {
                let source_id = dl.source_id();
                if frozen.kind == DownloadKind::Host {
                    // 本体更新永远先二步显式确认，确认后才 dispatch ApplyHostUpdate。
                    host_confirm(&frozen, 0);
                } else if let Some(cmd) = row_download_command(&frozen, &source_id) {
                    if let Err(e) = dispatch_download(cmd, dl) {
                        log::warn!("下载动作失败：{e}");
                    }
                }
                ctx.mark_dirty();
            }
        })))
}

/// 信息窗字段：严格按订阅 JSON 的字段顺序逐行呈现，宿主不排序、不换算、不补字段。
fn download_info_fields(item: &DownloadItem) -> Vec<(String, String)> {
    if !item.fields.is_empty() {
        return item
            .fields
            .iter()
            .map(|(key, value)| (key.clone(), subscription::display_value(value)))
            .collect();
    }
    vec![
        ("名称".into(), item.name.clone()),
        ("版本".into(), item.version.clone()),
        ("标识".into(), item.id.clone()),
        ("说明".into(), item.purpose.clone()),
    ]
}

/// 可下载条目的详情窗：沿用旧「可下载」卡的「!」习惯，原样呈现订阅 JSON 的通用信息字段。
/// 下载地址由顶部来源决定，属机器字段，不进信息窗。
fn open_download_info(ctx: &mut EventCtx, item: &DownloadItem) {
    let detail_rows = download_info_fields(item);
    let key = download_info_key(item);
    let content = move || {
        let mut col = Element::col().fill().spacing(0);
        for (label, value) in &detail_rows {
            col = col.child(info_row(label.clone(), value.clone()));
        }
        Element::scroll()
            .fill()
            .padding_xy(16, PAGE_TOP_MARGIN)
            .child(col)
    };
    ctx.open_window(
        Window::new("下载项信息", 520, 360)
            .bg(to_color(BG))
            .fit_content(260, 1100)
            .resizable(true)
            .centered(true)
            .owned(true)
            .single(&key)
            .content(content),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::subscription::{Effect, ItemType, SubscriptionItem};

    #[test]
    fn subscription_json_roundtrips_labels_and_metadata_for_cache_reload() {
        let decoder = SubscriptionItem {
            typ: ItemType::Decoder,
            effect: Effect::InstallDecoderDll,
            id: "online-dec".into(),
            name: "在线解码器".into(),
            version: "1.0.0".into(),
            purpose: "缓存回读".into(),
            url: "https://community.example/online-dec.zip".into(),
            abi: Some(6),
            protocol: None,
            fields: vec![
                (
                    "formats".into(),
                    crate::core::json::Value::Str("png;webp".into()),
                ),
                (
                    "custom_note".into(),
                    crate::core::json::Value::Str("自定义字段".into()),
                ),
            ],
        };
        let plugin = SubscriptionItem {
            typ: ItemType::Plugin,
            effect: Effect::InstallPluginZip,
            id: "online-plugin".into(),
            name: "在线插件".into(),
            version: "0.2.0".into(),
            purpose: String::new(),
            url: "https://community.example/online-plugin.zip".into(),
            abi: None,
            protocol: Some(2),
            fields: vec![(
                "capabilities".into(),
                crate::core::json::Value::Arr(vec![crate::core::json::Value::Str(
                    "image.read".into(),
                )]),
            )],
        };
        let sub = Subscription {
            id: "online-sub".into(),
            label: "在线订阅".into(),
            official: false,
            mirror: None,
            updated: "2026-12-22".into(),
            items: vec![decoder, plugin],
        };
        let cached = subscription_json(&sub);
        let parsed = subscription::parse(&cached).expect("缓存 JSON 必须能被回读");
        assert_eq!(parsed.label, "在线订阅");
        assert_eq!(parsed.items.len(), 2);
        assert_eq!(parsed.items[0].abi, Some(6));
        assert_eq!(parsed.items[1].protocol, Some(2));
        assert_eq!(
            parsed.items[0]
                .fields
                .iter()
                .find(|(k, _)| k == "formats")
                .map(|(_, v)| subscription::display_value(v)),
            Some("png;webp".into())
        );
        assert_eq!(
            parsed.items[1]
                .fields
                .iter()
                .find(|(k, _)| k == "capabilities")
                .map(|(_, v)| subscription::display_value(v)),
            Some("image.read".into())
        );
    }

    #[test]
    fn plugin_info_rows_show_chinese_core_fields_without_download_address() {
        let legacy = r#"[
          {
            "id": "analyze", "name": "图片分析", "version": "0.1.1", "protocol": 2,
            "min_host": "0.4.0", "kind": "command",
            "description": "色阶分析", "capabilities": ["image.read", "ui.panel"],
            "released": "2026-12-16", "author": "RuPix", "license": "MIT",
            "file": "analyze_0.1.1.zip", "size": 207916,
            "gitee": "https://gitee.com/qiuzongman/RuPix-Plugins/releases/download/analyze_0.1.1/analyze_0.1.1.zip",
            "github": "https://github.com/zongmanqiu/RuPix-Plugins/releases/download/analyze_0.1.1/analyze_0.1.1.zip"
          }
        ]"#;
        let subs = crate::core::download::normalize_legacy_plugins(legacy).expect("legacy plugin");
        let items = crate::core::download::from_subscriptions(&subs, &InstalledSet::default());
        let view = filter_download_items(&items, "official-plugins-gitee", "");
        let rows = download_info_fields(&view[0]);
        let get = |key: &str| -> Option<String> {
            rows.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };
        assert_eq!(rows[0].0, "名称", "名称必须是信息窗第一行");
        assert_eq!(get("类型"), None);
        assert_eq!(get("作用"), None, "不插入 JSON 里没有的作用字段");
        assert_eq!(get("来源"), None, "来源由顶部切换器表达，信息窗不重复");
        assert_eq!(get("大小"), Some("0.20 MB".into()));
        let index_of =
            |key: &str| -> usize { rows.iter().position(|(k, _)| k == key).expect("字段存在") };
        assert!(
            index_of("作者") < index_of("说明") && index_of("许可证") < index_of("能力"),
            "作者与许可证应排在详细说明/能力列表前面：{rows:?}"
        );
        assert_eq!(get("需要宿主"), Some("0.4.0".into()));
        assert_eq!(get("发行时间"), Some("2026-12-16".into()));
        assert_eq!(get("类别"), Some("command".into()));
        assert_eq!(get("能力"), Some("image.read, ui.panel".into()));
        assert_eq!(get("文件"), Some("analyze_0.1.1.zip".into()));
        assert_eq!(get("说明"), Some("色阶分析".into()));
        assert!(
            index_of("协议版本") < index_of("作者")
                && index_of("需要宿主") < index_of("作者")
                && index_of("作者") < index_of("说明")
                && index_of("许可证") < index_of("能力")
                && index_of("说明") < index_of("大小"),
            "字段顺序应与已安装插件信息窗一致：{rows:?}"
        );
        assert_eq!(
            get("下载地址"),
            None,
            "下载地址属机器字段，由顶部来源决定，不进信息窗"
        );
        assert!(view[0].endpoints[0].url.contains("gitee.com"));
        assert_eq!(get("gitee"), None);
        assert_eq!(get("github"), None);
        for old in ["min_host", "kind", "capabilities", "file"] {
            assert_eq!(get(old), None, "核心旧键应翻成中文：{old}");
        }
    }

    #[test]
    fn decoder_info_order_matches_installed_decoder_info() {
        let legacy = r#"[
          {
            "id": "common", "name": "Common Raster Set", "version": "0.2.8", "abi": 6,
            "size": 2323968, "released": "2026-11-25", "desc": "常见位图合集",
            "formats": "jpg;png", "author": "RuPix", "license": "AGPL-3.0",
            "gitee": "https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip",
            "github": "https://github.com/zongmanqiu/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip"
          }
        ]"#;
        let subs =
            crate::core::download::normalize_legacy_decoders(legacy).expect("legacy decoder");
        let items = crate::core::download::from_subscriptions(&subs, &InstalledSet::default());
        let view = filter_download_items(&items, "official-decoders-gitee", "");
        let rows = download_info_fields(&view[0]);
        let keys: Vec<_> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "名称",
                "标识",
                "版本",
                "ABI 版本",
                "作者",
                "许可证",
                "发行时间",
                "说明",
                "支持格式",
                "大小",
            ],
            "下载项信息窗应与已安装解码器信息窗字段序一致：{keys:?}"
        );
        assert_eq!(rows[3].1, "6");
        assert_eq!(rows[9].1, "2.22 MB");
    }

    #[test]
    fn download_info_fields_follows_json_order_without_sorting() {
        let item = DownloadItem {
            kind: DownloadKind::Decoder,
            id: "raw".into(),
            name: "乱序 JSON".into(),
            version: "1.0".into(),
            purpose: String::new(),
            fields: vec![
                (
                    "大小".into(),
                    crate::core::json::Value::Str("随便写".into()),
                ),
                ("作者".into(), crate::core::json::Value::Str("某人".into())),
                (
                    "名称".into(),
                    crate::core::json::Value::Str("乱序 JSON".into()),
                ),
                ("自定义".into(), crate::core::json::Value::Num(7.0)),
            ],
            endpoints: Vec::new(),
            official: false,
            source: String::new(),
            installed: false,
        };
        let rows = download_info_fields(&item);
        assert_eq!(
            rows,
            vec![
                ("大小".into(), "随便写".into()),
                ("作者".into(), "某人".into()),
                ("名称".into(), "乱序 JSON".into()),
                ("自定义".into(), "7".into()),
            ],
            "宿主只照 JSON 顺序呈现，不做任何排序"
        );
    }

    #[test]
    fn info_window_displays_json_values_verbatim_including_size() {
        let item = DownloadItem {
            kind: DownloadKind::Decoder,
            id: "raw".into(),
            name: "原样展示".into(),
            version: "1.0".into(),
            purpose: String::new(),
            fields: vec![
                (
                    "名称".into(),
                    crate::core::json::Value::Str("原样展示".into()),
                ),
                (
                    "大小".into(),
                    crate::core::json::Value::Str("随便写的大小".into()),
                ),
                (
                    "作者".into(),
                    crate::core::json::Value::Str("自定义".into()),
                ),
            ],
            endpoints: Vec::new(),
            official: false,
            source: String::new(),
            installed: false,
        };
        let rows = download_info_fields(&item);
        assert_eq!(rows[0], ("名称".into(), "原样展示".into()));
        assert_eq!(
            rows.iter()
                .find(|(k, _)| k == "大小")
                .map(|(_, v)| v.clone()),
            Some("随便写的大小".into()),
            "JSON 里写什么就显示什么，界面不改值"
        );
    }

    #[test]
    fn subscription_json_roundtrips_chinese_keys_without_duplicate_addresses() {
        let zh = r#"{
          "schema": 2, "id": "zh-sub", "label": "中文订阅",
          "updated": "2026-12-23",
          "items": [{
            "类型": "decoder", "作用": "安装解码器", "标识": "png-zh",
            "名称": "中文解码器", "版本": "1.0.0", "ABI": 6,
            "说明": "中文说明", "支持格式": "png;apng",
            "下载地址": "https://community.example/png.zip",
            "自定义备注": "保留"
          }]
        }"#;
        let sub = subscription::parse(zh).expect("中文键订阅");
        let cached = subscription_json(&sub);
        let parsed = subscription::parse(&cached).expect("缓存可回读");
        assert_eq!(parsed.label, "中文订阅");
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].url, "https://community.example/png.zip");
        let keys: Vec<_> = parsed.items[0]
            .fields
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(keys.iter().filter(|k| **k == "名称").count(), 1);
        assert_eq!(keys.iter().filter(|k| **k == "下载地址").count(), 0);
        assert!(!keys.contains(&"下载地址"));
        assert!(!keys.contains(&"name"));
        assert!(!keys.contains(&"url"));
        assert!(keys.contains(&"自定义备注"));
        assert!(keys.contains(&"支持格式"));
    }

    #[test]
    fn subscription_input_kind_routes_url_and_local_path() {
        assert_eq!(
            subscription_input_kind("https://community.example/sub.json"),
            SubscriptionInputKind::Url
        );
        assert_eq!(
            subscription_input_kind("  http://127.0.0.1/sub.json  "),
            SubscriptionInputKind::Url
        );
        assert_eq!(
            subscription_input_kind(r"C:\subscriptions\local.json"),
            SubscriptionInputKind::LocalPath
        );
        assert_eq!(
            subscription_input_kind("./docs/subscription.json"),
            SubscriptionInputKind::LocalPath
        );
        assert_eq!(
            subscription_input_kind("local:3f638aee2ffb3a4a"),
            SubscriptionInputKind::LocalId
        );
    }

    #[test]
    fn download_info_fields_present_all_json_fields_verbatim() {
        let item = DownloadItem {
            kind: DownloadKind::Decoder,
            id: "common".into(),
            name: "Common Raster Set".into(),
            version: "0.2.8".into(),
            purpose: "desc".into(),
            fields: vec![
                (
                    "formats".into(),
                    crate::core::json::Value::Str("jpg;png;webp".into()),
                ),
                (
                    "author".into(),
                    crate::core::json::Value::Str("RuPix".into()),
                ),
                (
                    "x_user_field".into(),
                    crate::core::json::Value::Arr(vec![crate::core::json::Value::Str(
                        "自定义".into(),
                    )]),
                ),
            ],
            endpoints: Vec::new(),
            official: true,
            source: "RuPix 解码器".into(),
            installed: false,
        };
        let rows = download_info_fields(&item);
        assert_eq!(
            rows,
            vec![
                ("formats".into(), "jpg;png;webp".into()),
                ("author".into(), "RuPix".into()),
                ("x_user_field".into(), "自定义".into()),
            ]
        );
    }

    #[test]
    fn atomic_write_replaces_target_and_leaves_no_part_file() {
        let dir = crate::core::paths::test_scratch_root()
            .join(format!("atomic-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("custom-abc.json");
        atomic_write(&target, b"old").expect("首写");
        atomic_write(&target, b"new").expect("覆盖写");
        assert_eq!(
            std::fs::read_to_string(&target).ok().as_deref(),
            Some("new")
        );
        assert!(
            !target.with_extension("json.part").exists(),
            "rename 后不得残留 .part 临时文件"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
