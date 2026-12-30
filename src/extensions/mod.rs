//! 非解码器插件宿主：已安装发现、启停、本地可安装目录与安装。
//!
//! 目录约定：
//! - 已安装：`<exe>/plugins/<id>/manifest.json`
//! - 可安装清单：`<exe>/docs/plugins.json`，ZIP 包与清单同目录
//!
//! 用户点「安装」才把 ZIP 解压到 `plugins/`；只有一个插件运行时目录。
//! 「已安装」与「可安装」是两份事实，不能合成一份。
//!
//! 与解码器的边界：插件不认领图片格式，不参与解码路由；它们只消费已上屏的图片/路径。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::core::ext::{Capability, DynamicHotkeys, Kind, Manifest, PluginHotkey};
use crate::core::hotkey::{Hotkeys, KeyInput};

/// 本地未打包开发目录：显式配置、发现合并与来源诊断。
pub mod dev;
/// 生成动作的扩展侧无窗口适配：把动作结果转成已校验资源，不写盘、不建窗。
pub mod generator;
/// 命令型插件的后台调用编排。
pub mod install;
/// 插件清单：本地读取、远程镜像与后台刷新。
pub mod remote;
pub mod run;
/// 会话租约与已有清单/输出/设置到视图模型的只读投影（不建窗、不起进程）。
pub mod session;
/// 插件私有设置区（`plugins/<id>/settings.json`）。
pub mod settings;
pub use run::{
    poll, poll_for, start_command, start_editor, start_settings, take_isolations, JobOutcome,
    JobOutput,
};

/// 一枚已发现的扩展。
///
/// schema 2 的一个插件包会展开成多个 `Extension`（每个命令一条），
/// 共享 `dir` / 包 id / 启停与隔离状态，各带自己的 kind/entry/settings/hotkey。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub enabled: bool,
    /// 宿主版本低于 `manifest.min_host`：照常列出但不开放入口
    /// （菜单置灰并标注原因、启动拒绝）。
    pub blocked: bool,
    /// 三振隔离中（连续 3 次运行期失败，自动写入；设置页可解除）。
    pub isolated: bool,
    /// schema 2 展开后的命令 id；单命令包为 None。
    pub command_id: Option<String>,
    /// 菜单 / 设置窗显示名：单命令 = 包名；多命令 = "包名 · 命令名"。
    pub display_name: String,
    /// 包名（菜单分组标题）。
    pub package_name: String,
    /// 运行 / 面板卡 / 热键的唯一键：单命令 = id，多命令 = "id:command"。
    pub run_key: String,
}

/// 扫描默认已安装目录 + 显式配置的未打包开发目录，停用表与隔离表取自配置。
///
/// 这是 `extensions_disabled` / `extensions_isolated` 的行为读者：设置页只负责写，
/// 真正决定“用不用/放不放行”的是这里。UI 也得走这条，不允许自己另拼一份过滤。
/// 开发目录默认空；启用后与正式目录同一套 manifest / 启停 / 隔离 / 版本裁决，只是
/// 在设置页标注来源，不获得额外信任或能力。
pub fn discover_configured(config: &crate::core::config::Config) -> Vec<Extension> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(root) = crate::core::paths::plugin_dir() {
        roots.push(root);
    }
    roots.extend(dev::roots(config));
    // 同一物理根目录可能以相对/绝对不同拼法配进来：按规范路径去重，避免扫两遍。
    // 保留原路径拼写给 Extension.dir（canonicalize 在 Windows 会加 `\\?\` 前缀）。
    let mut seen = std::collections::HashSet::new();
    roots.retain(|r| seen.insert(std::fs::canonicalize(r).unwrap_or_else(|_| r.clone())));
    discover_in_many(
        &roots,
        &config.extensions_disabled,
        &config.extensions_isolated,
    )
}

/// 扫描默认已安装目录（exe 同级 `plugins/`）。
pub fn discover(disabled: &[String], isolated: &[String]) -> Vec<Extension> {
    match crate::core::paths::plugin_dir() {
        Some(root) => discover_in(&root, disabled, isolated),
        None => Vec::new(),
    }
}

/// 扫描指定根目录。坏 manifest 只记 warn 并跳过，不让一个坏包拖住整页。
pub fn discover_in(root: &Path, disabled: &[String], isolated: &[String]) -> Vec<Extension> {
    discover_in_many(&[root.to_path_buf()], disabled, isolated)
}

/// 扫描多个根目录并做一次全局去重：开发目录与正式目录撞 id/版本时只留一版。
fn discover_in_many(roots: &[PathBuf], disabled: &[String], isolated: &[String]) -> Vec<Extension> {
    let mut out = Vec::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in rd.flatten() {
            let dir = entry.path();
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            // 安装 staging / 系统垃圾目录不参与发现。
            if dir
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with('.'))
            {
                continue;
            }
            match Manifest::from_dir(&dir) {
                Ok(manifest) => {
                    // 目录名 ≠ 自述 id：照常列出（发现环节不许因为一个命名习惯把插件变没），
                    // 但要说出来——设置与卸载都按 id 找目录，这一枚的偏好会读不到。
                    if dir.file_name().and_then(|s| s.to_str()) != Some(manifest.id.as_str()) {
                        log::warn!(
                            "插件目录名与自述 id 不一致：{} ≠ {}（宿主按 id 找 settings.json 与卸载目标，这一枚的设置可能读不到）",
                            dir.display(),
                            manifest.id
                        );
                    }
                    let enabled = !disabled.iter().any(|id| id == &manifest.id);
                    let blocked =
                        remote::version_cmp(crate::core::ext::HOST_VERSION, &manifest.min_host)
                            == std::cmp::Ordering::Less;
                    let is_isolated = isolated.iter().any(|id| id == &manifest.id);
                    out.extend(expand_manifest(
                        manifest,
                        dir,
                        enabled,
                        blocked,
                        is_isolated,
                    ));
                }
                Err(e) => log::warn!("跳过扩展 {}：{e}", dir.display()),
            }
        }
    }
    // 先按 (run_key, 目录) 排：同键内部也就确定了，不跟着 `read_dir` 的顺序漂。
    out.sort_by(|a, b| a.run_key.cmp(&b.run_key).then_with(|| a.dir.cmp(&b.dir)));
    // **同 run_key 只留一版**：版本高者赢，版本相同取目录字典序第一份。
    // 跨正式目录与开发目录也用同一判据，避免"开发机热键注册两次"这类未定义状态。
    let mut kept: Vec<Extension> = Vec::with_capacity(out.len());
    for e in out {
        if let Some(prev) = kept.last_mut() {
            if prev.run_key == e.run_key {
                let take_new = remote::version_cmp(&e.manifest.version, &prev.manifest.version)
                    == std::cmp::Ordering::Greater;
                let (win, lose) = if take_new { (&e, &*prev) } else { (&*prev, &e) };
                log::warn!(
                    "插件「{}」有两份：只列 {}（版本 {}），不列 {}（版本 {}）",
                    e.run_key,
                    win.dir.display(),
                    win.manifest.version,
                    lose.dir.display(),
                    lose.manifest.version
                );
                if take_new {
                    *prev = e;
                }
                continue;
            }
        }
        kept.push(e);
    }
    for ext in &kept {
        rebind_actions_for_winner(ext);
    }
    kept
}

/// 去重之后再把动作表绑回胜者清单：败者即使后解析，也不能留下自己的动作。
fn rebind_actions_for_winner(ext: &Extension) {
    let path = ext.dir.join("manifest.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => {
            log::warn!("重绑插件 {} 动作表失败：读 {e}", path.display());
            return;
        }
    };
    let root = match crate::core::json::parse(&text) {
        Ok(root) => root,
        Err(e) => {
            log::warn!("重绑插件 {} 动作表失败：JSON {e}", path.display());
            return;
        }
    };
    let commands: Vec<String> = ext.manifest.commands.iter().map(|c| c.id.clone()).collect();
    let command_ids = (!commands.is_empty()).then_some(commands.as_slice());
    if let Err(e) =
        crate::core::action::parse_and_store_actions(&root, &ext.manifest.id, command_ids)
    {
        log::warn!("重绑插件 {} 动作表失败：{e}", ext.run_key);
    }
}

