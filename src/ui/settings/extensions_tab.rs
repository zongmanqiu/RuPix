//! 插件的已安装正文、只读运行记录·自检与账本查询。
//!
//! - 已安装：扫描 `<exe>/plugins/*/manifest.json`，开关写 `extensions_disabled`。
//! - 运行记录·自检：只读最近账本摘要，64 KiB 有界尾部读取，不写盘、不联网。
//! - 迁出：「可下载」正文在「下载」页。
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::*;
use crate::core::ext::Capability;
use crate::extensions::remote::{self, InstallState};
use crate::extensions::{self, AvailablePlugin, Extension};

/// 设置页只读自检展示的最近账本条数，与 `--self-check` 同一口径。
const AUDIT_RECENT_LIMIT: usize = 20;
/// 每枚账本文件在 UI 线程只读末尾这么多字节，避免大账本整文件扫盘卡 UI。
const AUDIT_TAIL_BYTES: u64 = 64 * 1024;

/// 插件页的全部信号。作为一个整体挂在 [`Handles`] 上，窗口定时器只碰这一处。
#[derive(Clone, Copy)]
pub struct PluginUi {
    pub installed: Signal<Vec<Extension>>,
    pub available: Signal<Vec<AvailablePlugin>>,
    pub installed_filter: Signal<String>,
    pub available_filter: Signal<String>,
    pub installed_view: Signal<Vec<Extension>>,
    pub available_view: Signal<Vec<AvailablePlugin>>,
    pub installed_count: Signal<String>,
    pub available_count: Signal<String>,
    /// F-04 只读自检：账本状态（`正常` / `降级` / `读取失败`）。
    pub audit_status: Signal<String>,
    /// 账本不可用原因；正常时为空。只读展示，不提供修复按钮。
    pub audit_reason: Signal<String>,
    /// 最近已提交账本行的只读摘要（最多 20 条）。
    pub audit_rows: Signal<Vec<String>>,
    pub source: Signal<usize>,
    pub state: Signal<String>,
    pub status: Signal<String>,
    pub progress: Signal<Option<(String, u8)>>,
}

impl PluginUi {
    pub fn new(config: &Config) -> Self {
        let installed = signal(Vec::new());
        let available = signal(Vec::new());
        let installed_filter = signal(String::new());
        let available_filter = signal(String::new());
        let installed_view = installed_filter.map(move |q| filter_installed(&installed.get(), q));
        let available_view = available_filter.map(move |q| filter_available(&available.get(), q));
        let installed_count =
            installed_view.map(move |v| count_label(v.len(), installed.get().len(), "插件"));
        let available_count =
            available_view.map(move |v| count_label(v.len(), available.get().len(), "可下载"));
        let state = signal(String::new());
        let status = available_filter.map(move |q| {
            let base = state.get();
            let is_summary = base.chars().next().is_some_and(|c| c.is_ascii_digit());
            if q.trim().is_empty() || !is_summary {
                base
            } else {
                let n = filter_available(&available.get(), q).len();
                format!("{base} · 匹配 {n} 个")
            }
        });
        let ui = Self {
            installed,
            available,
            installed_filter,
            available_filter,
            installed_view,
            available_view,
            installed_count,
            available_count,
            audit_status: signal(String::new()),
            audit_reason: signal(String::new()),
            audit_rows: signal(Vec::new()),
            source: signal(config.download_source.ui_index()),
            state,
            status,
            progress: signal(None),
        };
        ui.reload_config(config);
        ui
    }

    /// 刷新只读运行记录。只调用账本公开查询入口，不写盘、不改授权、不联网。
    pub fn reload_audit(&self) {
        match recent_audit_tail(AUDIT_RECENT_LIMIT) {
            Ok(rows) => {
                let reason = crate::platform::oplog::degraded_reason().unwrap_or_default();
                self.audit_status.set(
                    if reason.is_empty() {
                        "正常"
                    } else {
                        "降级"
                    }
                    .into(),
                );
                self.audit_reason.set(reason);
                self.audit_rows
                    .set(rows.iter().map(|line| audit_summary(line)).collect());
            }
            Err(e) => {
                self.audit_status.set("读取失败".into());
                self.audit_reason.set(e);
                self.audit_rows.set(Vec::new());
            }
        }
    }

    /// 重新扫描已安装目录并读本地清单。**不联网**。
    ///
    /// ★ 进门先让缓存失效：`load_installed` 走的是带缓存的 `installed()`，不失效就等于
    /// "重扫"了同一份旧快照——卸载完那一行还挂着、装完看不到新行，都得靠关窗重开。
    pub fn reload(&self, config: &Rc<RefCell<Config>>) {
        extensions::invalidate_installed_cache();
        let installed = load_installed(&config.borrow());
        self.installed.set(installed.clone());
        match remote::load_available(&config.borrow(), &installed) {
            Ok(mut list) => {
                mark_installed(&mut list, &installed);
                extensions::enrich_from_local(&mut list, &installed);
                self.available.set(list);
                self.recompute_state();
            }
            Err(e) => {
                self.set_state(e);
                self.available.set(Vec::new());
            }
        }
        self.bump();
    }

    fn reload_config(&self, config: &Config) {
        let installed = load_installed(config);
        self.installed.set(installed.clone());
        match remote::load_available(config, &installed) {
            Ok(mut list) => {
                mark_installed(&mut list, &installed);
                extensions::enrich_from_local(&mut list, &installed);
                self.available.set(list);
                self.recompute_state();
            }
            Err(e) => self.set_state(e),
        }
        self.bump();
    }

