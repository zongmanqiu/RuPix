//! 插件清单的远程镜像与本地缓存。
//!
//! 与解码器 `decoders::remote` 同形：随包 `<exe>/docs/plugins.json` 优先、零网络；
//! 点「刷新」才后台拉取当前来源的 `plugins.json`，解析成功后才原子覆盖本地文件。
//! 失败保留旧清单，状态行只说人话。
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::core::config::{Config, SourceId};
use crate::core::download::SubscriptionSource;

use super::{merge_catalogs, parse_catalog, AvailablePlugin, Extension};

const MAX_BYTES: usize = 1 << 20;

/// 订阅源管理状态：官方 Gitee / GitHub 两镜锁定，自定义列表由 `rupix.ini` 驱动。
pub struct SubscriptionStore;

impl SubscriptionStore {
    /// 固定四份官方镜像（解码器×2、插件×2），不可删除、不可禁用。
    ///
    /// URL 取内置镜像地址；实际拉取哪份清单由 `decoder_index_*` /
    /// `plugin_index_*` 等可配置地址决定，这里只给订阅管理卡展示稳定的官方身份。
    pub fn official_sources() -> Vec<SubscriptionSource> {
        let make = |category: &str, family: &str, mirror: SourceId, url: &'static str| {
            SubscriptionSource {
                id: format!("official-{category}-{}", mirror.id()),
                label: format!("{family}({})", mirror.label()),
                official: true,
                mirror: Some(mirror.id().into()),
                enabled: true,
                url: url.into(),
            }
        };
        vec![
            make(
                "decoders",
                "RuPix 解码器",
                SourceId::Gitee,
                SourceId::Gitee.index_url(),
            ),
            make(
                "decoders",
                "RuPix 解码器",
                SourceId::Github,
                SourceId::Github.index_url(),
            ),
            make(
                "plugins",
                "RuPix 插件",
                SourceId::Gitee,
                SourceId::Gitee.plugin_index_url(),
            ),
            make(
                "plugins",
                "RuPix 插件",
                SourceId::Github,
                SourceId::Github.plugin_index_url(),
            ),
        ]
    }

    /// 当前配置里的自定义订阅源，保留顺序；禁用 id 只让 `enabled=false`，不移除条目。
    ///
    /// 只认 `subscription_custom` 为真源：老 ini 的 `plugin_index_custom` 在
    /// [`Config::load_from`] 一次性迁移并写回新键；这样用户删空自定义源后不会被
    /// 盘上残留的旧键带回（旧键的读取兼容见 [`legacy_custom_index_urls`]）。
    pub fn custom_sources(cfg: &Config) -> Vec<SubscriptionSource> {
        let raw = &cfg.subscription_custom;
        let mut out = Vec::with_capacity(raw.len());
        for url in raw {
            if out.iter().any(|s: &SubscriptionSource| s.url == *url) {
                continue;
            }
            let id = custom_subscription_id(url);
            out.push(SubscriptionSource {
                enabled: !cfg.subscription_disabled.iter().any(|d| d == &id),
                official: false,
                mirror: None,
                label: url.clone(),
                id,
                url: url.clone(),
            });
        }
        out
    }

    /// 当前启用且可抓取的自定义订阅 URL（进页合并与刷新共用这一份过滤口径）。
    pub fn enabled_custom_urls(cfg: &Config) -> Vec<String> {
        Self::custom_sources(cfg)
            .into_iter()
            .filter(|s| s.enabled)
            .map(|s| s.url)
            .collect()
    }
}

/// 同函数名自由入口，方便 UI 不引入 `SubscriptionStore` 类型直接调用。
pub fn official_sources() -> Vec<SubscriptionSource> {
    SubscriptionStore::official_sources()
}

pub fn custom_sources(cfg: &Config) -> Vec<SubscriptionSource> {
    SubscriptionStore::custom_sources(cfg)
}

/// 旧键 `plugin_index_custom` 的读取兼容入口：老 ini 解析出的原值仍可由此读取，
/// 不参与订阅源裁决（真源是 `subscription_custom`）。
pub fn legacy_custom_index_urls(cfg: &Config) -> &[String] {
    &cfg.plugin_index_custom
}