/// 把一份清单展开成运行时条目：schema 1 一条；schema 2 每个命令一条。
///
/// 展开后的单命令 `manifest` 仍保留包级字段（id/version/protocol/min_host/
/// platforms），命令字段被替换成该命令自己的一套；`run_key` 用作运行状态、
/// 面板卡与热键表的主键。
fn expand_manifest(
    manifest: Manifest,
    dir: PathBuf,
    enabled: bool,
    blocked: bool,
    isolated: bool,
) -> Vec<Extension> {
    if manifest.commands.is_empty() {
        let shown = crate::core::text_safe::single_line_display(
            &manifest.name,
            crate::core::text_safe::DISPLAY_NAME_MAX_BYTES,
        );
        return vec![Extension {
            run_key: manifest.id.clone(),
            display_name: shown.clone(),
            package_name: shown,
            command_id: None,
            manifest,
            dir,
            enabled,
            blocked,
            isolated,
        }];
    }
    let package_id = manifest.id.clone();
    let package_name = crate::core::text_safe::single_line_display(
        &manifest.name,
        crate::core::text_safe::DISPLAY_NAME_MAX_BYTES,
    );
    manifest
        .commands
        .iter()
        .map(|cmd| {
            let mut m = manifest.clone();
            m.command_id = Some(cmd.id.clone());
            m.kind = cmd.kind;
            m.entry = cmd.entry.clone();
            m.args = cmd.args.clone();
            m.capabilities = cmd.capabilities.clone();
            m.settings_ui = cmd.settings_ui;
            m.settings = cmd.settings.clone();
            m.run_ui = cmd.run_ui;
            m.preview = cmd.preview.clone();
            m.presets = cmd.presets.clone();
            m.timeout_ms = cmd.timeout_ms;
            m.hotkey = cmd.hotkey;
            Extension {
                run_key: format!("{package_id}:{}", cmd.id),
                // 菜单 / 设置窗显示「包名 · 命令名」：两个不同包的同名命令（都叫
                // 「体检」）在快捷键页 / toast 里必须分得开（2026-11-24 审计 M27）。
                display_name: format!(
                    "{package_name} · {}",
                    crate::core::text_safe::single_line_display(
                        &cmd.name,
                        crate::core::text_safe::DISPLAY_NAME_MAX_BYTES,
                    )
                ),
                package_name: package_name.clone(),
                command_id: Some(cmd.id.clone()),
                manifest: m,
                dir: dir.clone(),
                enabled,
                blocked,
                isolated,
            }
        })
        .collect()
}

/// 把按命令展开的发现结果收敛成「一包一行」的已安装视图。
///
/// 发现层按 `run_key` 保留 schema 2 的每个命令（菜单 / 热键需要），而设置页的
/// 「已安装插件」卡片按**包身份** `manifest.id` 计数与展示。同一 id 只留一版：
/// 版本高者赢，版本相同取目录字典序、再取 `run_key` 字典序第一份；输入顺序不影响结果。
pub fn dedup_packages(list: Vec<Extension>) -> Vec<Extension> {
    let mut by_id: std::collections::BTreeMap<String, Extension> =
        std::collections::BTreeMap::new();
    for e in list {
        match by_id.get_mut(&e.manifest.id) {
            Some(cur) => {
                let better = match remote::version_cmp(&e.manifest.version, &cur.manifest.version) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Less => false,
                    std::cmp::Ordering::Equal => (&e.dir, &e.run_key) < (&cur.dir, &cur.run_key),
                };
                if better {
                    if e.dir != cur.dir {
                        log::warn!(
                            "插件「{}」有两份：只列 {}（版本 {}），不列 {}（版本 {}）",
                            e.manifest.id,
                            e.dir.display(),
                            e.manifest.version,
                            cur.dir.display(),
                            cur.manifest.version
                        );
                    }
                    *cur = e;
                }
            }
            None => {
                by_id.insert(e.manifest.id.clone(), e);
            }
        }
    }
    by_id.into_values().collect()
}

/// 某个扩展是否在启停表里。
pub fn is_enabled(id: &str, disabled: &[String]) -> bool {
    !disabled.iter().any(|x| x == id)
}

/// 已安装插件列表 + 动态热键表的缓存。
///
/// 为什么要有缓存：动态热键在**每次按键**时都要查一遍"这把键是谁的"，
/// 而插件列表来自扫盘（`<exe>/plugins/*/manifest.json`）。每个按键扫一次盘
/// 是白搬——插件集合几乎不变，变的是"用户改没改内置键位"（那个是纯内存比较）。
struct InstalledCache {
    list: Vec<Extension>,
    /// 装表时用的内置键位快照；用户改了键位就要重装表（不用扫盘）。
    builtins: Hotkeys,
    /// 共享一份：每次按键都要查表，别为此克隆整张表。
    table: std::sync::Arc<DynamicHotkeys>,
}

static INSTALLED: OnceLock<Mutex<Option<InstalledCache>>> = OnceLock::new();

fn installed_cache() -> &'static Mutex<Option<InstalledCache>> {
    INSTALLED.get_or_init(|| Mutex::new(None))
}

/// 锁中毒恢复成原值：插件集合不值得为一次 panic 整条链路报错。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 插件集变了（装/卸/启停）之后调用：下一次查表重新扫盘。
pub fn invalidate_installed_cache() {
    *lock(installed_cache()) = None;
}

/// 当前已安装插件列表（带缓存）。
///
/// 与 [`discover_configured`] 的区别只有一处：**这个不保证是磁盘上的最新事实**
/// （装了/卸了插件但没调 [`invalidate_installed_cache`] 时会读到旧表）。
/// 菜单与设置页走 `discover_configured`（要真事实），热键这条路走这里（要快）。
pub fn installed_cached(config: &crate::core::config::Config) -> Vec<Extension> {
    ensure_cache(config);
    lock(installed_cache())
        .as_ref()
        .map(|c| c.list.clone())
        .unwrap_or_default()
}

/// 当前生效的动态热键表。
///
/// 裁决口径（宿主定，插件无权）：
/// - 只认**命令型**插件：编辑型要整图像素、面板型没有入口，热键没有意义；
/// - 停用 / `min_host` 不满足 / 三振隔离的插件，热键不生效；
/// - **内置快捷键优先**：用户自己配的键位不被插件抢走（插件这条热键静默失效 + 记一条 warn）；
/// - 两个插件抢同一把键：按插件 id 排序先来先得，后来者失效 + warn。
pub fn hotkey_table(config: &crate::core::config::Config) -> std::sync::Arc<DynamicHotkeys> {
    ensure_cache(config);
    lock(installed_cache())
        .as_ref()
        .map(|c| c.table.clone())
        .unwrap_or_else(|| std::sync::Arc::new(DynamicHotkeys::default()))
}

/// 保证缓存里有一份与当前配置一致的表；内置键位变了就重装表（不扫盘）。
fn ensure_cache(config: &crate::core::config::Config) {
    {
        let g = lock(installed_cache());
        let stale = match g.as_ref() {
            Some(c) => c.builtins != config.hotkeys,
            None => true,
        };
        if !stale {
            return;
        }
    }
    let list = discover_configured(config);
    let table = build_hotkey_table(&list, &config.hotkeys);
    let mut g = lock(installed_cache());
    *g = Some(InstalledCache {
        list,
        builtins: config.hotkeys.clone(),
        table: std::sync::Arc::new(table),
    });
}

/// 声明了 `type=hotkey` 的已安装插件：`(插件 id, 插件名, 设置键, 当前值)`。
///
/// ★ 判据只看**清单 schema**：没有 schema 的老插件（`manifest.hotkey` 那条路）
/// 不进这份清单——它们的键位在发布物里，用户改不了，列出来只会让人点了没反应。
///
/// 放在 `extensions` 而不是 UI：它是纯数据（清单 + 设置区），而 `hotkey` 冲突清空
/// （[`vacate_hotkey`]）也要读同一份清单——UI 层不许被底层反向依赖。
/// 一条「插件声明式热键」。
///
/// ★ 2026-11-24：`plugin_id` 是**包 id**（用于目录/设置文件），`run_key` 是
///   schema 2 的「包:命令」唯一键（用于运行与 UI 行身份）。旧实现把 `run_key`
///   当 `plugin_id` 用，`:` 过不了 `validate_id`，设置路径直接拿不到，多命令
///   插件绑键永远保存失败（审计 H13）。
pub struct PluginHotkeyItem {
    pub plugin_id: String,
    pub run_key: String,
    pub name: String,
    pub key: String,
    pub raw: String,
}

/// 声明了 `type=hotkey` 的已安装插件。
///
/// ★ 判据只看**清单 schema**：没有 schema 的老插件（`manifest.hotkey` 那条路）
/// 不进这份清单——它们的键位在发布物里，用户改不了，列出来只会让人点了没反应。
///
/// 放在 `extensions` 而不是 UI：它是纯数据（清单 + 设置区），而 `hotkey` 冲突清空
/// （[`vacate_hotkey`]）也要读同一份清单——UI 层不许被底层反向依赖。
pub fn plugin_hotkey_items(config: &crate::core::config::Config) -> Vec<PluginHotkeyItem> {
    let list = installed_cached(config);
    let mut out = Vec::new();
    for ext in list {
        let Some(spec) = ext
            .manifest
            .settings
            .iter()
            .find(|s| s.kind == crate::core::ext::SettingKind::Hotkey)
        else {
            continue;
        };
        let raw = settings::load_for(&ext)
            .into_iter()
            .find(|(k, _)| k == &spec.key)
            .map(|(_, v)| v)
            .unwrap_or_else(|| spec.default.clone());
        out.push(PluginHotkeyItem {
            plugin_id: ext.manifest.id.clone(),
            run_key: ext.run_key.clone(),
            name: ext.display_name.clone(),
            key: spec.key.clone(),
            raw,
        });
    }
    out
}

/// 给**宿主动作**绑键：先清同键的旧持有者，再绑。
///
/// ★ 顺序不能反：`vacate_hotkey` 会清掉绑定表里所有含这把键的动作——
///   若先 `set_binding(a, hk)` 再 vacate，刚绑上的 `a` 会被自己清掉，
///   症状是"很多键绑不上"（2026-10-31 实测：F4 绑完立刻变空）。
pub fn bind_host_action(
    config: &mut crate::core::config::Config,
    a: crate::core::hotkey::Action,
    hk: crate::core::hotkey::Hotkey,
) {
    // m278：保留键在 vacate 之前拦掉——否则会先把别人的绑定清掉、自己又绑不上。
    if hk.is_reserved() {
        log::warn!("宿主快捷键：裸空格已保留给「空格看图」");
        return;
    }
    vacate_hotkey(config, &hk, None);
    config.hotkeys.set_binding(a, hk);
    crate::core::config::mark_dirty();
}