    /// 当前内存清单的摘要（切来源 / 安装完成后重算）。
    pub fn recompute_state(&self) {
        // 没有清单时别把「清单异常，请「刷新」」覆盖成「0 个可下载」：状态行是用户
        // 唯一的排障入口（与解码器卡同一条守卫，M51）。
        if self.available.get().is_empty() {
            self.bump();
            return;
        }
        let src = SourceId::from_ui_index(self.source.get());
        let state = summary(&self.available.get(), &self.installed.get(), src);
        self.set_state(state);
    }

    /// 起后台刷新；结果由设置窗 250 ms 定时器经 [`Self::poll`] 取走。
    pub fn refresh(&self, config: &Config) {
        let src = config.download_source;
        self.source.set(src.ui_index());
        match remote::start_refresh_for(config) {
            Ok(()) => self.set_state("更新中…".to_string()),
            Err(e) => {
                log::warn!("插件清单更新未能开始：{e}");
                self.set_state(e.ui_text().to_string());
            }
        }
    }

    /// 设置窗定时器只看刷新结果和下载进度；安装收尾不依赖窗口寿命。
    pub fn poll(&self) -> bool {
        let mut changed = false;
        if let Some(out) = remote::poll_refresh() {
            changed = true;
            match out.result {
                Ok(mut list) => {
                    let installed = self.installed.get();
                    mark_installed(&mut list, &installed);
                    extensions::enrich_from_local(&mut list, &installed);
                    self.available.set(list);
                    self.bump();
                    let base = summary(
                        &self.available.get(),
                        &self.installed.get(),
                        SourceId::from_ui_index(self.source.get()),
                    );
                    self.set_state(format!("{base} · 已更新"));
                    log::info!("插件清单已从 {} 刷新", out.src.label());
                }
                Err(e) => {
                    log::warn!("插件清单刷新失败（{}）：{e}", out.src.label());
                    self.set_state(remote::catalog_error_text().to_string());
                }
            }
        }
        if let Some(p) = extensions::install::progress() {
            let pct = p.percent();
            let item = (p.id, pct);
            if self.progress.get() != Some(item.clone()) {
                self.progress.set(Some(item));
                changed = true;
            }
        } else if self.progress.get().is_some() {
            self.progress.set(None);
            changed = true;
        }
        changed
    }

    /// 切来源只换地址列，不联网；重画按钮即可。
    pub fn source_changed(&self) {
        self.bump();
        self.recompute_state();
    }

    fn set_state(&self, text: String) {
        self.state.set(text);
        let q = self.available_filter.get();
        self.available_filter.set(q);
    }

    fn bump(&self) {
        let q = self.installed_filter.get();
        self.installed_filter.set(q);
        let q = self.available_filter.get();
        self.available_filter.set(q);
    }
}

pub(super) fn plugin_install_done(
    config: &Rc<RefCell<Config>>,
    ui: Option<PluginUi>,
    out: extensions::install::Outcome,
) {
    if let Some(ui) = ui {
        ui.progress.set(None);
    }
    match out.result {
        Ok(()) => {
            {
                let mut c = config.borrow_mut();
                c.extensions_disabled.retain(|x| x != &out.id);
            }
            crate::core::config::mark_dirty();
            // 统一的底层刷新：插件缓存失效（下面的 reload 才会读盘），顺带让解码线程重扫。
            // 插件不改变"谁能解哪个后缀"，所以不碰两张解码器卡的信号——那是解码器安装的事。
            super::refresh_catalogs();
            if let Some(ui) = ui {
                ui.reload(config);
            }
            log::info!("已安装插件「{}」", out.name);
            super::push_notice(format!("已安装插件：{}", out.name), false);
        }
        Err(msg) => {
            log::warn!("插件下载失败（{}）：{msg}", out.id);
            if let Some(ui) = ui {
                ui.set_state("下载失败".to_string());
            }
            super::push_notice("下载失败".to_string(), true);
        }
    }
}

fn mark_installed(list: &mut [AvailablePlugin], installed: &[Extension]) {
    for e in list {
        e.mark_installed(&installed_ids(installed));
    }
}

/// 只读运行记录·自检正文：账本状态、原因与最近摘要。
///
/// 「刷新」放在正文首行右侧（与「已安装插件」卡里的按钮同一条节奏），
/// 标题条只留折叠箭头——折叠时按钮随正文一起收起。
pub fn diagnostics_body(ui: PluginUi) -> Element {
    Element::col()
        .fill()
        .spacing(0)
        .child(
            Element::row()
                .fill()
                .height(ROW_H)
                .cross(Align::Center)
                .spacing(8)
                .padding_xy(16, 0)
                .child(
                    Element::label_signal(ui.audit_status.map(|s| {
                        if s.is_empty() {
                            "自检：尚未读取".to_string()
                        } else {
                            format!("自检：账本{s}")
                        }
                    }))
                    .font_size(SIZE_BODY)
                    .fg(to_color(TEXT_ACCENT))
                    .weight(1.0)
                    .max_lines(1)
                    .truncate(Truncate::End),
                )
                .child(btn("刷新").on_click({
                    move |ctx: &mut EventCtx| {
                        ui.reload_audit();
                        ctx.mark_dirty();
                    }
                })),
        )
        .child(
            Element::row()
                .fill()
                .height(ROW_H)
                .cross(Align::Center)
                .padding_xy(16, 0)
                .child(
                    Element::label_signal(ui.audit_reason)
                        .font_size(SIZE_BODY)
                        .fg(to_color(TEXT_SECONDARY))
                        .weight(1.0)
                        .max_lines(1)
                        .truncate(Truncate::End),
                )
                .visible_when(move || !ui.audit_reason.get().is_empty()),
        )
        .child(Element::host_signal(ui.audit_rows, |text: String| {
            Element::label(text)
                .font_size(SIZE_BODY)
                .fg(to_color(TEXT))
                .width_match()
                .max_lines(1)
                .truncate(Truncate::End)
                .padding_xy(16, 0)
                .height(ROW_H)
        }))
        .child(
            Element::row()
                .cross(Align::Center)
                .height(ROW_H)
                .padding_xy(16, 0)
                .child(
                    Element::label("（还没有已提交记录）")
                        .font_size(SIZE_BODY)
                        .fg(to_color(TEXT_SECONDARY)),
                )
                .visible_when(move || {
                    ui.audit_rows.get().is_empty() && ui.audit_status.get() != "读取失败"
                }),
        )
}