/// 由 URL 派生的稳定 id：自定义源上移 / 下移不改禁用映射。
fn custom_subscription_id(url: &str) -> String {
    let mut h = 0xcbf29ce484222325u64;
    for b in url.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("custom-{h:012x}")
}
pub const INDEX_FILE: &str = "plugins.json";

/// 上次成功抓取的自定义清单，按索引 URL 归档；进页只按当前配置读取这几份，
/// 某条 URL 抓取失败时保留它上一批条目，不写回 `docs/plugins.json`。
static CUSTOM: Mutex<BTreeMap<String, Vec<AvailablePlugin>>> = Mutex::new(BTreeMap::new());

pub fn local_path() -> Option<PathBuf> {
    Some(crate::core::paths::docs_dir()?.join(INDEX_FILE))
}

pub fn load_local(installed: &[Extension]) -> Result<Vec<AvailablePlugin>, String> {
    let path = local_path().ok_or_else(|| "清单异常，请「刷新」".to_string())?;
    load_from(&path, installed)
}

/// 设置页进页用的只读合并：本地/官方清单 + 上次刷新成功的自定义清单。
/// 不联网、不写盘；自定义订阅为空时与 `load_local` 逐项一致。
pub fn load_available(
    config: &crate::core::config::Config,
    installed: &[Extension],
) -> Result<Vec<AvailablePlugin>, String> {
    let base = load_local(installed)?;
    Ok(merge_cached_custom(base, config))
}

/// 把当前配置仍指向的自定义清单合进一批官方条目（刷新成功后 UI 也走这里）。
pub fn merge_cached_custom(
    base: Vec<AvailablePlugin>,
    config: &crate::core::config::Config,
) -> Vec<AvailablePlugin> {
    merge_catalogs(base, cached_custom_for(config))
}

fn cached_custom_for(config: &crate::core::config::Config) -> Vec<AvailablePlugin> {
    let cache = CUSTOM.lock().unwrap_or_else(|e| e.into_inner());
    SubscriptionStore::enabled_custom_urls(config)
        .iter()
        .filter_map(|url| cache.get(url))
        .flatten()
        .cloned()
        .collect()
}

/// 抓取结果落到缓存：成功替换该索引，失败保旧，配置里已删掉的索引直接出局。
fn apply_custom_refresh(
    previous: &BTreeMap<String, Vec<AvailablePlugin>>,
    urls: Vec<String>,
    results: Vec<Result<Vec<AvailablePlugin>, String>>,
) -> BTreeMap<String, Vec<AvailablePlugin>> {
    let mut next = BTreeMap::new();
    for (url, result) in urls.into_iter().zip(results) {
        let kept = previous.get(&url).cloned().unwrap_or_default();
        let entries = match result {
            Ok(list) => list,
            Err(e) => {
                log::warn!("自定义插件清单 {url} 抓取失败，保留上次缓存：{e}");
                kept
            }
        };
        next.insert(url, entries);
    }
    next
}

fn load_from(path: &Path, installed: &[Extension]) -> Result<Vec<AvailablePlugin>, String> {
    let bytes = std::fs::read(path).map_err(|e| {
        log::warn!("读本地插件清单 {} 失败：{e}", path.display());
        "清单异常，请「刷新」".to_string()
    })?;
    if bytes.len() > MAX_BYTES {
        return Err("清单异常，请「刷新」".to_string());
    }
    let text = String::from_utf8(bytes).map_err(|_| "清单异常，请「刷新」".to_string())?;
    let ids = installed_ids(installed);
    parse_catalog(&text, &ids)
}

pub fn save_local(text: &str) -> Result<(), String> {
    let path = local_path().ok_or_else(|| "清单异常，请「刷新」".to_string())?;
    save_to(&path, text)
}