/// 新绑定的键 = **唯一持有者**：宿主动作与其它插件里同一把键一律清空。
///
/// 用户 2026-10-31 口径："a 选了 F4，若软件里（无论宿主还是插件）已有第二个用 F4，
/// 则自动把第一个 F4 变为空。"——**最后一个绑定的人赢**，不留"按 id 序先来先得"
/// 这种看不见的裁决（那会让用户以为自己绑上了，按下去却跑了别人）。
///
/// `keep_plugin`：本次绑定属于哪个插件（清别人时跳过它自己）。
pub fn vacate_hotkey(
    config: &mut crate::core::config::Config,
    hk: &crate::core::hotkey::Hotkey,
    keep_plugin: Option<&str>,
) {
    // 1) 宿主动作：绑定表里同一把键的，清掉。
    let mut host_changed = false;
    for a in crate::core::hotkey::Action::ALL {
        let ai = a.index();
        if config.hotkeys.bindings[ai].iter().any(|b| b == hk) {
            config.hotkeys.clear_binding(a);
            host_changed = true;
        }
    }
    if host_changed {
        crate::core::config::mark_dirty();
        log::info!("[hotkey] 新键抢占，已清空宿主里同键的动作");
    }

    // 2) 其它插件：设置区里那把键同样清空（写的是同一个 settings.json，走原子写）。
    let mut plugins_changed = false;
    let list = installed_cached(config);
    for item in plugin_hotkey_items(config) {
        if keep_plugin.is_some_and(|k| k == item.run_key || k == item.plugin_id) {
            continue;
        }
        if crate::core::hotkey::Hotkey::from_spec(&item.raw).as_ref() != Some(hk) {
            continue;
        }
        let Some(ext) = list.iter().find(|e| e.run_key == item.run_key) else {
            continue;
        };
        // 必须走 `merge_into_for`：schema 2 的键在 settings.json 里带 `<命令>.` 前缀，
        // 直接 `save` 会把同包其它命令的设置一起清掉（2026-11-24 审计 H13）。
        if let Err(e) = settings::merge_into_for(ext, &[(item.key.clone(), String::new())]) {
            log::warn!("插件「{}」同键热键清空失败：{e}", item.plugin_id);
        } else {
            plugins_changed = true;
            log::info!("[hotkey] 新键抢占，已清空插件「{}」的同键", item.name);
        }
    }
    if plugins_changed {
        invalidate_installed_cache();
    }
}

/// 把某插件的动态热键写进它的设置区（快捷键页与插件设置窗共用这一条写路径）。
///
/// 两个入口改的是**同一个文件**（`plugins/<id>/settings.json`），谁写都一样——
/// 这就是"两处同步"的实现方式：不是互相同步，而是**只有一个真源**。
pub fn set_plugin_hotkey(
    config: &crate::core::config::Config,
    run_key: &str,
    spec_key: &str,
    spec: &str,
) -> Result<(), String> {
    // m278：程序化写入也验一次保留键（捕获路径已先拦，这里是最后一道）。
    if crate::core::hotkey::Hotkey::from_spec(spec).is_some_and(|h| h.is_reserved()) {
        return Err("裸空格已保留给「空格看图」".to_string());
    }
    let list = installed_cached(config);
    let Some(ext) = list.iter().find(|e| e.run_key == run_key) else {
        return Err("插件已不在安装目录里".into());
    };
    settings::merge_into_for(ext, &[(spec_key.to_string(), spec.to_string())])?;
    // 热键表读的就是这份文件：写完立刻失效缓存，下一次按键就按新键判。
    invalidate_installed_cache();
    Ok(())
}

/// 插件实际生效的那把键：**声明式设置里的 hotkey 项优先**（值存在
/// `plugins/<id>/settings.json`，用户可在插件设置窗里改），没有 schema 的老插件
/// 退回 `manifest.hotkey`。
///
/// 为什么值放设置区而不是清单：清单是**发布物**，用户改不了；而"哪把键"本来就是
/// 用户自己的偏好（快捷键页里所有键位都归用户）。
fn effective_hotkey(ext: &Extension) -> Option<crate::core::hotkey::Hotkey> {
    if let Some(spec) = ext
        .manifest
        .settings
        .iter()
        .find(|s| s.kind == crate::core::ext::SettingKind::Hotkey)
    {
        let raw = settings::load_for(ext)
            .into_iter()
            .find(|(k, _)| k == &spec.key)
            .map(|(_, v)| v)
            .unwrap_or_else(|| spec.default.clone());
        return crate::core::hotkey::Hotkey::from_spec(&raw);
    }
    ext.manifest.hotkey
}

/// 按裁决口径组装动态热键表（纯函数，测试直接喂列表）。
fn build_hotkey_table(list: &[Extension], builtins: &Hotkeys) -> DynamicHotkeys {
    let mut table = DynamicHotkeys::default();
    for ext in list {
        let Some(key) = effective_hotkey(ext) else {
            continue;
        };
        if !ext.enabled {
            continue;
        }
        if ext.blocked {
            log::warn!(
                "插件 {} 声明的热键 {} 不生效：宿主版本低于它要求的 {}",
                ext.manifest.id,
                key.pretty(),
                ext.manifest.min_host
            );
            continue;
        }
        if ext.isolated {
            log::warn!(
                "插件 {} 声明的热键 {} 不生效：插件已被隔离",
                ext.manifest.id,
                key.pretty()
            );
            continue;
        }
        // 裸空格保留给「空格看图」：低级钩子永不吞键，插件占了就是一次按键跑两件事。
        if key.is_reserved() {
            log::warn!(
                "插件 {} 声明的热键「空格」不生效：保留给空格看图",
                ext.manifest.id
            );
            continue;
        }
        if ext.manifest.kind != Kind::Command {
            log::warn!(
                "插件 {} 声明的热键 {} 不生效：只有命令型插件能绑热键",
                ext.manifest.id,
                key.pretty()
            );
            continue;
        }
        if builtins.uses(&key) {
            log::warn!(
                "插件 {} 声明的热键 {} 与内置快捷键冲突，内置优先，该热键不生效",
                ext.manifest.id,
                key.pretty()
            );
            continue;
        }
        if table.contains_key(&key) {
            log::warn!(
                "插件 {} 声明的热键 {} 已被别的插件占用，该热键不生效",
                ext.manifest.id,
                key.pretty()
            );
            continue;
        }
        table.push(PluginHotkey {
            plugin_id: ext.run_key.clone(),
            plugin_name: ext.display_name.clone(),
            key,
        });
    }
    table
}

/// 按动态热键启动插件。返回 `Ok(提示语)` 或 `Err(原因)`。
///
/// 安装即视为同意（2026-10-29 用户口径）：不再有首用授权窗/授权表。
pub fn run_by_hotkey(
    config: &crate::core::config::Config,
    ev: &KeyInput,
    image_path: Option<PathBuf>,
    pixels: Option<crate::core::viewer::ForPlugin>,
    origin: usize,
) -> Result<String, String> {
    let table = hotkey_table(config);
    let Some(entry) = table.match_plugin(ev) else {
        return Err("没有插件认领这把键".into());
    };
    let list = installed_cached(config);
    let Some(ext) = list.iter().find(|e| e.run_key == entry.plugin_id) else {
        return Err(format!("插件「{}」已不在安装目录里", entry.plugin_name));
    };
    // 能力最小化：没声明 image.read 的插件连路径都不发。
    let needs_image = ext.manifest.has_capability(Capability::ImageRead);
    let img = if needs_image { image_path } else { None };
    if needs_image && img.is_none() {
        return Err(format!(
            "插件「{}」需要当前图片，但屏上没有图",
            entry.plugin_name
        ));
    }
    let name = entry.plugin_name.clone();
    start_command(ext.clone(), img, None, pixels, origin)?;
    Ok(format!("已启动插件：{name}"))
}

/// 插件目录的**解压后占用**（递归求和，跳过链接项；读不到的项忽略）。
///
/// 信息窗「大小」在已安装这一侧显示的是真实磁盘占用（解压后），
/// 可下载那一侧显示的是 ZIP 包大小——两个数含义不同，但界面上**只写数字**：
/// 2026-11-05 用户裁定「括号注释（解压后占用 / ZIP 包）没必要」，
/// 解码器信息窗的「大小」同样只有数字，两套系统外观保持一致。
pub fn dir_size(dir: &Path) -> Option<u64> {
    /// 返回 false = 这一层读不了。子目录读失败只跳过；**根目录**失败才让整次返回 None
    /// （否则权限不足会显示成「0 B」，比「未知」更误导）。
    fn walk(p: &Path, total: &mut u64) -> bool {
        let Ok(rd) = std::fs::read_dir(p) else {
            return false;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let _ = walk(&entry.path(), total);
            } else if let Ok(m) = entry.metadata() {
                *total = total.saturating_add(m.len());
            }
        }
        true
    }
    let mut total = 0;
    walk(dir, &mut total).then_some(total)
}