/// 已安装视图只认包身份：一包一行，不把 schema 2 的每个命令画成同名插件。
fn load_installed(config: &Config) -> Vec<Extension> {
    extensions::dedup_packages(extensions::discover_configured(config))
}

fn installed_ids(installed: &[Extension]) -> Vec<String> {
    installed.iter().map(|e| e.manifest.id.clone()).collect()
}

pub fn installed_body(config: &Rc<RefCell<Config>>, ui: PluginUi) -> Element {
    let refresh = {
        let config = config.clone();
        move |ctx: &mut EventCtx| {
            ui.reload(&config);
            ctx.mark_dirty();
        }
    };
    let open_dir = |ctx: &mut EventCtx| match extensions::open_plugin_dir() {
        Ok(()) => {}
        Err(e) => ctx.toast_err(e),
    };
    let rows = Element::host_signal(ui.installed_view, {
        let config = config.clone();
        move |ext: Extension| {
            // m363 / E14：登记动态行到全局搜索索引（已安装插件名）。
            super::search_index::register_dynamic(
                ext.manifest.name.clone(),
                TAB_EXTENSIONS,
                "plugins.installed",
                1,
            );
            installed_row(ext, config.clone(), ui)
        }
    });

    Element::col()
        .fill()
        .spacing(0)
        .child(
            Element::row()
                .fill()
                .height(ROW_H)
                .cross(Align::Center)
                .padding_xy(16, 0)
                .child(
                    search_box(ui.installed_filter, "搜索名称或后缀")
                        .width_match()
                        .height(CONTROL_H),
                ),
        )
        .child(Element::leaf().height(GAP))
        .child(
            Element::row()
                .fill()
                .spacing(8)
                .cross(Align::Center)
                .height(ROW_H)
                .padding_xy(16, 0)
                .child(
                    Element::label_signal(ui.installed_count)
                        .font_size(SIZE_BODY)
                        .fg(to_color(TEXT_ACCENT))
                        .weight(1.0)
                        .max_lines(1)
                        .truncate(Truncate::End),
                )
                .child(btn("文件夹").on_click(open_dir))
                .child(btn("刷新").on_click(refresh)),
        )
        .child(Element::leaf().height(GAP))
        .child(rows)
        .child(
            Element::row()
                .cross(Align::Center)
                .height(ROW_H)
                .padding_xy(16, 0)
                .child(
                    Element::label("（没有匹配的插件）")
                        .font_size(SIZE_BODY)
                        .fg(to_color(TEXT_SECONDARY)),
                )
                .visible_when(move || {
                    !ui.installed_filter.get().trim().is_empty()
                        && ui.installed_view.get().is_empty()
                        && !ui.installed.get().is_empty()
                }),
        )
        .child(
            Element::row()
                .cross(Align::Center)
                .height(ROW_H)
                .padding_xy(16, 0)
                .child(
                    Element::label("（没有已安装插件）")
                        .font_size(SIZE_BODY)
                        .fg(to_color(TEXT_SECONDARY)),
                )
                .visible_when(move || ui.installed.get().is_empty()),
        )
}

fn installed_row(ext: Extension, config: Rc<RefCell<Config>>, ui: PluginUi) -> Element {
    // 从配置算初值：停用后行因搜索/刷新重建时，旧快照会把开关画回「开」（M50）。
    let enabled = signal(
        !config
            .borrow()
            .extensions_disabled
            .iter()
            .any(|x| x == &ext.manifest.id),
    );
    let show_info = {
        let ext = ext.clone();
        let config = config.clone();
        move |ctx: &mut EventCtx| open_installed_info(ctx, ext.clone(), ui, config.clone())
    };
    // 2026-10-29 用户口径：齿轮放在「!」**左侧**——「!」才能和「可下载」行同一条竖线。
    let mut info = Element::row().spacing(6).cross(Align::Center);
    if let Some(gear) = settings_gear(&ext, config.clone()) {
        info = info.child(gear);
    }
    info = info.child(info_btn().on_click(show_info));
    let dev_source = {
        let cfg = config.borrow();
        extensions::dev::source_label(&cfg, &ext)
    };
    let name = match dev_source {
        Some(source) => format!("{} · 本地开发（{source}）", ext.manifest.name),
        None => ext.manifest.name.clone(),
    };
    let version = ext.manifest.version.clone();
    row_shell(
        &name,
        &version,
        info,
        action_slot(enable_switch(&ext, config, enabled)),
    )
}

/// 行尾那颗「!」按钮（详情窗）。盒子钉死成 `ICON_BTN_W/H`——它是两颗小按钮的**标尺**，
/// 齿轮按它来（见 `ICON_BTN_W`）。两张卡（「已安装」/「可下载」）共用这一颗。
fn info_btn() -> Element {
    btn("!").width(ICON_BTN_W).height(ICON_BTN_H)
}