/// 单次原子覆盖替换（含瞬时占用重试），与 `decoders::remote::save_to` 同口径。
fn save_to(target: &Path, text: &str) -> Result<(), String> {
    let dir = target
        .parent()
        .ok_or_else(|| "清单路径没有父目录".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("建 docs 目录失败：{e}"))?;
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "清单路径没有文件名".to_string())?;
    let part = dir.join(format!("{name}.part"));
    std::fs::write(&part, text.as_bytes())
        .map_err(|e| format!("写不进 {}（{e}）——目录是不是只读？", part.display()))?;
    if let Err(e) = crate::platform::atomic_replace::rename_with_retry(&part, target) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("本地清单落盘失败：{e}"));
    }
    Ok(())
}

/// 从某个地址拉清单正文。地址由调用方从配置传进来（`plugin_index_*`，ini 可改）。
fn fetch(url: &str) -> Result<(Vec<AvailablePlugin>, String), String> {
    let bytes = crate::platform::http::get(url, MAX_BYTES)?;
    let text = String::from_utf8(bytes).map_err(|_| "清单不是合法 UTF-8".to_string())?;
    let list = parse_catalog(&text, &[])?;
    Ok((list, text))
}

/// ★ 只有成败两态（2026-10-29 用户口径，与解码器同一套）：取到清单但写不进本地文件
///   也按失败处理，刚取到的那份一并丢掉。
#[derive(Debug)]
pub struct RefreshOutcome {
    pub src: SourceId,
    pub result: Result<Vec<AvailablePlugin>, String>,
}

#[derive(Default)]
struct RefreshSlot {
    running: bool,
    done: Option<RefreshOutcome>,
}

static REFRESH: Mutex<RefreshSlot> = Mutex::new(RefreshSlot {
    running: false,
    done: None,
});

/// 清单刷新失败 → 界面上那一句（与解码器页同一套：细节只进日志）。
pub fn catalog_error_text() -> &'static str {
    "更新失败"
}

/// 发起刷新失败的原因：界面只分两句（仍在跑 = 「更新中…」，其余 = 「更新失败」）。
#[derive(Debug)]
pub enum BeginError {
    Busy,
    Refused(String),
}

impl BeginError {
    pub fn ui_text(&self) -> &'static str {
        match self {
            Self::Busy => "更新中…",
            Self::Refused(_) => catalog_error_text(),
        }
    }
}

impl std::fmt::Display for BeginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("已有一次刷新在跑"),
            Self::Refused(e) => f.write_str(e),
        }
    }
}

/// 起一次后台刷新；`src` 只用于标注"这次拉的是哪个镜像"，去哪拉由 `url`（来自配置）决定。
/// 自定义清单另走 [`start_refresh_for`] 的 bundle 入口，本函数不读额外配置。
pub fn start_refresh(src: SourceId, url: String) -> Result<(), BeginError> {
    start_refresh_bundle(src, url, Vec::new())
}

fn start_refresh_bundle(
    src: SourceId,
    url: String,
    custom_urls: Vec<String>,
) -> Result<(), BeginError> {
    // ini 里的地址是自由文本：非 http(s) 直接拒在第 0 步（理由同 `decoders::remote`）。
    crate::core::subscription::safe_url(&url)
        .map_err(|e| BeginError::Refused(format!("更新地址不合法：{e}")))?;
    {
        let mut g = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
        if g.running {
            return Err(BeginError::Busy);
        }
        g.running = true;
    }
    let spawned = std::thread::Builder::new()
        .name("plugin-refresh".into())
        .spawn(move || {
            // 与另外三个同族刷新入口一致：panic 不得把 running 永久留在 true。
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match fetch(&url) {
                    Ok((list, text)) => match save_local(&text) {
                        Ok(()) => {
                            let merged = refresh_custom(custom_urls);
                            Ok(merge_catalogs(list, merged))
                        }
                        Err(e) => {
                            log::warn!("插件清单未能写入本地文件，本次刷新按失败处理：{e}");
                            Err(e)
                        }
                    },
                    Err(e) => Err(e),
                }))
                .unwrap_or_else(|_| Err("刷新线程异常退出（已隔离）".to_string()));
            let mut g = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
            g.running = false;
            g.done = Some(RefreshOutcome { src, result });
        });
    if let Err(e) = spawned {
        REFRESH.lock().unwrap_or_else(|e| e.into_inner()).running = false;
        return Err(BeginError::Refused(format!("起不来刷新线程：{e}")));
    }
    Ok(())
}