/// 把已安装插件目录移进回收站。失败（例如插件 exe 正被运行）原样交回 UI。
pub fn uninstall(id: &str) -> Result<(), String> {
    // 与 `install_zip` 同一条口径：**路径使用点不能只信解析期**——这个 id 来自
    // 磁盘上的目录名/调用方，越界的名字会在 plugins/ 之外指到一个目录并送进回收站。
    crate::core::ext::validate_id(id)?;
    let root = crate::core::paths::plugin_dir().ok_or("取不到 exe 目录")?;
    let dir = root.join(id);
    if !dir.is_dir() {
        return Err(format!("插件未安装：{id}"));
    }
    invalidate_installed_cache();
    crate::platform::recycle::send_to_recycle_bin(&dir)
}

/// 打开已安装插件目录（不存在就先建）。
pub fn open_plugin_dir() -> Result<(), String> {
    let dir = crate::core::paths::plugin_dir().ok_or("取不到 exe 目录")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 {} 失败：{e}", dir.display()))?;
    std::process::Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("打开 {} 失败：{e}", dir.display()))?;
    Ok(())
}

/// 可安装清单里的一枚插件（来自 `<exe>/docs/plugins.json` 或远程镜像）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailablePlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub protocol: u32,
    /// 插件要求的最低宿主版本；空 = 旧清单没标注（按不限制处理）。
    pub min_host: String,
    pub kind: Kind,
    pub description: String,
    /// 同目录下的 ZIP 包文件名；不含路径分隔符。
    pub file: String,
    pub size: u64,
    pub capabilities: Vec<Capability>,
    pub released: String,
    pub author: String,
    pub license: String,
    /// 各来源的 release 资产地址：键是 `"gitee"` / `"github"`。
    pub urls: std::collections::HashMap<String, String>,
    /// 自定义索引条目的直接 ZIP 地址；选中镜像没有对应列时回退到这里。
    pub custom_url: String,
    /// 自定义索引条目的来源名；只展示，不参与判定。
    pub source_label: String,
    pub installed: bool,
}

impl AvailablePlugin {
    /// 当前来源下可用的下载地址（缺键 / 空串算没有；地址由清单生成，不再做主机名校验）。
    pub fn download_url(&self, src: crate::core::config::SourceId) -> Option<&str> {
        self.urls
            .get(src.id())
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .or_else(|| (!self.custom_url.is_empty()).then_some(self.custom_url.as_str()))
    }

    pub fn downloadable_for(&self, src: crate::core::config::SourceId) -> bool {
        self.download_url(src).is_some()
    }

    /// 宿主能跑这个协议版本吗（旧插件兼容区间 `MIN..=MAX`）。
    pub fn protocol_ok(&self) -> bool {
        crate::core::ext::protocol_ok(self.protocol)
    }

    /// 宿主版本够不够（旧清单没有 `min_host` = 不限制）。
    pub fn host_ok(&self) -> bool {
        host_supports(&self.min_host)
    }

    /// 这台宿主能不能装/用它（协议与宿主版本都满足）。
    pub fn compatible(&self) -> bool {
        self.protocol_ok() && self.host_ok()
    }

    /// 用当前已安装 id 重算 `installed`。
    pub fn mark_installed(&mut self, installed_ids: &[String]) {
        self.installed = installed_ids.iter().any(|id| id == &self.id);
    }
}

/// 宿主版本是否满足 `min_host`（空 = 不限制；旧清单 / 旧 manifest 都按不限制处理）。
///
/// 判定只有这一处：可下载条目的 `host_ok()` 与设置页信息窗都调它，
/// 别在 UI 里再抄一遍 `version_cmp`。
pub fn host_supports(min_host: &str) -> bool {
    min_host.is_empty()
        || remote::version_cmp(crate::core::ext::HOST_VERSION, min_host) != std::cmp::Ordering::Less
}

/// 读取默认清单 `<exe>/docs/plugins.json`。
///
/// **预留（m282 调用图确认无调用方）**：绿色版可随包带 `docs/plugins.json` 做离线清单；
/// 当前「插件」页走远程 `plugins.json`（`extensions::remote`），所以这条离线入口还没接。
/// 按 `docs/待办.md §62` 登记为扩展点，UI 接上之前不删。
pub fn discover_available(installed_ids: &[String]) -> Vec<AvailablePlugin> {
    let Some(path) = crate::core::paths::plugin_catalog_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    match parse_catalog(&text, installed_ids) {
        Ok(list) => list,
        Err(e) => {
            log::warn!("跳过插件清单 {}：{e}", path.display());
            Vec::new()
        }
    }
}