/// 设置齿轮按钮：Segoe MDL2 的设置字形（PUA 码位 U+E713）。
///
/// 盒子与 [`info_btn`] 同款——图标字形天然比正文字形宽一圈，不钉死就会宽出 9 px、
/// 矮 4 px（2026-11-05 用户报障）。图标在框里居中（windui 按钮居中画）。
fn gear_btn() -> Element {
    btn("\u{E713}")
        .font_family(FAMILY_ICON)
        .width(ICON_BTN_W)
        .height(ICON_BTN_H)
}

/// 设置齿轮（仅 `settings_ui` 插件）。判据只看"现在能不能开"：停用 / 隔离 /
/// 宿主版本不足都置灰；悬停提示由该行「!」详情窗回答。
fn settings_gear(ext: &Extension, config: Rc<RefCell<Config>>) -> Option<Element> {
    // 两条路：声明了 `settings` schema ⇒ 宿主自己渲染一扇设置窗（[`crate::ui::plugin_settings`]）；
    // 只有 `settings_ui` 的老插件 ⇒ 仍以 `action=settings` 拉起插件、由插件画自己的界面。
    //
    // ★ 齿轮是**底层设置**的入口，不是运行参数窗。实时参数型插件（声明 `preview`）的
    //   六条滑块归运行时那一扇，齿轮只留"非参数项"（快捷键之类）；一项都不剩就不给
    //   齿轮——2026-11-06 用户实测「点齿轮出来的居然是数值调整窗口」，那是把两扇窗
    //   合并成同一份渲染的后果。
    let has_schema = ext.manifest.has_settings_beyond_live();
    if !ext.manifest.settings_ui && !has_schema {
        return None;
    }
    let usable = ext.enabled && !ext.isolated && !ext.blocked;
    let has_settings = has_schema;
    let ext = ext.clone();
    let b = gear_btn().disabled(!usable);
    let cfg_gear = config;
    Some(if usable {
        b.on_click(move |ctx: &mut EventCtx| {
            if has_settings {
                super::super::plugin_settings::show(ctx, &ext, &cfg_gear);
                return;
            }
            match extensions::start_settings(ext.clone()) {
                // 窗口是插件自己开的，屏幕上看得见，不弹提示。
                Ok(()) => {}
                Err(e) => ctx.toast_err(e),
            }
        })
    } else {
        b
    })
}

/// 启停开关（行尾动作槽里的那一颗）。
fn enable_switch(ext: &Extension, config: Rc<RefCell<Config>>, enabled: Signal<bool>) -> Element {
    let id = ext.manifest.id.clone();
    let change = move |on: bool| {
        let mut c = config.borrow_mut();
        if on {
            c.extensions_disabled.retain(|x| x != &id);
        } else if !c.extensions_disabled.iter().any(|x| x == &id) {
            c.extensions_disabled.push(id.clone());
        }
        crate::core::config::mark_dirty();
        // 启停变了：动态热键表（停用的插件热键不生效）要重新算。
        extensions::invalidate_installed_cache();
        log::info!("插件「{id}」已{}", if on { "启用" } else { "停用" });
    };
    Element::switch(enabled).on_switch_change(move |_ctx, on| change(on))
}

/// 已安装 / 可下载两张卡共用的插件信息字段（2026-10-29 用户裁定）：
/// 名称 / 标识 / 版本 / 协议版本 / 需要宿主 / 作者 / 许可证 / 发行时间 / 说明 / 大小 / 能力声明。
///
/// ★ 两窗**同源同序**：以前各写一份，结果同一枚插件在两处显示的字段都不一样。
///   字段只在本结构 + [`plugin_info_rows`] 定义一次。
#[derive(Clone)]
struct PluginFacts {
    name: String,
    id: String,
    version: String,
    protocol: u32,
    min_host: String,
    author: String,
    license: String,
    released: String,
    description: String,
    /// 大小值（已安装 = 目录占用；可下载 = ZIP 包）。
    ///
    /// ★ 只写数字，不加括号注释（2026-11-05 用户裁定）：口径两窗本来就不同，
    ///   括号反而把两种写法摆到台面上；解码器信息窗的「大小」同样只有数字，
    ///   两套系统外观必须一致。
    size: String,
    /// manifest 声明的能力；宿主通道与仅告知的归类统一由 [`Capability::host_provides`] 判定。
    capabilities: Vec<Capability>,
}

fn or_unknown(s: String) -> String {
    if s.is_empty() {
        "（未知）".to_string()
    } else {
        s
    }
}

fn or_none(s: String) -> String {
    if s.is_empty() {
        "（无）".to_string()
    } else {
        s
    }
}

fn host_ok(min_host: &str) -> bool {
    crate::extensions::host_supports(min_host)
}

fn plugin_info_rows(f: PluginFacts) -> Vec<Element> {
    let row = info_row;
    // 不只给一个数字（用户报障：只显示「1」等于没说）：写清插件说的版本
    // 与宿主支持的区间。
    let range = crate::core::ext::protocol_range_text();
    let protocol = if crate::core::ext::protocol_ok(f.protocol) {
        format!("v{}（宿主支持 {range}）", f.protocol)
    } else {
        format!("v{}（宿主支持 {range}，这一枚不能用）", f.protocol)
    };
    let min_host = if f.min_host.is_empty() {
        "（未标注）".to_string()
    } else {
        let current = crate::core::ext::HOST_VERSION;
        let verdict = if host_ok(&f.min_host) {
            ""
        } else {
            "，不满足"
        };
        format!("≥ {}（当前 {current}{verdict}）", f.min_host)
    };
    vec![
        row("名称", f.name),
        row("标识", f.id),
        row("版本", f.version),
        row("协议版本", protocol),
        row("需要宿主", min_host),
        row("作者", or_unknown(f.author)),
        row("许可证", or_unknown(f.license)),
        row("发行时间", or_unknown(f.released)),
        divider(),
        row("说明", or_none(f.description)),
        divider(),
        row("大小", f.size),
        divider(),
        row(
            "宿主提供通道",
            capability_group_label(&f.capabilities, true),
        ),
        row(
            "仅告知（插件自行执行，宿主不拦截）",
            capability_group_label(&f.capabilities, false),
        ),
    ]
}