/// 逐个抓自定义索引；单个失败保留该索引上次缓存，绝不把官方刷新判红。
fn refresh_custom(urls: Vec<String>) -> Vec<AvailablePlugin> {
    let previous = CUSTOM.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut results = Vec::with_capacity(urls.len());
    for url in &urls {
        if let Err(e) = crate::core::subscription::safe_url(url) {
            log::warn!("跳过非法自定义插件清单地址：{url}（{e}）");
            results.push(Err(format!("更新地址不合法：{e}")));
            continue;
        }
        results.push(fetch(url).map(|(list, _)| list));
    }
    let next = apply_custom_refresh(&previous, urls.clone(), results);
    let out: Vec<AvailablePlugin> = urls
        .iter()
        .filter_map(|url| next.get(url))
        .flatten()
        .cloned()
        .collect();
    *CUSTOM.lock().unwrap_or_else(|e| e.into_inner()) = next;
    out
}

/// 按配置里当前来源**及它对应的地址**刷新（`download_source` / `plugin_index_*`
/// 两族键的直接行为读者，设置页「刷新」按钮走这里）。
/// `subscription_custom`（兼容旧键 `plugin_index_custom`）只追加来源，不改
/// `download_source` 与两条内置地址。
pub fn start_refresh_for(c: &crate::core::config::Config) -> Result<(), BeginError> {
    let url = match c.download_source {
        SourceId::Gitee => c.plugin_index_gitee.clone(),
        SourceId::Github => c.plugin_index_github.clone(),
    };
    start_refresh_bundle(
        c.download_source,
        url,
        SubscriptionStore::enabled_custom_urls(c),
    )
}

pub fn is_refreshing() -> bool {
    REFRESH.lock().unwrap_or_else(|e| e.into_inner()).running
}

pub fn poll_refresh() -> Option<RefreshOutcome> {
    let mut g = REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    g.done.take()
}

pub fn installed_ids(installed: &[Extension]) -> Vec<String> {
    installed.iter().map(|e| e.manifest.id.clone()).collect()
}

/// 版本比较的唯一真源在 `core::util`（解码器与插件两侧共用，避免口径漂移）；
/// 这里再发布一次，保持既有 `extensions::remote::version_cmp` 公开路径不变。
pub use crate::core::util::version_cmp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallState {
    Absent,
    Installed,
    Upgradable,
    Ahead,
}