/// 解析清单文本（纯逻辑，测试直接喂字符串）。
pub fn parse_catalog(text: &str, installed_ids: &[String]) -> Result<Vec<AvailablePlugin>, String> {
    let root = crate::core::json::parse(text).map_err(|e| format!("JSON：{e}"))?;
    let arr = root.as_array().ok_or("插件清单根必须是数组")?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        // 单项坏不废整份：与解码器清单同一条容错口径（`decoders::remote` 是逐项跳过）。
        // 旧实现任一项缺字段/出现新能力串就让整份 `plugins.json` 作废，插件页整页不可用。
        let parsed = (|| -> Result<AvailablePlugin, String> {
            let id = item
                .get("id")
                .and_then(crate::core::json::Value::as_str)
                .ok_or_else(|| format!("第 {} 项缺 id", i + 1))?;
            crate::core::ext::validate_id(id)?;
            let name = item
                .get("name")
                .and_then(crate::core::json::Value::as_str)
                .ok_or_else(|| format!("{id} 缺 name"))?;
            let version = item
                .get("version")
                .and_then(crate::core::json::Value::as_str)
                .ok_or_else(|| format!("{id} 缺 version"))?;
            let protocol = item
                .get("protocol")
                .and_then(crate::core::json::Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("{id} 缺 protocol"))?;
            let kind_s = item
                .get("kind")
                .and_then(crate::core::json::Value::as_str)
                .ok_or_else(|| format!("{id} 缺 kind"))?;
            let kind = Kind::parse(kind_s).ok_or_else(|| format!("{id} kind 不认识：{kind_s}"))?;
            // `file` 只服务离线包：远程条目可以没有它（下载走 `urls`）。
            let file = item
                .get("file")
                .and_then(crate::core::json::Value::as_str)
                .unwrap_or("");
            if !file.is_empty() {
                let p = Path::new(file);
                if p.components().count() != 1
                    || !matches!(p.components().next(), Some(std::path::Component::Normal(_)))
                {
                    return Err(format!("{id} 的 file 必须是同目录文件名"));
                }
            }
            let description = item
                .get("description")
                .and_then(crate::core::json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let size = item
                .get("size")
                .and_then(crate::core::json::Value::as_u64)
                .unwrap_or(0);
            let capabilities = match item.get("capabilities") {
                None | Some(crate::core::json::Value::Null) => Vec::new(),
                Some(v) => v
                    .as_array()
                    .ok_or_else(|| format!("{id} 的 capabilities 必须是数组"))?
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .and_then(Capability::parse)
                            .ok_or_else(|| format!("{id} 含未知能力"))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            };
            Ok(AvailablePlugin {
                id: id.to_string(),
                name: name.to_string(),
                version: version.to_string(),
                protocol,
                min_host: item
                    .get("min_host")
                    .and_then(crate::core::json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                kind,
                description,
                file: file.to_string(),
                size,
                capabilities,
                released: item
                    .get("released")
                    .and_then(crate::core::json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                author: item
                    .get("author")
                    .and_then(crate::core::json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                license: item
                    .get("license")
                    .and_then(crate::core::json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                urls: {
                    let mut m = std::collections::HashMap::new();
                    for key in ["gitee", "github"] {
                        m.insert(
                            key.to_string(),
                            item.get(key)
                                .and_then(crate::core::json::Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        );
                    }
                    m
                },
                custom_url: item
                    .get("url")
                    .and_then(crate::core::json::Value::as_str)
                    .filter(|s| crate::core::subscription::safe_url(s).is_ok())
                    .unwrap_or("")
                    .to_string(),
                source_label: item
                    .get("source")
                    .and_then(crate::core::json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                installed: installed_ids.iter().any(|x| x == id),
            })
        })();
        match parsed {
            Ok(p) => out.push(p),
            Err(e) => log::warn!("跳过插件清单第 {} 项：{e}", i + 1),
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// 合并官方清单与自定义清单：按 `(id, version)` 去重，同 id 只留版本高的一枚，
/// 平手保留先来的（官方/先前来源），避免同一枚在列表里出现两行、按钮指向不同包。
///
/// 这是纯函数，不联网、不写盘；自定义源失败时根本不会走到这里。
pub fn merge_catalogs(
    base: Vec<AvailablePlugin>,
    extra: Vec<AvailablePlugin>,
) -> Vec<AvailablePlugin> {
    let mut by_id: std::collections::BTreeMap<String, AvailablePlugin> =
        base.into_iter().map(|p| (p.id.clone(), p)).collect();
    for p in extra {
        match by_id.get_mut(&p.id) {
            Some(cur) => {
                if remote::version_cmp(&p.version, &cur.version) == std::cmp::Ordering::Greater {
                    log::info!(
                        "插件清单合并：{} 由版本 {} 升为 {}（来源 {}）",
                        p.id,
                        cur.version,
                        p.version,
                        if p.source_label.is_empty() {
                            "自定义"
                        } else {
                            &p.source_label
                        }
                    );
                    *cur = p;
                }
            }
            None => {
                by_id.insert(p.id.clone(), p);
            }
        }
    }
    by_id.into_values().collect()
}

/// 清单项对应的本地 ZIP（`docs/<file>`）；路径由清单解析阶段白名单校验。
pub fn local_package_path(entry: &AvailablePlugin) -> Option<PathBuf> {
    if entry.file.is_empty() {
        return None;
    }
    // 解析期已校验一次；这里是另一次使用（跨会话落盘），再验一遍纯 Normal 组件，
    // 防止 `C:evil.zip` 这类带盘符前缀的名字让 `join` 整体替换基路径。
    let p = Path::new(&entry.file);
    if p.components().count() != 1
        || !matches!(p.components().next(), Some(std::path::Component::Normal(_)))
    {
        return None;
    }
    // 规范名 = `<id>_<version>.zip`（kimi v1 P2-2）：离线回退按名字对账条目身份，
    // 名字与 id/version 对不上的本地包不认——安装期 `install_zip` 还会按包内
    // manifest 复核 id/version，这里是把"清单说 A、文件名是 B"挡在安装动作外的
    // 第二道闸。解析侧仍容忍旧格式（单项坏只跳过、不废整份），闸放在使用点。
    if entry.file != format!("{}_{}.zip", entry.id, entry.version) {
        return None;
    }
    Some(crate::core::paths::docs_dir()?.join(&entry.file))
}

pub fn local_package_exists(entry: &AvailablePlugin) -> bool {
    local_package_path(entry).is_some_and(|p| p.is_file())
}

/// 用本地信息补齐可下载条目的 `min_host`（2026-10-29 用户报障）。
///
/// 线上旧 `plugins.json` 没有这个字段，界面于是显示「（未标注）」；同一枚装完后
/// manifest 又有值——用户看到的是两套信息。补齐顺序：
/// 条目自带的 → 已安装 manifest → 本地 ZIP 里的 manifest。
///
/// 只在清单落地时跑一次（进页 / 刷新结果），不进渲染或按钮判据的热路径。
pub fn enrich_from_local(list: &mut [AvailablePlugin], installed: &[Extension]) {
    for e in list {
        if !e.min_host.is_empty() {
            continue;
        }
        if let Some(ext) = installed.iter().find(|x| x.manifest.id == e.id) {
            e.min_host = ext.manifest.min_host.clone();
            continue;
        }
        if let Some(m) = local_package_manifest(e) {
            e.min_host = m.min_host;
        }
    }
}

/// 读本地 ZIP 里的 `manifest.json`（没有包 / 读不出 = `None`）。
fn local_package_manifest(entry: &AvailablePlugin) -> Option<Manifest> {
    let path = local_package_path(entry)?;
    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut item = archive.by_name("manifest.json").ok()?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut item, &mut text).ok()?;
    Manifest::parse(&text).ok()
}

/// 从 `docs/<file>` 安装一个 ZIP 包到 `<exe>/plugins/<id>/`。
///
/// 解压到隐藏 staging，校验 manifest / 入口后再整目录 rename；失败不留半装状态。
///
/// **预留（m282 调用图确认无调用方）**：与 [`discover_available`] 配套，是「离线包」
/// 那条路的安装端；当前 UI 只走远程 `extensions::install::start`。登记见 `docs/待办.md §62`。
pub fn install_local(entry: &AvailablePlugin) -> Result<(), String> {
    let docs = crate::core::paths::docs_dir().ok_or("取不到 exe 目录，插件无处安装")?;
    let root = crate::core::paths::plugin_dir().ok_or("取不到 exe 目录，插件无处安装")?;
    let zip_path = docs.join(&entry.file);
    let bytes = std::fs::read(&zip_path)
        .map_err(|e| format!("读插件包 {} 失败：{e}", zip_path.display()))?;
    install_zip(&bytes, &root, &entry.id, &entry.version, false)
}

/// 安装已经取到内存里的包（远程下载线程用）。
pub(super) fn install_bytes(
    bytes: &[u8],
    entry: &AvailablePlugin,
    replace: bool,
) -> Result<(), String> {
    let root = crate::core::paths::plugin_dir().ok_or("取不到 exe 目录，插件无处安装")?;
    let result = install_zip(bytes, &root, &entry.id, &entry.version, replace);
    let event = crate::core::oplog::AuditEvent::PluginInstallFinished(
        crate::core::oplog::PluginInstallFinished {
            op_id: crate::platform::oplog::next_op_id(),
            plugin_id: entry.id.clone(),
            version: entry.version.clone(),
            upgrade: replace,
            succeeded: result.is_ok(),
            detail: result.as_ref().err().cloned(),
        },
    );
    if let Err(e) = crate::platform::oplog::append(&event) {
        log::warn!("[oplog] event={} verdict=degraded err={e}", event.name());
    }
    result
}

// ★ 2026-11-02：原先这里有个 `verify_package`，按清单的 `size` / `sha256` 校验整枚 ZIP。
// 两样都去掉了（用户口径：官方产物不需要指纹，识别一枚插件只认 `id` + `version`）——
// 插件包每改一个可读文件都要重算重传哈希，是发布链上最容易忘、忘了就报"大小不符"的一环。
// 包身份由 ZIP 结构本身兜住：必须有 `manifest.json`（读出来核 `id` / `protocol`），
// 目录名与 `id` 对不上就整包拒绝（见 `install_zip`）。

fn install_zip(
    bytes: &[u8],
    root: &Path,
    id: &str,
    expected_version: &str,
    replace: bool,
) -> Result<(), String> {
    const MAX_FILES: usize = 10_000;
    const MAX_TOTAL: u64 = 512 * 1024 * 1024;

    // AvailablePlugin 可由调用方直接构造，路径使用点不能只信清单解析期。
    crate::core::ext::validate_id(id)?;
    let dest = root.join(id);
    if dest.exists() && !replace {
        return Err(format!("插件已安装：{id}"));
    }
    std::fs::create_dir_all(root).map_err(|e| format!("创建 {} 失败：{e}", root.display()))?;
    let staging = root.join(format!(".installing-{id}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);

    let result = (|| {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| format!("ZIP 解析失败：{e}"))?;
        if archive.len() > MAX_FILES {
            return Err(format!("ZIP 文件项过多（{} > {MAX_FILES}）", archive.len()));
        }
        std::fs::create_dir_all(&staging)
            .map_err(|e| format!("创建 {} 失败：{e}", staging.display()))?;
        let mut total = 0u64;
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("读取 ZIP 第 {} 项失败：{e}", i + 1))?;
            let Some(rel) = entry.enclosed_name() else {
                return Err(format!("ZIP 第 {} 项路径越界", i + 1));
            };
            if entry.is_dir() {
                std::fs::create_dir_all(staging.join(rel))
                    .map_err(|e| format!("建目录失败：{e}"))?;
                continue;
            }
            total = total.saturating_add(entry.size());
            if total > MAX_TOTAL {
                return Err("插件包解压后超过 512 MiB".into());
            }
            let out = staging.join(rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("建目录失败：{e}"))?;
            }
            let mut f = std::fs::File::create(&out)
                .map_err(|e| format!("创建 {} 失败：{e}", out.display()))?;
            std::io::copy(&mut entry, &mut f).map_err(|e| format!("解压失败：{e}"))?;
        }
        let manifest = Manifest::from_dir(&staging)?;
        if manifest.id != id {
            return Err(format!("包内 id {} ≠ 清单 id {id}", manifest.id));
        }
        // 包身份 = id + version：镜像放错版本或本地回退拿到旧包时，在动 dest 之前整包拒绝。
        if !expected_version.is_empty() && manifest.version != expected_version {
            return Err(format!(
                "包内版本 {} ≠ 清单版本 {expected_version}",
                manifest.version
            ));
        }
        if !staging.join(&manifest.entry).is_file() {
            return Err(format!("包内缺少入口 {}", manifest.entry));
        }
        if dest.exists() {
            // 先读旧设置：**读不动就在这行中止**，此刻 dest / staging 都还没被碰过，
            // 用户装的是旧版还是新版都完好（旧写法是换完目录才发现搬不走，偏好直接没了）。
            let carried = settings::snapshot_for_upgrade(&dest, &staging)?;
            let backup = root.join(format!(".old-{id}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&backup);
            std::fs::rename(&dest, &backup).map_err(|e| format!("旧版插件占着目录：{e}"))?;
            if let Err(e) = std::fs::rename(&staging, &dest) {
                let _ = std::fs::rename(&backup, &dest);
                return Err(format!("更新 {id} 失败：{e}"));
            }
            match carried {
                Some(bytes) => {
                    if let Err(e) = settings::restore_settings(&dest, &bytes) {
                        // 升级已经成功、设置写不进去：留着备份目录（旧版 + 旧设置都在里面），
                        // 并把路径写进日志——这是"宁可留一份脏东西也不静默丢数据"的唯一一处。
                        log::warn!("{e}；旧版目录保留在 {}，可手动取回设置", backup.display());
                        return Ok(());
                    }
                    log::info!("插件 {id} 升级：旧设置区已保留");
                }
                None => {
                    // 此刻 `staging` 已经被 rename 成 `dest`，要查的是新目录。
                    if dest.join(settings::FILE_NAME).is_file() {
                        log::info!("插件 {id} 升级：包自带设置区，沿用新包的那份");
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&backup);
        } else {
            std::fs::rename(&staging, &dest).map_err(|e| format!("安装 {id} 失败：{e}"))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    } else {
        // 插件集变了：动态热键表要重新扫盘才能看见新插件。
        invalidate_installed_cache();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ext::{MIN_PROTOCOL_VERSION, PROTOCOL_VERSION};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = crate::core::paths::test_scratch_root().join(format!("rupix-ext-{tag}-{n}"));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("建临时目录");
        p
    }

    /// 一枚最小可安装的插件包（manifest + 入口）。三条安装用例共用一份，
    /// 免得"改 manifest 字段"时改了两处漏一处。
    fn ocr_package() -> Vec<u8> {
        use std::io::{Cursor, Write};
        use zip::write::SimpleFileOptions;
        let manifest = r#"{
            "schema":1,"id":"com.example.ocr","name":"OCR","version":"1.0.0",
            "protocol":1,"min_host":"0.0.1","kind":"command","entry":"x.exe",
            "capabilities":[],"platforms":["windows-x64"]
        }"#;
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zw.start_file("manifest.json", opts).expect("zip manifest");
            zw.write_all(manifest.as_bytes()).expect("write manifest");
            zw.start_file("x.exe", opts).expect("zip exe");
            zw.write_all(b"dummy").expect("write exe");
            zw.finish().expect("finish zip");
        }
        buf.into_inner()
    }

    fn write_ext(root: &Path, id: &str) {
        write_ext_at(root, id, id, "1.0.0");
    }

    /// 夹具的完整形状：目录名、自述 id、自述版本三者**可以不一致**——
    /// 裸短名 id（m162）之后"两枚同 id"变成随手可得的现场，这些组合必须被判定过。
    fn write_ext_at(root: &Path, dir_name: &str, id: &str, version: &str) {
        let dir = root.join(dir_name);
        fs::create_dir_all(&dir).expect("建扩展目录");
        let text = format!(
            r#"{{
                "schema":1,"id":"{id}","name":"{id}","version":"{version}","protocol":1,
                "min_host":"0.0.1","kind":"command","entry":"x.exe",
                "capabilities":["image.read"],"platforms":["windows-x64"]
            }}"#
        );
        fs::write(dir.join("manifest.json"), text).expect("写 manifest");
    }

    fn write_ext_with_action(root: &Path, id: &str, version: &str, action: &str) {
        let dir = root.join(id);
        fs::create_dir_all(&dir).expect("建扩展目录");
        let text = format!(
            r#"{{
                "schema":1,"id":"{id}","name":"{id}","version":"{version}","protocol":1,
                "min_host":"0.0.1","kind":"command","entry":"x.exe",
                "capabilities":["image.read"],"platforms":["windows-x64"],
                "actions":[{{"id":"{id}.{action}","version":1,"mode":"once",
                    "params":[],"inputs":[],"outputs":[]}}]
            }}"#
        );
        fs::write(dir.join("manifest.json"), text).expect("写 manifest");
    }

    /// 同 id 只列一版：版本更高的赢，另一份不进列表。
    ///
    /// ★ 这条不是"防撞名保险"，而是**列表必须有确定答案**：两枚同 id 落进 `plugins/` 时，
    /// 旧代码会并排给出两行、停用表一次命中两枚、热键注册两次（行为未定义）。
    #[test]
    fn same_id_plugins_are_arbitrated_to_the_higher_version() {
        let root = crate::core::paths::test_scratch_root().join("ext-dup-id");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        write_ext_at(&root, "aaa_old", "doodle", "1.0.0");
        write_ext_at(&root, "zzz_new", "doodle", "1.2.0");

        let found = discover_in(&root, &[], &[]);
        let listed: Vec<_> = found
            .iter()
            .map(|e| (e.manifest.id.clone(), e.manifest.version.clone()))
            .collect();
        assert_eq!(found.len(), 1, "同 id 必须只列一枚，实际列出 {listed:?}");
        assert_eq!(found[0].manifest.version, "1.2.0", "留下的要版本更高那一份");
        assert!(
            found[0].dir.ends_with("zzz_new"),
            "留下的必须是那份高版本的目录"
        );

        let _ = fs::remove_dir_all(&root);
    }

    /// 同 id 的两版分别带不同动作时，动作表必须跟着去重胜者走。
    /// 败者即使后解析，也不能把胜者的声明覆盖掉。
    #[test]
    fn declared_actions_follow_the_deduplicated_winner() {
        let sandbox = temp_root("ext-action-winner");
        let official = sandbox.join("official");
        let dev = sandbox.join("dev");
        fs::create_dir_all(&official).expect("official root");
        fs::create_dir_all(&dev).expect("dev root");
        write_ext_with_action(&official, "dup.pkg", "1.2.0", "winner");
        write_ext_with_action(&dev, "dup.pkg", "1.0.0", "loser");

        let found = discover_in_many(&[official, dev], &[], &[]);
        assert_eq!(found.len(), 1, "同 id 仍只保留一版");
        assert_eq!(found[0].manifest.version, "1.2.0");

        let ids: Vec<String> = crate::core::action::declared_actions("dup.pkg", None)
            .into_iter()
            .map(|spec| spec.id)
            .collect();
        assert_eq!(ids, vec!["dup.pkg.winner"], "动作表必须属于去重胜者");

        let _ = fs::remove_dir_all(&sandbox);
    }

    /// 版本也相同 ⇒ 取目录名字典序第一份：同一个目录必须永远给同一个答案，
    /// 不许跟着 `read_dir` 的顺序漂（否则用户每次看到的"是哪一枚"都可能不同）。
    #[test]
    fn duplicate_ids_with_equal_versions_are_picked_deterministically() {
        let root = crate::core::paths::test_scratch_root().join("ext-dup-equal");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        write_ext_at(&root, "aaa_first", "echo", "1.0.0");
        write_ext_at(&root, "bbb_second", "echo", "1.0.0");

        for round in 0..3 {
            let found = discover_in(&root, &[], &[]);
            assert_eq!(found.len(), 1, "第 {round} 轮：同 id 同版本也只列一枚");
            assert!(
                found[0].dir.ends_with("aaa_first"),
                "第 {round} 轮：取字典序第一份，实际 {}",
                found[0].dir.display()
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    /// 目录名与自述 id 不一致的那一枚**照常列出**（发现环节不因它丢插件），
    /// 只在日志里点名——代价说清楚：宿主按 id 找 `settings.json` 与卸载目标。
    /// 这条约定在插件仓是硬门禁（`tools/check_manifests.py` 断言目录名 == id）。
    #[test]
    fn dir_name_that_disagrees_with_the_id_is_still_listed() {
        let root = crate::core::paths::test_scratch_root().join("ext-dirname");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        write_ext_at(&root, "renamed_by_hand", "ocr", "1.0.0");

        let found = discover_in(&root, &[], &[]);
        assert_eq!(found.len(), 1, "目录名不合规不许把插件变没");
        assert_eq!(found[0].manifest.id, "ocr");

        let _ = fs::remove_dir_all(&root);
    }

    /// 可下载条目的兼容判据：协议走 `MIN..=MAX`，宿主走 `min_host`；
    /// 旧清单没有 `min_host` = 不限制（不能因为字段缺席就把老清单全灰掉）。
    #[test]
    fn available_compatibility_covers_protocol_and_host() {
        let mut p = AvailablePlugin {
            id: "a".into(),
            name: "A".into(),
            version: "1.0.0".into(),
            protocol: PROTOCOL_VERSION,
            min_host: String::new(),
            kind: Kind::Command,
            description: String::new(),
            file: "a.zip".into(),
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
        assert!(p.compatible(), "协议/宿主都满足");
        p.protocol = PROTOCOL_VERSION + 1;
        assert!(!p.compatible(), "高于宿主最新协议必须拒");
        p.protocol = MIN_PROTOCOL_VERSION;
        p.min_host = "99.0.0".into();
        assert!(!p.compatible(), "宿主版本不够必须拒");
        p.min_host.clear();
        assert!(p.compatible(), "旧清单没 min_host 不该被判死");
    }

    /// 旧索引没 `min_host` 时，用已安装 manifest 补齐——可下载与已安装两处才一致。
    #[test]
    fn enrich_min_host_from_installed_manifest() {
        let manifest = Manifest::parse(
            r#"{"schema":1,"id":"com.example.d","name":"D","version":"1.0.0",
                "protocol":1,"min_host":"0.2.0","kind":"editor","entry":"x.exe",
                "capabilities":[],"platforms":["windows-x64"]}"#,
        )
        .expect("manifest");
        let installed = vec![Extension {
            manifest,
            dir: std::path::PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: String::new(),
            package_name: String::new(),
            run_key: String::new(),
        }];
        let mut p = AvailablePlugin {
            id: "com.example.d".into(),
            name: "D".into(),
            version: "1.0.0".into(),
            protocol: 1,
            min_host: String::new(),
            kind: Kind::Editor,
            description: String::new(),
            file: "d.zip".into(),
            size: 1,
            capabilities: Vec::new(),
            released: String::new(),
            author: String::new(),
            license: String::new(),
            urls: std::collections::HashMap::new(),
            custom_url: String::new(),
            source_label: String::new(),
            installed: true,
        };
        enrich_from_local(std::slice::from_mut(&mut p), &installed);
        assert_eq!(p.min_host, "0.2.0");
        // 已有值不覆盖（索引是新的时候以索引为准）。
        p.min_host = "0.3.0".into();
        enrich_from_local(std::slice::from_mut(&mut p), &installed);
        assert_eq!(p.min_host, "0.3.0");
    }

    /// 离线包解析（安装回退 / 本地存在性 / min_host 补齐）只认真名 `<id>_<version>.zip`
    /// （kimi v1 P2-2）：解析侧照旧容忍旧格式条目（单项坏只跳过、不废整份），
    /// 但名字与条目 id/version 对不上的本地包一律不认，把"清单说 A、文件名是 B"
    /// 挡在安装动作之外；安装期 install_zip 还会按包内 manifest 复核 id/version。
    #[test]
    fn local_package_path_requires_canonical_name() {
        let entry = |file: &str| AvailablePlugin {
            id: "com.example.ocr".into(),
            name: "OCR".into(),
            version: "1.0.0".into(),
            protocol: 1,
            min_host: String::new(),
            kind: Kind::Command,
            description: String::new(),
            file: file.into(),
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
        assert!(
            local_package_path(&entry("com.example.ocr_1.0.0.zip")).is_some(),
            "规范名应给出本地包路径"
        );
        assert!(
            local_package_path(&entry("ocr-1.0.0.zip")).is_none(),
            "与身份对不上的文件名不认"
        );
        assert!(
            local_package_path(&entry("com.example.ocr_9.9.9.zip")).is_none(),
            "版本对不上的文件名不认"
        );
    }

    /// 「占用空间（解压后）」：目录递归求和；目录不存在返回 None。
    #[test]
    fn dir_size_sums_files_recursively() {
        let root = temp_root("dir-size");
        fs::write(root.join("a.bin"), vec![0u8; 10]).expect("写 a");
        fs::create_dir_all(root.join("sub")).expect("建子目录");
        fs::write(root.join("sub").join("b.bin"), vec![0u8; 20]).expect("写 b");
        assert_eq!(dir_size(&root), Some(30), "子目录里的文件也要算");
        assert_eq!(dir_size(&root.join("missing")), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// 造一枚带热键声明的扩展（纯内存，不落盘）。
    fn ext_with(id: &str, kind: &str, hotkey: &str) -> Extension {
        // 只有命令型允许 hotkey（解析期硬约束）：editor 夹具不再挂 hotkey。
        let hotkey_field = if kind == "command" {
            format!(r#","hotkey":"{hotkey}""#)
        } else {
            String::new()
        };
        let text = format!(
            r#"{{"schema":1,"id":"{id}","name":"{id}","version":"1.0.0","protocol":1,
                "min_host":"0.0.1","kind":"{kind}","entry":"x.exe",
                "capabilities":["image.read"],"platforms":["windows-x64"]{hotkey_field}}}"#
        );
        let manifest = Manifest::parse(&text).expect("manifest 应能解析");
        Extension {
            manifest,
            dir: PathBuf::new(),
            enabled: true,
            blocked: false,
            isolated: false,
            command_id: None,
            display_name: id.to_string(),
            package_name: id.to_string(),
            run_key: id.to_string(),
        }
    }

    /// schema 2 的一个包要展开成多条运行条目，run_key / 显示名 / 命令字段各归各。
    #[test]
    fn schema2_manifest_expands_into_one_extension_per_command() {
        let text = r#"{
            "schema": 2, "id": "analyze", "name": "图片分析",
            "version": "1.0.0", "protocol": 2, "min_host": "0.4.0",
            "platforms": ["windows-x64"],
            "commands": [
                {"id": "checkup", "name": "体检", "kind": "command",
                 "entry": "checkup.exe", "capabilities": ["image.read"]},
                {"id": "channels", "name": "调色", "kind": "editor",
                 "entry": "channels.exe", "capabilities": ["image.read", "image.write"]}
            ]
        }"#;
        let m = Manifest::parse(text).expect("schema 2");
        let list = expand_manifest(m, PathBuf::from("plugins/analyze"), true, false, false);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].run_key, "analyze:checkup");
        assert_eq!(list[0].command_id.as_deref(), Some("checkup"));
        assert_eq!(list[0].display_name, "图片分析 · 体检");
        assert_eq!(list[0].manifest.kind, Kind::Command);
        assert_eq!(list[1].run_key, "analyze:channels");
        assert_eq!(list[1].manifest.kind, Kind::Editor);
        assert!(list[1].manifest.has_capability(Capability::ImageWrite));
    }

    /// 动态热键的裁决：内置优先、插件间先来先得、不可用的插件不进表。
    #[test]
    fn hotkey_table_applies_the_conflict_rules() {
        let builtins = Hotkeys::default();
        // `R` 是 Rotate 的出厂键位 → 插件抢不走。
        let clash = ext_with("com.example.a", "command", "R");
        // 没人占的键 → 生效。
        let ok = ext_with("com.example.b", "command", "Ctrl+Shift+O");
        let list = vec![clash, ok];
        let table = build_hotkey_table(&list, &builtins);
        assert_eq!(table.entries.len(), 1, "只有不冲突的那条该进表");
        assert_eq!(table.entries[0].plugin_id, "com.example.b");

        // 两个插件抢同一把键：先来先得（列表序 = 插件 id 序）。
        let first = ext_with("com.example.a", "command", "Ctrl+Shift+I");
        let second = ext_with("com.example.b", "command", "Ctrl+Shift+I");
        let table = build_hotkey_table(&[first, second], &builtins);
        assert_eq!(table.entries.len(), 1);
        assert_eq!(table.entries[0].plugin_id, "com.example.a");

        // 停用 / 隔离 / min_host 不满足 / 非命令型：热键都不生效。
        let mut disabled = ext_with("com.example.c", "command", "Ctrl+Shift+P");
        disabled.enabled = false;
        let mut isolated = ext_with("com.example.d", "command", "Ctrl+Shift+Q");
        isolated.isolated = true;
        let mut blocked = ext_with("com.example.e", "command", "Ctrl+Shift+R");
        blocked.blocked = true;
        let editor = ext_with("com.example.f", "editor", "Ctrl+Shift+S");
        let table = build_hotkey_table(&[disabled, isolated, blocked, editor], &builtins);
        assert!(
            table.entries.is_empty(),
            "不可用的插件不该带热键进表：{:?}",
            table.entries
        );
    }

    /// 动态热键表：按下声明的那把键要能找回插件。
    #[test]
    fn hotkey_table_matches_the_declared_key() {
        let builtins = Hotkeys::default();
        let list = vec![ext_with("com.example.ocr", "command", "Ctrl+Shift+O")];
        let table = build_hotkey_table(&list, &builtins);
        let hit = table
            .match_plugin(&KeyInput {
                key: crate::core::hotkey::VKey::Char('O'),
                ctrl: true,
                alt: false,
                shift: true,
                win: false,
            })
            .expect("应命中动态热键");
        assert_eq!(hit.plugin_id, "com.example.ocr");
    }

    #[test]
    fn discovers_valid_and_skips_bad() {
        let root = temp_root("discover");
        write_ext(&root, "com.example.ocr");
        write_ext(&root, "com.example.doodle");
        let bad = root.join("bad");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("manifest.json"), "{not json").unwrap();

        let list = discover_in(&root, &[], &[]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].manifest.id, "com.example.doodle");
        assert!(list[0].enabled);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn audit_catalog_rejects_bad_ids_before_other_fields() {
        for id in [
            "",
            "ab",
            "..",
            "../sentinel",
            "a/b",
            "a\\b",
            "C:bad",
            " bad",
            "插件",
        ] {
            let quoted = id.replace('\\', "\\\\");
            let text = format!(
                r#"[{{"id":"{quoted}","name":"P","version":"1.0.0","protocol":1,"kind":"command","file":"p.zip"}}]"#
            );
            // 单项坏只跳过、不废整份（与解码器清单同口径）：坏 id 不应产出条目。
            assert!(
                parse_catalog(&text, &[]).expect("整份仍可解析").is_empty(),
                "bad id accepted: {id:?}"
            );
            let incomplete = format!(r#"[{{"id":"{quoted}"}}]"#);
            assert!(
                parse_catalog(&incomplete, &[])
                    .expect("单项残缺也要能解析")
                    .is_empty(),
                "残缺项不该产出条目"
            );
        }
        let long = "a".repeat(65);
        assert!(
            parse_catalog(&format!(r#"[{{"id":"{long}"}}]"#), &[])
                .expect("整份仍可解析")
                .is_empty(),
            "超长 id 不该产出条目"
        );
    }

    #[test]
    fn audit_install_rejects_bad_ids_before_filesystem() {
        let sandbox = temp_root("audit-id");
        let root = sandbox.join("plugins");
        fs::create_dir(&root).expect("plugins");
        let sentinel = sandbox.join("sentinel");
        fs::create_dir(&sentinel).expect("sentinel");
        fs::write(sentinel.join("keep"), b"untouched").expect("sentinel contents");
        // Only fabricated paths under this sandbox: even the unfixed code cannot touch user data.
        let absolute = sentinel.to_string_lossy().into_owned();
        let mut results = Vec::new();
        for id in ["../sentinel", "..\\sentinel", absolute.as_str(), "ab", ""] {
            for replace in [false, true] {
                results.push(install_zip(b"not a zip", &root, id, "1.0.0", replace));
            }
        }
        let missing = sandbox.join("not-created");
        results.push(install_zip(
            b"not a zip",
            &missing,
            "../sentinel",
            "1.0.0",
            true,
        ));
        let untouched = fs::read(sentinel.join("keep"));
        let created = missing.exists();
        fs::remove_dir_all(&sandbox).expect("cleanup own sandbox");
        for result in results {
            let err = result.expect_err("bad id must fail");
            // 判据是"没走到 ZIP / 目录那一步"（文案措辞不算判据）：
            // 真往下走只会报解析或"已安装"，那说明坏 id 被放过了。
            assert!(
                !err.contains("ZIP") && !err.contains("已安装"),
                "must reject id before path/ZIP operations: {err}"
            );
        }
        assert!(!created, "invalid id must not create the installation root");
        assert_eq!(untouched.expect("sentinel remains"), b"untouched");
    }

    #[test]
    fn catalog_marks_already_installed_ids() {
        let text = r#"[
            {"id":"com.example.ocr","name":"OCR","version":"1.0.0","protocol":1,
             "kind":"command","file":"com.example.ocr_1.0.0.zip",
             "capabilities":["image.read"]},
            {"id":"com.example.doodle","name":"Doodle","version":"1.0.0","protocol":1,
             "kind":"editor","file":"com.example.doodle_1.0.0.zip"}
        ]"#;
        let list = parse_catalog(text, &["com.example.ocr".to_string()]).expect("catalog");
        assert_eq!(list.len(), 2);
        let ocr = list
            .iter()
            .find(|p| p.id == "com.example.ocr")
            .expect("ocr");
        let doodle = list
            .iter()
            .find(|p| p.id == "com.example.doodle")
            .expect("doodle");
        assert!(ocr.installed);
        assert!(!doodle.installed);
    }

    #[test]
    fn catalog_reads_remote_metadata_and_per_source_urls() {
        let gitee =
            "https://gitee.com/qiuzongman/RuPix-Plugins/releases/download/a_1.0.0/a_1.0.0.zip";
        let github =
            "https://github.com/zongmanqiu/RuPix-Plugins/releases/download/a_1.0.0/a_1.0.0.zip";
        let text = format!(
            r#"[{{"id":"com.example.a","name":"A","version":"1.0.0","protocol":1,"kind":"command",
                 "file":"a_1.0.0.zip","size":3,"released":"2026-10-28","author":"A",
                 "license":"MIT","gitee":"{gitee}","github":"{github}"}}]"#
        );
        let list = parse_catalog(&text, &[]).expect("catalog");
        let e = &list[0];
        assert_eq!(e.released, "2026-10-28");
        assert_eq!(e.author, "A");
        assert_eq!(e.license, "MIT");
        assert_eq!(
            e.download_url(crate::core::config::SourceId::Gitee),
            Some(gitee)
        );
        assert_eq!(
            e.download_url(crate::core::config::SourceId::Github),
            Some(github)
        );
    }

    /// 旧清单里残留的 `sha256` / `size` **必须被无声忽略**（2026-11-02 用户口径：插件也不校验
    /// 哈希，只认 `id` + `version`）。线上清单改不了，老格式必须读得动。
    #[test]
    fn legacy_sha256_key_in_plugin_manifest_is_ignored() {
        let text = r#"[
          {
            "id": "com.example.ocr",
            "name": "OCR",
            "version": "1.0.0",
            "protocol": 1,
            "kind": "command",
            "file": "ocr-1.0.0.zip",
            "size": 4096,
            "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "capabilities": [],
            "gitee": "https://example.com/ocr-1.0.0.zip"
          }
        ]"#;
        let list = parse_catalog(text, &[]).expect("多一个 sha256 键不该让整份清单作废");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "com.example.ocr");
    }

    #[test]
    fn install_zip_extracts_and_rejects_duplicate() {
        let pkg = ocr_package();
        let plugins = temp_root("plugins");
        install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", false).expect("install");
        assert!(plugins.join("com.example.ocr/manifest.json").is_file());
        assert!(install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", false).is_err());
        install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", true).expect("update");
        let _ = fs::remove_dir_all(&plugins);
    }

    #[test]
    fn install_zip_rejects_version_mismatch_before_touching_dest() {
        let pkg = ocr_package();
        let plugins = temp_root("plugins_version");
        install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", false).expect("install 1.0.0");
        let err = install_zip(&pkg, &plugins, "com.example.ocr", "2.0.0", true)
            .expect_err("包内 1.0.0 不能冒充 2.0.0");
        assert!(err.contains("版本"), "{err}");
        let manifest = fs::read_to_string(plugins.join("com.example.ocr/manifest.json"))
            .expect("旧目录必须原封不动");
        assert!(manifest.contains("\"version\":\"1.0.0\""));
        let _ = fs::remove_dir_all(&plugins);
    }

    /// 升级不能把插件的设置区冲掉——升级是常规操作，不是事故。
    #[test]
    fn upgrade_keeps_plugin_settings() {
        let pkg = ocr_package();
        let plugins = temp_root("plugins_upgrade");
        install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", false).expect("install");
        // 用户用了一阵，攒下偏好。
        let settings = plugins.join("com.example.ocr/settings.json");
        fs::write(&settings, b"{\"lang\":\"chi_sim\"}").expect("写设置");
        // 升级。
        install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", true).expect("update");
        let kept = fs::read_to_string(&settings).expect("升级后设置区还在");
        assert!(kept.contains("chi_sim"), "升级把用户的偏好冲掉了：{kept}");
        // 备份 / staging 目录必须清干净：留着会被当成第二枚已安装插件扫出来。
        let leftovers: Vec<String> = fs::read_dir(&plugins)
            .expect("读 plugins")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(".old-") || n.starts_with(".installing-"))
            .collect();
        assert!(leftovers.is_empty(), "升级留下脏目录：{leftovers:?}");
        let _ = fs::remove_dir_all(&plugins);
    }

    /// 旧设置**读不动**时，升级必须在动任何目录之前就放弃：旧版与旧偏好都得原封不动。
    ///
    /// 旧写法是换完目录才复制设置，复制失败只 warn、随后把备份目录删掉
    /// ⇒ 用户升一次插件偏好全丢，且没有任何地方能找回。这条用例钉的是"先读后动"的顺序。
    #[cfg(windows)]
    #[test]
    fn unreadable_old_settings_aborts_upgrade_without_touching_anything() {
        use std::os::windows::fs::OpenOptionsExt;
        let pkg = ocr_package();
        let plugins = temp_root("plugins_locked");
        install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", false).expect("install");
        let dir = plugins.join("com.example.ocr");
        let settings = dir.join("settings.json");
        fs::write(&settings, b"{\"lang\":\"chi_sim\"}").expect("写设置");
        // share_mode(0)：之后任何一次 open 这个文件都会撞 ERROR_SHARING_VIOLATION。
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&settings)
            .expect("独占句柄");
        let err = install_zip(&pkg, &plugins, "com.example.ocr", "1.0.0", true)
            .expect_err("旧设置读不动时必须放弃升级");
        drop(held);
        assert!(err.contains("设置区"), "要说清是哪一步读不动：{err}");
        // 中止发生在 rename 之前：旧版目录与旧偏好原封不动。
        assert!(dir.join("manifest.json").is_file(), "旧版目录被动过");
        assert_eq!(
            fs::read_to_string(&settings).expect("旧设置必须还在"),
            "{\"lang\":\"chi_sim\"}"
        );
        let _ = fs::remove_dir_all(&plugins);
    }

    #[test]
    fn disabled_list_is_respected() {
        let root = temp_root("disabled");
        write_ext(&root, "com.example.ocr");
        let list = discover_in(&root, &["com.example.ocr".to_string()], &[]);
        assert_eq!(list.len(), 1);
        assert!(!list[0].enabled);
        assert!(!is_enabled(
            "com.example.ocr",
            &["com.example.ocr".to_string()]
        ));
        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn vacate_clears_the_previous_host_action_with_the_same_key() {
        // 用户 2026-10-31 口径：新绑的键 = 唯一持有者，旧的自动变空。
        use crate::core::hotkey::{Action, Hotkey};
        let mut cfg = crate::core::config::Config::default();
        let f4 = Hotkey::from_spec("F4").expect("F4 是合法键串");
        cfg.hotkeys.set_binding(Action::Next, f4);
        assert!(
            cfg.hotkeys.bindings[Action::Next.index()].contains(&f4),
            "前置条件：Next 已绑 F4"
        );
        super::vacate_hotkey(&mut cfg, &f4, None);
        assert!(
            !cfg.hotkeys.bindings[Action::Next.index()].contains(&f4),
            "同键的动作必须被清空"
        );
    }
    #[test]
    fn binding_a_host_action_keeps_the_key_it_just_bound() {
        // 顺序钉：先清后绑。反了的话这里会读到空表（"F4 绑不上"）。
        use crate::core::hotkey::{Action, Hotkey};
        let mut cfg = crate::core::config::Config::default();
        let f4 = Hotkey::from_spec("F4").expect("F4 是合法键串");
        super::bind_host_action(&mut cfg, Action::Next, f4);
        assert!(
            cfg.hotkeys.bindings[Action::Next.index()].contains(&f4),
            "刚绑上的键不许被自己的清场逻辑抹掉"
        );
    }
}