/// 一组能力在详情窗里的取值：只显示 manifest 真正声明过的项，空组显示「无能力声明」。
fn capability_group_label(caps: &[Capability], host_provided: bool) -> String {
    let values: Vec<&str> = caps
        .iter()
        .filter(|c| c.host_provides() == host_provided)
        .map(|c| c.as_str())
        .collect();
    if values.is_empty() {
        "无能力声明".to_string()
    } else {
        values.join(" · ")
    }
}

fn open_installed_info(
    ctx: &mut EventCtx,
    ext: Extension,
    ui: PluginUi,
    config: Rc<RefCell<Config>>,
) {
    let id = ext.manifest.id.clone();
    let title = format!("插件信息 · {}", ext.manifest.name);
    let dev_source = {
        let cfg = config.borrow();
        extensions::dev::source_label(&cfg, &ext)
    };
    let mut description = ext.manifest.description.clone();
    if let Some(source) = dev_source {
        description.push_str(&format!(
            "\n\n来源：本地开发目录「{source}」（未打包，重启宿主后重新扫描）"
        ));
    }
    let facts = PluginFacts {
        name: ext.manifest.name.clone(),
        id: ext.manifest.id.clone(),
        version: ext.manifest.version.clone(),
        protocol: ext.manifest.protocol,
        min_host: ext.manifest.min_host.clone(),
        author: ext.manifest.author.clone(),
        license: ext.manifest.license.clone(),
        released: ext.manifest.released.clone(),
        description,
        size: crate::extensions::dir_size(&ext.dir)
            .map(fmt_mb)
            .unwrap_or_else(|| "（未知）".to_string()),
        capabilities: ext.manifest.capabilities.clone(),
    };
    let iconfig = ext.clone();
    let isolated_now = ext.isolated;
    let cfg_unisolate = config.clone();
    let un_id = id.clone();
    let un_name = ext.manifest.name.clone();
    let unisolate = move |ctx: &mut EventCtx| {
        cfg_unisolate
            .borrow_mut()
            .extensions_isolated
            .retain(|x| x != &un_id);
        crate::core::config::mark_dirty();
        // 隔离状态变了：动态热键表要重算（被隔离的插件热键不生效）。
        extensions::invalidate_installed_cache();
        ui.reload(&cfg_unisolate);
        ctx.toast_ok(format!("已解除隔离：{un_name}"));
        ctx.request_close();
        ctx.mark_dirty();
    };
    let uninstall = move |ctx: &mut EventCtx| {
        match extensions::uninstall(&iconfig.manifest.id) {
            Ok(()) => {
                ui.reload(&config);
                ctx.request_close();
            }
            Err(e) => ctx.toast_err(e),
        }
        ctx.mark_dirty();
    };
    let key = format!("plugin-info-{id}");
    ctx.open_window(
        Window::new(title, 520, 360)
            // 信息窗客户区恒白（标题栏由系统绘制，不在其内）：与解码器信息窗同款。
            .bg(to_color(BG))
            .fit_content(240, 900)
            .resizable(true)
            .centered(true)
            .owned(true)
            .single(key)
            .content(move || {
                let mut items = plugin_info_rows(facts.clone());
                items.push(Element::leaf().height(tokens::GAP_MED));
                items.push({
                    let mut parts = Vec::new();
                    if isolated_now {
                        parts.push(btn("解除隔离").on_click(unisolate));
                    }
                    parts.push(Element::flex_spacer());
                    parts.push(btn_danger("卸载").on_click(uninstall));
                    let mut r = Element::row().fill().cross(Align::Center).padding_xy(0, 8);
                    for p in parts {
                        r = r.child(p);
                    }
                    r
                });
                Element::scroll()
                    .fill()
                    .padding_xy(16, PAGE_TOP_MARGIN)
                    .child(Element::col().fill().spacing(0).children(items))
            }),
    );
}

fn row_shell(name: &str, version: &str, info: Element, control: Element) -> Element {
    Element::row()
        .fill()
        .cross(Align::Center)
        .spacing(8)
        .height(ROW_H)
        .padding_xy(16, 0)
        .child(
            Element::label(name)
                .font_size(SIZE_BODY)
                .weight(1.0)
                .max_lines(1)
                .truncate(Truncate::End),
        )
        .child(version_cell(version))
        .child(info)
        .child(control)
}

fn filter_installed(list: &[Extension], query: &str) -> Vec<Extension> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return list.to_vec();
    }
    list.iter()
        .filter(|e| {
            let m = &e.manifest;
            matches_text(
                &format!(
                    "{} {} {} {} {}",
                    m.id,
                    m.name,
                    m.version,
                    m.description,
                    caps_label(&m.capabilities)
                ),
                &q,
            )
        })
        .cloned()
        .collect()
}