pub fn install_state(e: &AvailablePlugin, installed: &[Extension]) -> InstallState {
    use std::cmp::Ordering;
    let Some(cur) = installed.iter().find(|x| x.manifest.id == e.id) else {
        return InstallState::Absent;
    };
    match version_cmp(&cur.manifest.version, &e.version) {
        Ordering::Less => InstallState::Upgradable,
        Ordering::Greater => InstallState::Ahead,
        Ordering::Equal => InstallState::Installed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(id: &str, version: &str) -> Extension {
        Extension {
            manifest: crate::core::ext::Manifest {
                schema: 1,
                id: id.into(),
                name: id.into(),
                version: version.into(),
                protocol: 1,
                min_host: "0.0.1".into(),
                kind: crate::core::ext::Kind::Command,
                entry: "x.exe".into(),
                args: Vec::new(),
                description: String::new(),
                capabilities: Vec::new(),
                platforms: vec!["windows-x64".into()],
                author: String::new(),
                license: String::new(),
                released: String::new(),
                timeout_ms: None,
                hotkey: None,
                settings_ui: false,
                modes: Vec::new(),
                settings: Vec::new(),
                run_ui: false,
                preview: None,
                presets: Vec::new(),
                commands: Vec::new(),
                command_id: None,
            },
            dir: PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: String::new(),
            package_name: String::new(),
            run_key: String::new(),
        }
    }

    fn custom_entry(id: &str, version: &str, label: &str) -> AvailablePlugin {
        let json = format!(
            r#"[{{"id":"{id}","name":"{id}","version":"{version}","protocol":1,"kind":"command","url":"https://example.invalid/{id}.zip","source":"{label}"}}]"#
        );
        parse_catalog(&json, &[]).expect("自定义清单夹具").remove(0)
    }

    #[test]
    fn custom_refresh_failure_keeps_previous_entries_for_that_index() {
        let a = "https://a.example/plugins.json";
        let b = "https://b.example/plugins.json";
        let mut previous = std::collections::BTreeMap::new();
        previous.insert(a.to_string(), vec![custom_entry("kept.one", "1.0.0", "A")]);
        previous.insert(b.to_string(), vec![custom_entry("old.two", "1.0.0", "B")]);

        let next = apply_custom_refresh(
            &previous,
            vec![a.to_string(), b.to_string()],
            vec![
                Err("连接失败".to_string()),
                Ok(vec![custom_entry("fresh.two", "2.0.0", "B")]),
            ],
        );

        assert_eq!(next[a][0].id, "kept.one", "抓取失败必须保留旧缓存");
        assert_eq!(next[b][0].id, "fresh.two", "成功抓取应替换该索引的旧缓存");
    }

    #[test]
    fn cached_custom_is_filtered_by_current_configuration() {
        let configured = "https://configured.example/plugins.json";
        let stale = "https://stale.example/plugins.json";
        {
            let mut cache = CUSTOM.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(
                configured.to_string(),
                vec![custom_entry("live.one", "1.0.0", "L")],
            );
            cache.insert(
                stale.to_string(),
                vec![custom_entry("stale.two", "1.0.0", "S")],
            );
        }
        let config = crate::core::config::Config {
            subscription_custom: vec![configured.to_string()],
            ..crate::core::config::Config::default()
        };

        let merged = merge_cached_custom(Vec::new(), &config);
        assert_eq!(merged.len(), 1, "已不在配置里的旧索引不得继续进页");
        assert_eq!(merged[0].id, "live.one");
    }

    #[test]
    fn legacy_custom_index_urls_stay_readable_without_driving_subscriptions() {
        let legacy = "https://legacy.example/plugins.json";
        let cfg = crate::core::config::Config {
            plugin_index_custom: vec![legacy.to_string()],
            ..crate::core::config::Config::default()
        };
        assert_eq!(legacy_custom_index_urls(&cfg), &[legacy.to_string()]);
        assert!(
            SubscriptionStore::custom_sources(&cfg).is_empty(),
            "旧键只在 Config::load_from 迁移一次，不直接驱动订阅源"
        );
    }

    #[test]
    fn subscription_store_keeps_official_locked_and_disables_only_custom() {
        let official = SubscriptionStore::official_sources();
        assert_eq!(official.len(), 4);
        assert!(official.iter().all(|s| s.official && s.enabled));
        let cfg = crate::core::config::Config {
            subscription_custom: vec![
                "https://a.example/sub.json".into(),
                "https://b.example/sub.json".into(),
            ],
            subscription_disabled: official.iter().map(|s| s.id.clone()).collect(),
            ..crate::core::config::Config::default()
        };
        let custom = SubscriptionStore::custom_sources(&cfg);
        assert_eq!(custom.len(), 2);
        assert_eq!(custom[0].url, "https://a.example/sub.json");
        assert_eq!(custom[1].url, "https://b.example/sub.json");
        assert!(custom.iter().all(|s| !s.official && s.enabled));

        let disabled_id = custom[1].id.clone();
        let cfg_off = crate::core::config::Config {
            subscription_disabled: vec![disabled_id, "official-decoders-gitee".into()],
            ..cfg
        };
        let off = SubscriptionStore::custom_sources(&cfg_off);
        assert_eq!(off.len(), 2, "禁用只改 enabled，不删条目");
        assert!(off[0].enabled);
        assert!(!off[1].enabled);
        assert_eq!(
            SubscriptionStore::enabled_custom_urls(&cfg_off),
            vec!["https://a.example/sub.json".to_string()]
        );
        assert!(
            SubscriptionStore::official_sources()
                .iter()
                .all(|s| s.enabled),
            "禁用表不得动官方四镜"
        );
    }

    #[test]
    fn subscription_custom_failure_keeps_previous_cache_and_page_filters_by_config() {
        let live = "https://live.example/subscription.json";
        let gone = "https://gone.example/subscription.json";
        {
            let mut cache = CUSTOM.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(
                live.to_string(),
                vec![custom_entry("live.one", "1.0.0", "L")],
            );
            cache.insert(
                gone.to_string(),
                vec![custom_entry("gone.two", "1.0.0", "G")],
            );
        }
        let cfg = crate::core::config::Config {
            subscription_custom: vec![live.to_string()],
            ..crate::core::config::Config::default()
        };
        let merged = merge_cached_custom(Vec::new(), &cfg);
        assert_eq!(merged.len(), 1, "已删掉的 URL 不得继续进页");
        assert_eq!(merged[0].id, "live.one");

        let mut previous = std::collections::BTreeMap::new();
        previous.insert(
            live.to_string(),
            vec![custom_entry("live.one", "1.0.0", "L")],
        );
        let next =
            apply_custom_refresh(&previous, vec![live.to_string()], vec![Err("超时".into())]);
        assert_eq!(next[live][0].id, "live.one", "刷新失败必须保旧缓存");
        assert_eq!(next.len(), 1, "配置删掉的索引直接出局");

        {
            let mut cache = CUSTOM.lock().unwrap_or_else(|e| e.into_inner());
            let _ = cache.remove(live);
            let _ = cache.remove(gone);
        }
    }

    #[test]
    fn states_follow_versions() {
        let list = vec![ext("a", "1.0.0"), ext("b", "2.0.0")];
        let entry = |id: &str, version: &str| AvailablePlugin {
            id: id.into(),
            name: id.into(),
            version: version.into(),
            protocol: 1,
            min_host: "0.0.1".into(),
            kind: crate::core::ext::Kind::Command,
            description: String::new(),
            file: "x.zip".into(),
            size: 1,
            capabilities: Vec::new(),
            released: String::new(),
            author: String::new(),
            license: String::new(),
            urls: std::collections::HashMap::new(),
            custom_url: String::new(),
            source_label: String::new(),
            installed: false,
        };
        assert_eq!(
            install_state(&entry("a", "1.0.0"), &list),
            InstallState::Installed
        );
        assert_eq!(
            install_state(&entry("a", "1.1.0"), &list),
            InstallState::Upgradable
        );
        assert_eq!(
            install_state(&entry("b", "1.9.0"), &list),
            InstallState::Ahead
        );
        assert_eq!(
            install_state(&entry("c", "1.0.0"), &list),
            InstallState::Absent
        );
    }

    #[test]
    fn local_catalog_round_trips() {
        let dir = crate::core::paths::test_scratch_root()
            .join(format!("rupix-plugin-cat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(INDEX_FILE);
        assert!(load_from(&path, &[]).is_err());
        let text = r#"[{"id":"com.example.test","name":"A","version":"1.0.0","protocol":1,"kind":"command","file":"a.zip","size":3}]"#;
        save_to(&path, text).expect("save");
        assert_eq!(load_from(&path, &[]).expect("load").len(), 1);
        save_to(&path, text).expect("replace");
        assert!(!dir.join(format!("{INDEX_FILE}.part")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_failure_is_one_short_sentence() {
        assert_eq!(catalog_error_text(), "更新失败");
        assert!(!catalog_error_text().contains("0x"));
        assert!(!catalog_error_text().contains("HTTP"));
    }

    #[test]
    fn busy_refresh_keeps_the_in_progress_sentence() {
        assert_eq!(BeginError::Busy.ui_text(), "更新中…");
        assert_eq!(BeginError::Refused("坏地址".into()).ui_text(), "更新失败");
    }
}