fn filter_available(list: &[AvailablePlugin], query: &str) -> Vec<AvailablePlugin> {
    let q = query.trim().to_lowercase();
    list.iter()
        .filter(|p| {
            if q.is_empty() {
                return true;
            }
            matches_text(
                &format!(
                    "{} {} {} {} {}",
                    p.id,
                    p.name,
                    p.version,
                    p.description,
                    caps_label(&p.capabilities)
                ),
                &q,
            )
        })
        .cloned()
        .collect()
}

fn matches_text(haystack: &str, query: &str) -> bool {
    let h = haystack.to_lowercase();
    query.split_whitespace().all(|t| h.contains(t))
}

fn count_label(shown: usize, total: usize, unit: &str) -> String {
    if shown == total {
        format!("{total} 个{unit}")
    } else {
        format!("{shown} / {total} 个{unit}")
    }
}

fn summary(list: &[AvailablePlugin], installed: &[Extension], src: SourceId) -> String {
    let (mut ready, mut upgradable) = (0usize, 0usize);
    for e in list {
        if !e.compatible() {
            continue; // 协议/宿主不满足：列出来但不算"可下载"（按钮也是灰的）
        }
        if !e.downloadable_for(src) && !extensions::local_package_exists(e) {
            continue;
        }
        match remote::install_state(e, installed) {
            InstallState::Absent => ready += 1,
            InstallState::Upgradable => upgradable += 1,
            InstallState::Installed | InstallState::Ahead => {}
        }
    }
    let mut state = format!("{ready} 个可下载");
    if upgradable > 0 {
        state.push_str(&format!(" · {upgradable} 个可升级"));
    }
    state
}

fn caps_label(caps: &[Capability]) -> String {
    let labels = [
        capability_group_label(caps, true),
        capability_group_label(caps, false),
    ];
    let values: Vec<&str> = labels
        .iter()
        .map(String::as_str)
        .filter(|s| *s != "无能力声明")
        .collect();
    if values.is_empty() {
        "无能力声明".to_string()
    } else {
        values.join(" · ")
    }
}

/// 设置页只读取最近 `limit` 条已提交账本行；与 `--self-check` 同取 20 条口径。
fn recent_audit_tail(limit: usize) -> Result<Vec<String>, String> {
    let Some(dir) = crate::core::paths::audit_dir() else {
        return Ok(Vec::new());
    };
    recent_audit_tail_in(&dir, limit)
}

fn recent_audit_tail_in(dir: &Path, limit: usize) -> Result<Vec<String>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("读账本目录失败：{e}")),
    };
    let mut files: Vec<((u32, u32, u32), String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ymd = crate::core::paths::audit_ymd(&name)?;
            Some((ymd, name, e.path()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut newest_first: Vec<String> = Vec::new();
    for (_ymd, name, path) in files {
        let mut f = File::open(&path).map_err(|e| format!("读 {name} 失败：{e}"))?;
        let len = f
            .metadata()
            .map_err(|e| format!("读 {name} 长度失败：{e}"))?
            .len();
        let start = len.saturating_sub(AUDIT_TAIL_BYTES);
        f.seek(SeekFrom::Start(start))
            .map_err(|e| format!("定位 {name} 末尾失败：{e}"))?;
        let mut buf = Vec::new();
        f.take(AUDIT_TAIL_BYTES)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读 {name} 末尾失败：{e}"))?;
        // 起点落在行中时丢掉首个残片，只读窗口内以换行结尾的已提交行。
        let body = if start == 0 {
            buf.as_slice()
        } else {
            match buf.iter().position(|&b| b == b'\n') {
                Some(pos) => &buf[pos + 1..],
                None => &[],
            }
        };
        let committed = body
            .iter()
            .rposition(|&b| b == b'\n')
            .map(|pos| pos + 1)
            .unwrap_or(0);
        let report = crate::platform::oplog::scan_lines(&body[..committed]);
        if let Some(line) = report.first_invalid_line {
            return Err(format!("文件 {name} 尾部第 {line} 行已提交记录损坏"));
        }
        for record in report.records.into_iter().rev() {
            newest_first.push(record);
            if newest_first.len() >= limit {
                break;
            }
        }
        if newest_first.len() >= limit {
            break;
        }
    }
    newest_first.reverse();
    Ok(newest_first)
}

fn audit_text(value: Option<&crate::core::json::Value>) -> String {
    let text = match value {
        Some(crate::core::json::Value::Str(s)) => s.clone(),
        Some(crate::core::json::Value::Num(n)) if n.fract() == 0.0 => format!("{}", *n as u64),
        Some(crate::core::json::Value::Bool(b)) => b.to_string(),
        _ => "-".to_string(),
    };
    let short: String = text.chars().take(96).collect();
    if text.chars().count() > 96 {
        format!("{short}…")
    } else {
        short
    }
}

fn audit_summary(line: &str) -> String {
    let Ok(value) = crate::core::json::parse(line) else {
        return "账本行无法解析".to_string();
    };
    let event = audit_text(value.get("event"));
    let ts = value
        .get("ts_ms")
        .and_then(crate::core::json::Value::as_u64)
        .map(|ms| crate::platform::panic_guard::civil_from_secs(ms / 1000))
        .unwrap_or_else(|| "时间未知".to_string());
    let plugin = audit_text(value.get("plugin_id"));
    match event.as_str() {
        "plugin_run_started" => format!(
            "{ts} 启动 {plugin} · {} · {}",
            audit_text(value.get("run_key")),
            audit_text(value.get("kind"))
        ),
        "plugin_run_finished" => format!(
            "{ts} 结束 {plugin} · run={} · {} · stage={} · {}ms",
            audit_text(value.get("run_id")),
            audit_text(value.get("outcome")),
            audit_text(value.get("stage")),
            audit_text(value.get("elapsed_ms"))
        ),
        "host_action" => format!(
            "{ts} 提交 {} · {} · {}",
            audit_text(value.get("action")),
            audit_text(value.get("outcome")),
            audit_text(value.get("detail"))
        ),
        "plugin_install_finished" => format!(
            "{ts} 安装 {plugin} · {} · {}",
            audit_text(value.get("operation")),
            audit_text(value.get("outcome"))
        ),
        "decoder_lifecycle" => format!(
            "{ts} 解码器 {} · {}",
            audit_text(value.get("decoder_id")),
            audit_text(value.get("action"))
        ),
        _ => format!("{ts} {event} {plugin}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_human_readable() {
        assert_eq!(caps_label(&[]), "无能力声明");
        assert_eq!(caps_label(&[Capability::ImageRead]), "image.read");
    }

    #[test]
    fn capability_groups_report_only_declared_capabilities() {
        assert_eq!(capability_group_label(&[], true), "无能力声明");
        assert_eq!(capability_group_label(&[], false), "无能力声明");

        let caps = [
            Capability::ImageRead,
            Capability::UiPanel,
            Capability::Network,
        ];
        assert_eq!(capability_group_label(&caps, true), "image.read · ui.panel");
        assert_eq!(capability_group_label(&caps, false), "network");
        assert_eq!(caps_label(&caps), "image.read · ui.panel · network");
    }

    #[test]
    fn counts_describe_filtered_and_total() {
        assert_eq!(count_label(3, 3, "插件"), "3 个插件");
        assert_eq!(count_label(1, 3, "插件"), "1 / 3 个插件");
    }

    #[test]
    fn page_builds_without_panicking() {
        let cfg = Rc::new(RefCell::new(Config::default()));
        // 卡片展开态自 m243 起挂在 `Handles` 上（不再有页面局部信号），所以这里要一套。
        let h = crate::ui::settings::test_handles();
        let _ = extensions_page(&cfg, &h);
    }

    #[test]
    fn audit_summary_keeps_the_closed_run_facts() {
        let line = r#"{"v":1,"ts_ms":1000,"event":"plugin_run_finished","plugin_id":"gen","run_id":7,"outcome":"succeeded","stage":null,"elapsed_ms":17}"#;
        let text = audit_summary(line);
        assert!(text.contains("gen"), "{text}");
        assert!(text.contains("succeeded"), "{text}");
        assert!(text.contains("17ms"), "{text}");
        assert!(text.contains("stage=-"), "{text}");

        let commit = r#"{"v":1,"ts_ms":1001,"event":"host_action","plugin_id":"gen","action":"generator_save","outcome":"committed","detail":"generator_save action=gen.draw path=out.png bytes=42 replaced=false"}"#;
        let text = audit_summary(commit);
        assert!(text.contains("generator_save"), "{text}");
        assert!(text.contains("committed"), "{text}");

        assert_eq!(audit_summary("not-json"), "账本行无法解析");
    }

    #[test]
    fn diagnostics_section_builds_and_layouts_with_readonly_rows() {
        use windui::core::Tree;
        use windui::text::NullTextEngine;

        let cfg = Rc::new(RefCell::new(Config::default()));
        let h = crate::ui::settings::test_handles();
        h.plugin.audit_status.set("正常".into());
        h.plugin.audit_reason.set(String::new());
        h.plugin
            .audit_rows
            .set(vec!["run=7 succeeded 17ms".to_string()]);
        let ui = extensions_page(&cfg, &h).fill();
        let mut tree = Tree::new();
        let root = ui.build(&mut tree);
        tree.root = Some(root);
        tree.layout_root(windui::geometry::Size::new(640, 480), &mut NullTextEngine);
        assert!(tree.get(root).expect("插件页根节点").bounds.w > 0);
    }

    /// 行尾两颗小按钮（「!」详情 / 设置齿轮）必须是**同一个盒子**。
    ///
    /// 2026-11-05 用户报障「齿轮按钮宽度和高度都不对」：按钮盒子 = 字形度量 +
    /// Medium 内边距（左右 32 / 上下 18，windui 侧写死），而齿轮是 MDL2 图标字形
    /// （14×14）、「!」是正文字形（5×18）——不钉死就长成 46×32 vs 37×36。
    ///
    /// 这里用**真实 DirectWrite** 量：①「!」的自然盒子必须等于钉死的 `ICON_BTN_W/H`
    /// （SIZE_BODY 或界面字体变了就红，提示重订）；②两颗按钮排出来的实际盒子必须一致。
    #[test]
    fn info_row_icon_buttons_share_one_box() {
        use tiny_skia::Pixmap;
        use windui::core::Tree;
        use windui::geometry::Size;
        use windui::render::{Canvas, SkiaCanvas};
        use windui::text::{DWriteEngine, TextEngine, TextStyle};

        // ① 「!」的自然盒子（字形 + Medium 内边距 32/18）。
        let (bw, bh) = {
            let mut pm = Pixmap::new(8, 8).expect("画布");
            let mut eng = DWriteEngine::new();
            eng.set_scale(1.0);
            let mut cx = SkiaCanvas::with_text(&mut pm, &mut eng, 1.0);
            let s = cx.measure_text("!", &TextStyle::new(SIZE_BODY));
            (s.w, s.h)
        };
        assert_eq!(
            (bw + 32, bh + 18),
            (ICON_BTN_W, ICON_BTN_H),
            "「!」的自然盒子变了（{bw}×{bh}）：SIZE_BODY 或界面字体改了，ICON_BTN_W/H 要跟着重订"
        );

        // ② 两颗按钮排一次，比实际盒子。
        let row = Element::row()
            .spacing(6)
            .child(gear_btn())
            .child(info_btn());
        let mut tree = Tree::new();
        let root = row.build(&mut tree);
        tree.root = Some(root);
        let mut eng = DWriteEngine::new();
        eng.set_scale(1.0);
        tree.layout_root(Size::new(200, 60), &mut eng);
        let kids = &tree.get(root).expect("行").children;
        let gear = tree.get(kids[0]).expect("齿轮").bounds;
        let bang = tree.get(kids[1]).expect("感叹号").bounds;
        assert_eq!(
            (gear.w, gear.h),
            (bang.w, bang.h),
            "齿轮与「!」不同款：齿轮 {gear:?} / 「!」 {bang:?}"
        );
        assert_eq!((gear.w, gear.h), (ICON_BTN_W, ICON_BTN_H));
    }

    #[test]
    fn audit_read_stays_bounded_on_large_ledger() {
        let dir = crate::core::paths::test_scratch_root()
            .join(format!("rupix_audit_ui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("operations-2026-12-21.jsonl");
        let mut content = String::from("broken-head-line\n");
        for i in 0..4000 {
            content.push_str(&format!(
                "{{\"v\":1,\"ts_ms\":{},\"event\":\"host_action\",\"action\":\"generator_save\",\"outcome\":\"committed\",\"detail\":\"n={i}\"}}\n",
                1000 + i
            ));
        }
        std::fs::write(&path, content).expect("seed large ledger");
        let rows = recent_audit_tail_in(&dir, AUDIT_RECENT_LIMIT).expect("bounded tail read");
        assert_eq!(rows.len(), AUDIT_RECENT_LIMIT);
        assert!(rows.iter().all(|r| r.contains("\"event\":\"host_action\"")));
        assert!(rows.last().expect("last").contains("n=3999"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_tail_read_orders_days_and_ignores_torn_tail() {
        let dir = crate::core::paths::test_scratch_root()
            .join(format!("rupix_audit_tail_days_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(
            dir.join("operations-2026-12-20.jsonl"),
            "{\"v\":1,\"ts_ms\":1000,\"event\":\"host_action\",\"action\":\"generator_save\",\"outcome\":\"committed\"}\n",
        )
        .expect("seed older day");
        std::fs::write(
            dir.join("operations-2026-12-21.jsonl"),
            "{\"v\":1,\"ts_ms\":2000,\"event\":\"host_action\",\"action\":\"generator_save\",\"outcome\":\"failed\"}\n{\"v\":1,\"ts_ms\":2001,\"event\":",
        )
        .expect("seed newer day with torn tail");
        let rows = recent_audit_tail_in(&dir, 5).expect("ordered recent");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("\"ts_ms\":1000"), "{:?}", rows[0]);
        assert!(rows[1].contains("\"ts_ms\":2000"), "{:?}", rows[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_schema2(root: &std::path::Path, version: &str) {
        let dir = root.join("analyze");
        std::fs::create_dir_all(&dir).expect("插件目录");
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{
                    "schema":2,"id":"analyze","name":"图片分析","version":"{version}",
                    "protocol":2,"min_host":"0.4.0","platforms":["windows-x64"],
                    "commands":[
                        {{"id":"levels","name":"色阶分析","kind":"command","entry":"entry.exe","capabilities":[]}},
                        {{"id":"channels","name":"通道调色","kind":"editor","entry":"entry.exe","capabilities":[]}}
                    ]}}"#
            ),
        )
        .expect("manifest");
    }

    /// 一枚 schema 2 双命令插件在「已安装插件」视图里只占一行，计数也是 1。
    #[test]
    fn installed_view_shows_one_row_per_package() {
        let root = crate::core::paths::test_scratch_root()
            .join(format!("rupix-plugin-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write_schema2(&root, "0.1.1");
        let cfg = Config {
            plugin_dev_dirs: vec![root.clone()],
            ..Config::default()
        };
        let ui = PluginUi::new(&cfg);
        assert_eq!(ui.installed.get().len(), 1);
        assert_eq!(ui.installed_view.get().len(), 1);
        assert_eq!(ui.installed_view.get()[0].manifest.name, "图片分析");
        assert!(
            ui.installed_count.get().starts_with("1 个插件"),
            "{}",
            ui.installed_count.get()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 装/卸之后 `reload` 失效缓存并重扫 `installed_view`：同 id 的新版本替换旧版，
    /// 仍只留一行，不会出现旧快照 + 新快照并排。
    #[test]
    fn reload_refreshes_installed_view_without_duplicate_snapshot() {
        let root = crate::core::paths::test_scratch_root()
            .join(format!("rupix-plugin-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let old = root.join("old");
        let new = root.join("new");
        write_schema2(&old, "0.1.1");
        write_schema2(&new, "0.2.0");
        let cfg = Rc::new(RefCell::new(Config {
            plugin_dev_dirs: vec![old.clone()],
            ..Config::default()
        }));
        let ui = PluginUi::new(&cfg.borrow());
        assert_eq!(ui.installed_view.get()[0].manifest.version, "0.1.1");

        cfg.borrow_mut().plugin_dev_dirs = vec![old.clone(), new.clone()];
        ui.reload(&cfg);
        let view = ui.installed_view.get();
        assert_eq!(view.len(), 1, "刷新后仍只应有一行，实际 {} 行", view.len());
        assert_eq!(view[0].manifest.version, "0.2.0", "新快照必须替换旧快照");

        let _ = std::fs::remove_dir_all(&root);
    }
}
