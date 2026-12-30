//! 设置、关于窗口（参考 CurSeen 控制面板风格）。
//!
//! # 设计规范（对齐 CurSeen）
//!
//! - 两列对齐：左侧标签列固定宽度 `COL1_W` (208px)，右侧控件列左对齐
//! - 行高固定 `ROW_H` (40px)，所有控件垂直居中
//! - 字号统一 `SIZE_BODY` (13px)，标签用次要文字色
//! - 无卡片背景、无分组标题、无注释说明
//! - 滚动条靠右（内容区填满，滚动条紧贴右边框）

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windui::core::EventCtx;
use windui::prelude::*;
use windui::signal::{signal, Signal};

use super::tokens;
use super::update_state::UpdateState;
use crate::core::config::{
    clamp_window_size, opacity_to_slider, slider_to_opacity, AnimSpeed, Config, CtrlWheel,
    DblClick, InitWindow, SourceId, UiTheme, Wheel,
};
use crate::core::hotkey::{Action, Hotkey};
use crate::core::util::fmt_mb;
use crate::decoders::catalog;
use crate::decoders::{install, parse_dll_version, Catalog, DecoderEntry, Health, RemoteEntry};

mod about;
mod decoders;
mod decoders_tab;
mod download_page;
mod extensions_page;
mod extensions_tab;
mod exts;
mod options;
mod rows;
/// 设置全局搜索的索引注册表（m363）：静态行一处集中登记 + 动态行登记 API。
mod search_index;
/// 设置全局搜索的浮层 UI（m363）：Ctrl+K 打开、↑↓/Enter/Esc、跳转落点。
mod search_ui;
pub mod shortcuts;

// 各页与行版式的名字在这里**再发布一次**：子模块之间不许互相引用（那会织出一张网），
// 它们一律只 `use super::*` 拿父模块的可见名字。`ExtRow` 走 `pub use` 是因为 `Handles`
// 的 `pub` 字段用它当类型——不给公开可达路径，clippy 的 private_interfaces 会判红。
pub use about::*;
// ★ 这里的 `decoders::` 是**本模块的子模块**（设置页的「解码器」页），不是 `crate::decoders`
//   （解码器宿主层）。两者 2026-10-26 起同名——宿主层从 `decoders` 改叫 `decoders` 之后，
//   裸写 `decoders::` 会先撞上本模块的同名子模块。凡要指**宿主层**一律写全 `crate::decoders::`。
pub(crate) use decoders::*;
pub(crate) use decoders_tab::*;
pub use download_page::{
    add_custom_subscription, dispatch_download, download_info_key, download_page, download_signals,
    filter_download_items, host_confirm, import_local_json, installed_decoder_id,
    load_local_subscriptions, remove_subscription, row_download_command,
    start_add_online_subscription, start_refresh_custom, DownloadCommand, DownloadSignals,
};
pub use extensions_page::extensions_page;
pub(crate) use extensions_tab::*;
pub use exts::ExtRow;
pub(crate) use exts::*;
pub use options::*;
pub(crate) use rows::{
    action_slot, btn, btn_action, btn_danger, check_row, choice_row, divider, info_row, nav_rail,
    option_row, option_row_inset, search_box, section_card, slider_row, version_cell, ActionTone,
    OnSwitch,
};
pub use shortcuts::*;

// 设计令牌：**全 `ui/` 层共用**的那一份（[`crate::ui::tokens`]，对齐 CurSeen `ui/tokens.rs`）。
//
// ★ 早先它是**本文件的私有** `mod tokens`，于是画在图片上的那几个界面（顶部胶囊
//   `chrome` / 缩略图条 `filmstrip` / 鸟瞰 `canvas`）只能各自另造一套浮层色——
//   同一块深灰 `28,28,30,225` 抄了两遍。2026-10-26 提到 `ui/` 顶层：换肤入口只剩一个
//   文件，本窗与其它界面共用同一套（改一档配色改一处）。
//   子模块仍靠 `use super::*` 取到这些名字，行版式代码一行都不用动。
use super::tokens::{to_color, *};

/// 导航标签的唯一真源，供集成测试读同一份常量。
pub fn nav_labels_for_test() -> [&'static str; 5] {
    rows::NAV_LABELS
}

/// 无头布局契约测试共用的一套信号：取值与真实配置无关，只用来把整页 widget 树建出来。
pub fn test_handles() -> Handles {
    let (ext_rows_all, ext_filter, ext_view) = decode_signals();
    Handles {
        stay: sig(false),
        minimal_mode: sig(false),
        checker: sig(false),
        filmstrip: sig(false),
        long_fit: sig(false),
        plugin_result_open: sig(false),
        long_image_preview: sig(false),
        dcb: signal(0),
        slide_secs: signal("3".into()),
        anim_speed: signal(2),
        wheel: signal(0),
        ctrl_wheel: signal(0),
        alt_wheel: signal(3),
        shift_wheel: signal(3),
        init_win: signal(0),
        borderless: sig(false),
        win_size: signal(String::new()),
        prefetch: sig(false),
        anim_autoplay: sig(true),
        to_tray: sig(false),
        space_preview: sig(false),
        space_hold_close: sig(false),
        drag_image: sig(false),
        show_toolbar_buttons: sig(true),
        allow_multiple: sig(false),
        opacity: signal(0.75),
        opacity_label: signal(String::new()),
        tab: signal(0),
        decoder_count: signal(String::new()),
        decoder_state: signal(String::new()),
        decoders: signal(Vec::<DecoderEntry>::new()),
        decoder_view: signal(Vec::<DecoderEntry>::new()),
        decoder_filter: signal(String::new()),
        decoders_seen: sig(false),
        remote: signal(Vec::new()),
        remote_state: signal(String::new()),
        install_progress: signal(None),
        remote_filter: signal(String::new()),
        remote_view: signal(Vec::new()),
        remote_status: signal(String::new()),
        ext_rows_all,
        ext_view,
        ext_count: signal(0),
        ext_filter,
        card_installed: sig(true),
        card_download: sig(true),
        card_preferred: sig(true),
        card_keys: sig(true),
        card_mouse: sig(true),
        card_plugins: sig(true),
        card_appearance: sig(true),
        card_window: sig(true),
        card_browse: sig(true),
        card_system: sig(true),
        card_ext_installed: sig(true),
        card_ext_available: sig(true),
        card_ext_audit: sig(true),
        ui_theme: signal(0),
        download_source: signal(0),
        update: UpdateState::new(),
        plugin: PluginUi::new(&Config::default()),
    }
}

/// 设置窗的页序。
const TAB_OPTIONS: usize = 0;
const TAB_SHORTCUTS: usize = 1;
const TAB_EXTENSIONS: usize = 2;
const TAB_DOWNLOADS: usize = 3;
const TAB_ABOUT: usize = 4;

const _: () = assert!(
    TAB_OPTIONS == 0
        && TAB_SHORTCUTS == 1
        && TAB_EXTENSIONS == 2
        && TAB_DOWNLOADS == 3
        && TAB_ABOUT == 4
        && rows::NAV_LABELS.len() == TAB_ABOUT + 1
);

// 旧测试里的过渡别名；生产代码一律用 TAB_EXTENSIONS。
const TAB_DECODERS: usize = TAB_EXTENSIONS;
const _: () = assert!(TAB_DECODERS == TAB_EXTENSIONS);

/// 打开中的设置窗信号句柄。
pub type Hub = Rc<RefCell<Option<Handles>>>;

/// 设置页的一张**可折叠卡片**——它在 `ui_cards` 键里的身份（m243）。
///
/// 为什么收成枚举而不是散着写字符串：卡 id 是 ini 里的一等公民（用户能手改、跨版本
/// 读回），散着写就得在「回填」和「收集」两处各抄一份名单，将来加一张卡漏抄一边就是
/// 静默半残。这里一处定义、[`Card::ALL`] 一处枚举，两个方向都只能从这张表走。
///
/// ★ **顺序即 ini 里的书写顺序**（`sync` 按它收集）。别按字母重排——重排会让同一组
///   折叠状态在盘上换一种写法（幂等测试盯着这一点）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Card {
    OptionsAppearance,
    OptionsWindow,
    OptionsBrowse,
    OptionsSystem,
    KeysKeyboard,
    KeysMouse,
    KeysPlugins,
    DecodersInstalled,
    DecodersPreferred,
    PluginsInstalled,
    PluginsAudit,
    DownloadSubscriptions,
    DownloadCatalog,
}

impl Card {
    /// 全部卡片（页序）。加卡只在这里加一行——`ui_cards` 的白名单就是它。
    pub const ALL: [Card; 13] = [
        Card::OptionsAppearance,
        Card::OptionsWindow,
        Card::OptionsBrowse,
        Card::OptionsSystem,
        Card::KeysKeyboard,
        Card::KeysMouse,
        Card::KeysPlugins,
        Card::DecodersInstalled,
        Card::DecodersPreferred,
        Card::PluginsInstalled,
        Card::PluginsAudit,
        Card::DownloadSubscriptions,
        Card::DownloadCatalog,
    ];

    /// 稳定标识（写进 `ui_cards`，分号分隔）。**改名等于让老用户的折叠状态失效**
    /// （读回时认不出就按展开处理），所以只在卡片换页时才动它。
    pub fn id(self) -> &'static str {
        use crate::core::config as cfg;
        match self {
            Card::OptionsAppearance => cfg::UI_CARD_OPTIONS_APPEARANCE,
            Card::OptionsWindow => cfg::UI_CARD_OPTIONS_WINDOW,
            Card::OptionsBrowse => cfg::UI_CARD_OPTIONS_BROWSE,
            Card::OptionsSystem => cfg::UI_CARD_OPTIONS_SYSTEM,
            Card::KeysKeyboard => cfg::UI_CARD_KEYS_KEYBOARD,
            Card::KeysMouse => cfg::UI_CARD_KEYS_MOUSE,
            Card::KeysPlugins => cfg::UI_CARD_KEYS_PLUGINS,
            Card::DecodersInstalled => cfg::UI_CARD_DECODERS_INSTALLED,
            Card::DecodersPreferred => cfg::UI_CARD_DECODERS_PREFERRED,
            Card::PluginsInstalled => cfg::UI_CARD_PLUGINS_INSTALLED,
            Card::PluginsAudit => cfg::UI_CARD_PLUGINS_AUDIT,
            Card::DownloadSubscriptions => cfg::UI_CARD_DOWNLOAD_SUBSCRIPTIONS,
            Card::DownloadCatalog => cfg::UI_CARD_DOWNLOAD_CATALOG,
        }
    }
}

/// 设置窗全部控件信号的句柄。
#[derive(Clone, Copy)]
pub struct Handles {
    pub stay: Signal<bool>,
    pub minimal_mode: Signal<bool>,
    /// 棋盘格透明背景（ini 键 checker；m53 起落盘，勾选即时作用于当前窗口）。
    pub checker: Signal<bool>,
    /// 缩略图条开关（ini 键 `filmstrip`）。设置页勾选与右键同一位，
    /// 快捷键 T 也切这一位；位置固定贴底，不再有第二档。
    pub filmstrip: Signal<bool>,
    pub long_fit: Signal<bool>,
    /// 插件识别 / 扫码结果「结果动作」开关（ini 键 `plugin_result_open`；m392 / C7）。
    /// 默认关 = 插件结果只列出、不自动打开；开 = 按配置打开插件结果（与 scan open.url 同口径）。
    pub plugin_result_open: Signal<bool>,
    /// 大文件首屏「预览先出」开关（ini 键 `long_image_preview`；m393 / C9）。
    /// 默认开 = 大图首屏先显示降采样预览，解码完成再补全图。
    pub long_image_preview: Signal<bool>,
    pub dcb: Signal<usize>,
    /// 「幻灯片间隔（秒）」文本框（ini 键 slide_interval）。
    ///
    /// 只存**间隔**，不存"是不是在放"——放映是会话态，关窗即停（见 `Chrome::toggle_slideshow`）。
    /// 用文本框而不是下拉（用户 2026-10-31 点名）：秒数是整数，四档下拉是把整数轴压成档位。
    pub slide_secs: Signal<String>,
    /// 动图/文档播放速度（下拉：0.25× … 8×；ini 键 `anim_speed`，默认 1×）。
    ///
    /// 与右键「画面 ▸ → 动图/文档播放速度 ▸」写同一份配置；`runtime` 每帧把配置
    /// 对齐给 `Viewer`，改速只重排下一帧、不重解当前帧。
    pub anim_speed: Signal<usize>,
    pub wheel: Signal<usize>,
    pub ctrl_wheel: Signal<usize>,
    /// Alt+滚轮（m278）：与上面两行共用同一张定制下拉，出厂「无」。
    pub alt_wheel: Signal<usize>,
    /// Shift+滚轮（m278）：同上；缩略图条内的 Shift+滚轮仍归条自己（一屏）。
    pub shift_wheel: Signal<usize>,
    pub init_win: Signal<usize>,
    /// 无边框形态（ini 键 `borderless`，m269）。窗口贴图片尺寸、隐藏整套自绘
    /// chrome、图片透明区透出桌面；鼠标不穿透，交互功能一条不砍。
    /// ★ 与 `init_win` 正交：那个只管「启动时怎么开窗」。
    pub borderless: Signal<bool>,
    /// 「固定尺寸 (宽, 高)」组合输入，如 `800, 600`。
    pub win_size: Signal<String>,
    /// 图片预读开关（ini 键 prefetch 的 UI 写点）：邻图 ±N + 缩略图条可见一屏。
    /// 默认开：关掉它是给低配机 / 省电用的。
    /// ★ m266：这一行住「画面」卡（m273 前叫「看图与操作」，m328 前叫「看图」），与「适应长图」「幻灯片间隔」同组。
    pub prefetch: Signal<bool>,
    /// 动图 / 分页文档打开后自动播放（ini 键 `anim_autoplay`，m334）。默认开；
    /// 关掉后新图停在第 0 帧/页，P 键仍可手动开始。
    pub anim_autoplay: Signal<bool>,
    pub to_tray: Signal<bool>,
    /// 空格预览总开关（ini 键 space_preview 的 UI 写点）。默认关：抢占空格是强行为。
    pub space_preview: Signal<bool>,
    /// 空格预览里长按松手收起（ini 键 space_hold_close 的 UI 写点）。默认关；
    /// 只在「空格看图」开启时有意义，所以那一行跟着它置灰。
    pub space_hold_close: Signal<bool>,
    /// 左键拖动的分工（ini 键 drag_image 的 UI 写点）。默认开 = 画布里拖图片、
    /// 标题栏拖窗口；判据本体在 `ui::canvas::left_drag`。
    pub drag_image: Signal<bool>,
    /// 底部浮条显不显示操作按钮（ini 键 show_toolbar_buttons，m245）。默认开；
    /// 关掉 = 只留信息并水平居中。同一个开关也在右键「界面 ▸」里。
    pub show_toolbar_buttons: Signal<bool>,
    /// 多开开关（ini 键 allow_multiple 的 UI 写点）。默认关 = 单窗口（二次启动就地换图）；
    /// 开 = 二次启动在同一进程里新开一扇窗口，进程与托盘仍只有一个。
    pub allow_multiple: Signal<bool>,
    pub opacity: Signal<f32>,
    pub opacity_label: Signal<String>,
    pub tab: Signal<usize>,
    /// 「已安装」卡按钮行**右端**那行纯计数文案，形如 `4 个解码器`（红字强调）。
    ///
    /// ★ **派生**自 [`Handles::decoder_view`] 与 [`Handles::decoders`]，不再另算一次：
    /// 未搜索时 `N 个解码器`，搜着时 `M / N 个解码器`。计数与列表行因此必然同源——
    /// 各算一次就会出现「写着 7 个、列表里 6 行」那种说不清的偏差。
    pub decoder_count: Signal<String>,
    pub decoder_state: Signal<String>,
    /// 已安装**全量**（过滤的数据源；进页 / 重扫时由 [`Handles::refresh_decoder_cards`] 写）。
    pub decoders: Signal<Vec<DecoderEntry>>,
    /// 已安装过滤视图（**派生信号**：挂在搜索词版本上，打字即时重算）。
    pub decoder_view: Signal<Vec<DecoderEntry>>,
    /// 已安装搜索框文本：匹配名称 / id / DLL 文件 / 说明 / 认领后缀（见 `decoder_matches`）。
    pub decoder_filter: Signal<String>,
    /// 解码器页「本开窗周期已扫过」哨兵。
    ///
    /// ★ 解码器列表与后缀行**共用一枚**：它们现在是同一页的两张卡，分两枚哨兵会出现
    /// "卡片 A 刷了、卡片 B 没刷"（某侧显示旧数据）这种说不清的偏差。
    pub decoders_seen: Signal<bool>,
    /// 「可下载」清单**全量**（`docs/decoders.json` 的解析结果；进页读本地、刷新后台
    /// 更新时由 [`Handles::apply_remote`] 写）。
    ///
    /// ★ 与 [`Handles::decoders`] 是两份**不同**的事实，别合并：这份来自网络，说的是
    /// "仓库里有哪些可以装"；那份来自本机目录，说的是"已经装了什么"。合并等于把
    /// "装了但仓库下架了"和"仓库有但本机没装"两种状态抹平成一种。
    pub remote: Signal<Vec<RemoteEntry>>,
    /// 「可下载」状态行原文：`N 个可下载` / `更新中…` / `更新失败` / `下载中…` / `下载失败`。
    ///
    /// ★ 界面绑的是**派生**的 [`Handles::remote_status`]（它要把搜索匹配数拼进去），
    ///   写这一枚请走 [`Handles::set_remote_state`]，否则派生信号不会重算。
    pub remote_state: Signal<String>,
    /// 正在下载的 `(id, 百分比)`；`None` = 没有下载在跑。
    ///
    /// 行按钮直接绑它：正在下载的那一枚从「下载」变成 `42%`，装完/失败后回到静态文案。
    pub install_progress: Signal<Option<(String, u8)>>,
    /// 「可下载」搜索框文本：匹配名称 / id / 版本 / 说明 / 认领后缀（见 `remote_matches`）。
    pub remote_filter: Signal<String>,
    /// 「可下载」过滤视图（**派生信号**：挂在搜索词版本上，打字即时重算）。
    pub remote_view: Signal<Vec<RemoteEntry>>,
    /// 当前选中的清单来源（下拉：0 = Gitee / 1 = GitHub）。
    ///
    /// 选哪个同时决定两件事：去哪拉清单（`SourceId::index_url`）、每枚 DLL 用哪一列
    /// 下载地址（`RemoteEntry::download_url`）。改动走 [`Handles::sync`] 的差分轮询落盘；
    /// **切来源不联网**（同一份清单两列地址都在，只重算显示与按钮）。
    pub download_source: Signal<usize>,
    /// 看图窗口配色（下拉：0 = 深色 / 1 = 浅色）。
    ///
    /// 改动走 [`Handles::sync`] 的差分落盘；**生效不需要重建窗口**——`runtime` 每帧
    /// 把 `config.ui_theme` 推给渲染令牌（[`crate::ui::tokens::set_theme`]），变化即重绘。
    pub ui_theme: Signal<usize>,
    /// 宿主更新的 4 枚信号（状态行 / 进度 / 忙 / 下载中）。
    ///
    /// ★ 随 `Handles` 常驻而不是随关于页新建：更新是后台发起、页面可能关着的动作，
    ///   页面重开时要读到最新状态。唯一写点是 `runtime::update::poll`（UI 线程）。
    pub update: UpdateState,
    /// 「可下载」状态行**显示**文案（派生：清单摘要 + 搜索时的匹配数）。
    pub remote_status: Signal<String>,
    /// 「插件」页的全部信号（已安装 / 可下载 / 来源 / 状态 / 进度）。
    pub plugin: PluginUi,
    /// 「首选解码器」**全量**后缀行（过滤的数据源；切页/重扫时由 `Handles::decode_refresh_from` 写）。
    pub ext_rows_all: Signal<Vec<ExtRow>>,
    /// 「首选解码器」过滤视图（**派生信号**：挂在搜索词版本上，打字即时重算——实时性来源）。
    pub ext_view: Signal<Vec<ExtRow>>,
    /// 全量后缀种数（搜索框占位文字用，进页/重扫时刷新）。
    pub ext_count: Signal<usize>,
    /// 「首选解码器」搜索框文本（按扩展名子串过滤，大小写不敏感）。
    pub ext_filter: Signal<String>,
    /// 「已安装」卡展开态（解码器页）。
    pub card_installed: Signal<bool>,
    /// 「可下载」卡展开态（解码器页）。
    pub card_download: Signal<bool>,
    /// 「首选解码器」卡展开态。
    pub card_preferred: Signal<bool>,
    /// 快捷键页「键盘快捷键」卡展开态（35 个动作 + 1 行只读的空格看图，默认展开——它是这一页的主角）。
    pub card_keys: Signal<bool>,
    /// 快捷键页「鼠标快捷键」卡展开态（m278：五行，四行滚轮共用一张定制的成对动作下拉）。
    pub card_mouse: Signal<bool>,
    /// 「插件快捷键」卡（第三张，2026-10-31 用户点名）。
    pub card_plugins: Signal<bool>,
    /// 「选项」页四张卡的展开态（m224）：外观 / 窗口 / 看图（m273 前叫「看图与操作」）/
    /// 系统（m288 前叫「系统与网络」）。
    pub card_appearance: Signal<bool>,
    pub card_window: Signal<bool>,
    pub card_browse: Signal<bool>,
    pub card_system: Signal<bool>,
    /// 「插件」页两张卡的展开态（m243；此前是 `extensions_page` 函数内的**局部信号**，
    /// 页面一重建就弹回展开——那本身就是个缺陷，不只是"没落盘"）。
    pub card_ext_installed: Signal<bool>,
    pub card_ext_available: Signal<bool>,
    /// 「扩展」页「运行记录 · 自检」卡展开态（与其余卡同走 `ui_cards` 落盘）。
    pub card_ext_audit: Signal<bool>,
}

/// 解析「固定尺寸 (宽, 高)」组合输入（`,`／`，`／`x`／`×` 皆可作分隔，宽松容错）。
///
/// 解析失败不改配置（输入中途状态原样保留）；成功则两轴各自夹进合法区间。
fn parse_win_size(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.split_once([',', '，', 'x', 'X', '×'])?;
    let w = a.trim().parse::<u32>().ok()?;
    let h = b.trim().parse::<u32>().ok()?;
    Some(clamp_window_size(w, h))
}

impl Handles {
    /// 取某张卡的展开信号（[`Card`] 与字段的一一对应只在这里写一遍）。
    ///
    /// 有了它，`push`（配置 → 界面）与 `sync`（界面 → 配置）都是**按 [`Card::ALL`]
    /// 走一遍循环**，将来加卡只改枚举，不动这两个函数。
    pub fn card(&self, c: Card) -> Signal<bool> {
        match c {
            Card::OptionsAppearance => self.card_appearance,
            Card::OptionsWindow => self.card_window,
            Card::OptionsBrowse => self.card_browse,
            Card::OptionsSystem => self.card_system,
            Card::KeysKeyboard => self.card_keys,
            Card::KeysMouse => self.card_mouse,
            Card::KeysPlugins => self.card_plugins,
            Card::DecodersInstalled => self.card_installed,
            Card::DecodersPreferred => self.card_preferred,
            Card::PluginsInstalled => self.card_ext_installed,
            Card::PluginsAudit => self.card_ext_audit,
            Card::DownloadSubscriptions => self.card_download,
            Card::DownloadCatalog => self.card_ext_available,
        }
    }

    pub fn sync(&self, c: &mut Config) -> bool {
        let mut dirty = false;
        let set = |dirty: &mut bool, slot: &mut bool, v: bool| {
            if *slot != v {
                *slot = v;
                *dirty = true;
            }
        };
        set(&mut dirty, &mut c.stay_on_top, self.stay.get());
        set(&mut dirty, &mut c.minimal_mode, self.minimal_mode.get());
        set(&mut dirty, &mut c.checker, self.checker.get());
        set(&mut dirty, &mut c.filmstrip, self.filmstrip.get());
        set(&mut dirty, &mut c.long_image_fit, self.long_fit.get());
        set(
            &mut dirty,
            &mut c.plugin_result_open,
            self.plugin_result_open.get(),
        );
        let dcb = DblClick::from_index(self.dcb.get() as i64);
        if c.dbl_click != dcb {
            c.dbl_click = dcb;
            dirty = true;
        }
        // ini 键：slide_interval（「幻灯片间隔（秒）」文本框）。**解不动就不改配置**——
        // 与「窗口尺寸」同一处理方式：打到一半（空串 / 半个数）不该被 clamp 成中间值写盘。
        if let Ok(s) = self.slide_secs.get().trim().parse::<u32>() {
            let v = crate::core::config::clamp_slide_interval(s);
            if c.slide_interval != v {
                c.slide_interval = v;
                dirty = true;
            }
        }
        // ini 键：anim_speed（0.25× / 0.5× / 1× / 2× / 4× / 8×）。
        let speed = AnimSpeed::from_ui_index(self.anim_speed.get());
        if c.anim_speed != speed {
            c.anim_speed = speed;
            dirty = true;
        }
        // ini 键：wheel_behavior（滚轮：0 缩放 / 1 翻页，设置页「滚轮行为」下拉）
        let wh = Wheel::from_index(self.wheel.get() as i64);
        if c.wheel != wh {
            c.wheel = wh;
            dirty = true;
        }
        // ini 键：ctrl_wheel（Ctrl+滚轮：四档与裸滚轮同表，各自独立）
        let cw = CtrlWheel::from_index(self.ctrl_wheel.get() as i64);
        if c.ctrl_wheel != cw {
            c.ctrl_wheel = cw;
            dirty = true;
        }
        // m278：Alt / Shift 两行走同一条通道（Config 唯一正本）。
        let aw = crate::core::config::WheelAction::from_index(self.alt_wheel.get() as i64);
        if c.alt_wheel != aw {
            c.alt_wheel = aw;
            dirty = true;
        }
        let sw = crate::core::config::WheelAction::from_index(self.shift_wheel.get() as i64);
        if c.shift_wheel != sw {
            c.shift_wheel = sw;
            dirty = true;
        }
        // m269：无边框是独立形态开关，不与启动窗口档位互相折写。
        set(&mut dirty, &mut c.borderless, self.borderless.get());
        let iw = InitWindow::from_ui_index(self.init_win.get());
        if c.init_window != iw {
            c.init_window = iw;
            dirty = true;
        }
        if let Some((w, h)) = parse_win_size(&self.win_size.get()) {
            if c.window_w != w {
                c.window_w = w;
                dirty = true;
            }
            if c.window_h != h {
                c.window_h = h;
                dirty = true;
            }
        }
        set(&mut dirty, &mut c.prefetch, self.prefetch.get());
        // ini 键：anim_autoplay（默认开）。关掉后新图停在第 0 帧/页；
        // runtime 差分时也会把当前这张一并暂停/恢复。
        set(&mut dirty, &mut c.anim_autoplay, self.anim_autoplay.get());
        set(&mut dirty, &mut c.close_to_tray, self.to_tray.get());
        set(&mut dirty, &mut c.space_preview, self.space_preview.get());
        set(
            &mut dirty,
            &mut c.space_hold_close,
            self.space_hold_close.get(),
        );
        set(&mut dirty, &mut c.drag_image, self.drag_image.get());
        set(
            &mut dirty,
            &mut c.show_toolbar_buttons,
            self.show_toolbar_buttons.get(),
        );
        set(&mut dirty, &mut c.allow_multiple, self.allow_multiple.get());
        let op = slider_to_opacity(self.opacity.get());
        if c.opacity != op {
            c.opacity = op;
            dirty = true;
        }
        // ini 键：decoders_preferred（首选解码器每行下拉：0 = 自动，i>0 = 第 i-1 个候选）。
        // windui 下拉没有 onChange 回调，与页面上其它下拉一样走这里的差分轮询：
        // 读信号位次 → 用行数据快照翻译成解码器 id → 与配置比对。变了就写配置并当场
        // 灌进解码线程的全局首选表（不等落盘，与「已安装」卡开关改 set_disabled 同口径）。
        let mut preferred_dirty = false;
        DECODE_ROWS.with(|m| {
            let g = m.borrow();
            for (ext, row) in g.iter() {
                let idx = row.sig.get();
                // 刷新写进 sig 的值不算"用户改了"：首选候选若恰好排到第 0 位，
                // 不能因此把偏好删掉；只有真的从上次位置变过来才处理。
                if idx == row.last.get() {
                    continue;
                }
                if idx >= row.ids.len() {
                    // 越界（旧 ini / 下拉重建瞬间）：不动配置，把信号拉回上次位置。
                    row.sig.set(row.last.get());
                    continue;
                }
                row.last.set(idx);
                // 下拉无「自动」项（2026-10-16 用户口径）：第 0 项 = 默认接单者
                // （文件名序第一个），选它等于清除首选——保持稀疏，行为与自动一致。
                let want = if idx == 0 {
                    None
                } else {
                    row.ids.get(idx).cloned()
                };
                if c.decoders_preferred.get(ext).cloned() != want {
                    match want {
                        Some(id) => {
                            c.decoders_preferred.insert(ext.clone(), id);
                        }
                        None => {
                            c.decoders_preferred.remove(ext);
                        }
                    }
                    dirty = true;
                    preferred_dirty = true;
                }
            }
        });
        if preferred_dirty {
            crate::decoders::set_preferred(c.decoders_preferred.clone());
        }
        // ini 键：ui_theme（选项页「主题色」，0 = 深色 / 1 = 浅色）。
        // 只管看图窗口的浮层配色，设置页本身不受影响；写进 config 后由 runtime 推给令牌层。
        let th = UiTheme::from_ui_index(self.ui_theme.get());
        if c.ui_theme != th {
            c.ui_theme = th;
            // 下拉切深浅 = 切到对应内置方案：同步 theme.name，避免停在自定义文件名上
            // 却用了另一档的深浅（菜单选的自定义方案仍以菜单为准）。
            c.theme_name = th.id().to_string();
            dirty = true;
        }
        // ini 键：download_source（选项页「下载源」，0 = Gitee / 1 = GitHub）。
        // ★ 2026-10-30：**一个来源，两张卡共用**（解码器清单 / 插件清单 / 将来的本体更新）。
        // 界面上已经没有第二处来源控件，`plugin.source` 是这条配置的投影；差分口径不变：
        // 本帧把 `config` 拉平后，下一帧 `c.download_source` 已等于信号值，不会重复重拉。
        let src = SourceId::from_ui_index(self.download_source.get());
        if c.download_source != src {
            c.download_source = src;
            dirty = true;
            self.plugin.source.set(src.ui_index());
            self.plugin.source_changed();
            // 切来源**不联网、不读盘**：同一份清单里 `gitee` / `github` 两列都在，只换列。
            // 后台正刷新时先别抢状态行（等结果落地会按当前来源重算），只重画行。
            if crate::decoders::remote::is_refreshing() {
                let q = self.remote_filter.get();
                self.remote_filter.set(q);
            } else {
                self.remote_recompute();
            }
        }
        // ini 键：ui_cards（设置页各张卡的**收起**列表，分号分隔；空 = 全部展开，
        // 出厂默认 = 全部收起，见 `core::config::DEFAULT_UI_CARDS_COLLAPSED`）。
        //
        // 存"收起的"而不是"展开的"：卡片会随版本增删，存展开集就得替每一枚新卡决定
        // 一个默认值；存收起集意味着**新卡天然是展开的**，老用户的 ini 里没有它就不收。
        //
        // 快路径零分配（本函数每帧都在跑）：先按 `Card::ALL` 逐项与盘上列表对位比较，
        // 只有真的不一样才去构造 `Vec<String>`。全部展开时两者都是空，一次比较就过。
        let mut same = true;
        let mut idx = 0usize;
        for card in Card::ALL {
            if !self.card(card).get() {
                if c.ui_cards_collapsed.get(idx).map(String::as_str) != Some(card.id()) {
                    same = false;
                    break;
                }
                idx += 1;
            }
        }
        if same && idx != c.ui_cards_collapsed.len() {
            same = false;
        }
        if !same {
            let mut collapsed = Vec::new();
            for card in Card::ALL {
                if !self.card(card).get() {
                    collapsed.push(card.id().to_string());
                }
            }
            c.ui_cards_collapsed = collapsed;
            dirty = true;
        }
        // ★ 落盘标记放在**所有**差分之后：它原先是夹在 `preferred_dirty` 那段前面，
        //   之后才补进来的来源差分只把 `dirty` 置真、走不到那次 `mark_dirty()`。
        //   凡在本函数尾部新增差分，这条 `if` 都必须留在最后一行。
        if dirty {
            crate::core::config::mark_dirty();
        }
        dirty
    }

    pub fn refresh_labels(&self, c: &Config) {
        let text = format!("{}%", c.opacity);
        if self.opacity_label.get() != text {
            self.opacity_label.set(text);
        }
    }

    pub fn push(&self, c: &Config) {
        let put_b = |slot: &Signal<bool>, v: bool| {
            if slot.get() != v {
                slot.set(v);
            }
        };
        put_b(&self.borderless, c.borderless);
        put_b(&self.stay, c.stay_on_top);
        put_b(&self.minimal_mode, c.minimal_mode);
        put_b(&self.checker, c.checker);
        put_b(&self.long_fit, c.long_image_fit);
        put_b(&self.plugin_result_open, c.plugin_result_open);
        let put_u = |slot: &Signal<usize>, v: usize| {
            if slot.get() != v {
                slot.set(v);
            }
        };
        put_b(&self.filmstrip, c.filmstrip);
        put_u(&self.dcb, c.dbl_click.index() as usize);
        put_u(&self.anim_speed, c.anim_speed.ui_index());
        put_u(&self.wheel, c.wheel.index() as usize);
        put_u(&self.ctrl_wheel, c.ctrl_wheel.index() as usize);
        put_u(&self.alt_wheel, c.alt_wheel.index() as usize);
        put_u(&self.shift_wheel, c.shift_wheel.index() as usize);
        put_u(&self.init_win, c.init_window.ui_index());
        put_u(&self.ui_theme, c.ui_theme.ui_index());
        put_u(&self.download_source, c.download_source.ui_index());
        // 插件卡也要跟上（它的 source 是 config 的**投影**：界面上已经没有自己的下拉了）。
        if self.plugin.source.get() != c.download_source.ui_index() {
            self.plugin.source.set(c.download_source.ui_index());
            self.plugin.source_changed();
        }
        put_b(&self.prefetch, c.prefetch);
        put_b(&self.anim_autoplay, c.anim_autoplay);
        put_b(&self.to_tray, c.close_to_tray);
        put_b(&self.space_preview, c.space_preview);
        put_b(&self.space_hold_close, c.space_hold_close);
        put_b(&self.drag_image, c.drag_image);
        put_b(&self.show_toolbar_buttons, c.show_toolbar_buttons);
        put_b(&self.allow_multiple, c.allow_multiple);
        if self.opacity.get() != opacity_to_slider(c.opacity) {
            self.opacity.set(opacity_to_slider(c.opacity));
        }
        // 卡片展开态（ini 键 ui_cards）：盘上存的是**收起**的 id，命中就收起；
        // 出厂默认全收起，用户点开的卡从列表里摘掉。只在值不同时写信号——否则每帧 `push` 都会标脏。
        for card in Card::ALL {
            let collapsed = c.ui_cards_collapsed.iter().any(|x| x == card.id());
            put_b(&self.card(card), !collapsed);
        }
    }

    /// 扩展页的解码器刷新门（与旧 `refresh_decoders` 同口径：只在「刚切到本页」时扫一次）。
    ///
    /// ★ 一次扫**两张卡的数据**：已安装解码器与首选解码器同源（同一次 `catalog::scan()`
    /// 的读数分两路派生；`list_decoders` 会逐个 LoadLibrary，扫两遍就是白付两遍代价）。
    /// 分开扫会在两张卡上留下不同时刻的快照；关窗再开（标签页停在扩展页）也靠这里重扫。
    pub fn refresh_decoders(&self, c: &Config) {
        if self.tab.get() != TAB_EXTENSIONS {
            if self.decoders_seen.get() {
                self.decoders_seen.set(false);
            }
            return;
        }
        if self.decoders_seen.get() {
            return;
        }
        self.decoders_seen.set(true);
        self.refresh_decoder_cards(c);
        self.remote_load_local();
    }

    /// 切到扩展页的入口（导航回调）：标哨兵 + 立刻扫一轮。
    pub fn enter_decoders(&self, c: &Config) {
        self.decoders_seen.set(true);
        self.refresh_decoder_cards(c);
        // 「可下载」清单**只读随包文件**（零网络）。曾经的"进页顺手拉一次"是每次
        // 切页卡 3 秒的根因：失败不进缓存 ⇒ 没网时每进一次都重打网络（m148 撤）。
        self.remote_load_local();
    }

    /// 写「可下载」状态行，并**顺手 bump 派生信号**。
    ///
    /// ★ 界面绑的是 [`Handles::remote_status`]（派生信号，因为它要把搜索匹配数拼进去，
    /// 见 `decoders::remote_signals`），而派生只在**源版本**变化时重算。直接
    /// `remote_state.set(...)` 的话，状态行会停在旧文案上——「下载中…」写进去、
    /// 屏幕上却还是「2 个可下载」，看着像按钮没反应。所以写状态一律走这里。
    pub fn set_remote_state(&self, text: String) {
        self.remote_state.set(text);
        let q = self.remote_filter.get();
        self.remote_filter.set(q);
    }

    /// 读一次随包清单（`docs/decoders.json`）。进页/开窗时调；**完全不联网**。
    ///
    /// ★ 读失败时**保留上一份内存清单**：网络刷新过但本地只读（写不进 `docs/`）的会话
    ///   里，重新进页不该把眼前那几行抹掉，状态行如实说本地文件不可用即可。
    pub fn remote_load_local(&self) {
        let src = SourceId::from_ui_index(self.download_source.get());
        match crate::decoders::remote::load_local() {
            Ok(cat) => self.apply_remote(cat, src, None),
            Err(e) => {
                // 清单异常已经是一句行动指引（“请「刷新」”），原样显示。
                self.set_remote_state(e);
            }
        }
    }

    /// 后台刷新结果落地。返回 true = 信号动过（调用方 `mark_dirty`）。
    ///
    /// ★ **失败保留上一份清单**：网络抖一下就让人眼前那几行消失，比报错更糟。
    /// ★ 成功只在摘要后补一句「已更新」（2026-10-29 用户裁定），不写来源——
    ///   来源就在同一行的下拉里。
    pub fn remote_poll(&self) -> bool {
        let Some(out) = crate::decoders::remote::poll_refresh() else {
            return false;
        };
        let src = SourceId::from_ui_index(self.download_source.get());
        match out.result {
            Ok(cat) => {
                self.apply_remote(cat, src, Some(" · 已更新"));
                log::info!("解码器清单已从 {} 刷新", out.src.label());
            }
            Err(e) => {
                log::warn!("解码器清单刷新失败（{}）：{e}", out.src.label());
                self.set_remote_state(crate::decoders::remote::catalog_error_text().to_string());
            }
        }
        true
    }

    /// 用**当前内存清单**重算状态行并重画行（切来源 / 装完之后）。不读盘、不联网。
    fn remote_recompute(&self) {
        // 没有清单时别把"本地清单缺失 / 读取失败"覆盖成"0 个可下载"：状态行是用户唯一
        // 的排障入口。没有行要重画，只需同值写 bump 让视图重算（代价为零）。
        if self.remote.get().is_empty() {
            let q = self.remote_filter.get();
            self.remote_filter.set(q);
            return;
        }
        let src = SourceId::from_ui_index(self.download_source.get());
        let state = remote_summary(&self.remote.get(), &self.decoders.get(), src);
        // 同值写 bump 搜索词 → 派生视图重算 → 行按新的来源/已安装状态重建。
        self.set_remote_state(state);
    }

    /// 清单落地（本地读 / 后台刷新共用）：entries 与摘要行一次写齐。
    ///
    /// 信息不全被丢掉的项数只进日志（2026-10-29：状态行只要数字）。
    fn apply_remote(&self, cat: Catalog, src: SourceId, note: Option<&str>) {
        if cat.skipped > 0 {
            log::info!("清单有 {} 项信息不全，已跳过", cat.skipped);
        }
        let mut state = remote_summary(&cat.entries, &self.decoders.get(), src);
        if let Some(note) = note {
            state.push_str(note);
        }
        self.remote.set(cat.entries);
        self.set_remote_state(state);
    }

    /// **目录变了之后唯一的入口**（装完 / 卸掉 / 点「重新扫描」/ 打开目录）：一次推到底。
    ///
    /// 四件事少做一件就留一半"幽灵"，而且四条都不是理论——每一条都真出现过：
    /// - `request_rescan`：让**解码线程**重扫目录，新 DLL 当场认领后缀
    ///   （不刷 = "列表里有它、打开图还是说不支持"）；
    /// - `refresh_decoder_cards`：**已安装卡 + 首选解码器卡一起换**。★ 首选卡以前只由
    ///   `refresh_decoder_cards` 在**进页**时刷，装完只刷了已安装卡 ⇒ 2026-10-29 用户报障：
    ///   "下载装好、图也能解了，可首选页的后缀集合是旧的，必须关掉设置窗再开"；
    /// - `invalidate_installed_cache`：插件页的已安装列表下次读盘（插件装完不失效会少一行）。
    ///
    /// 所以**旧的半刷函数 `decoder_refresh` 已删除**：这类"忘了刷另一半"不该靠后人记得，
    /// 从 API 上只留这一个入口，想漏也漏不掉。
    pub fn refresh_after_dir_change(&self, c: &Config) {
        refresh_catalogs();
        self.refresh_decoder_cards(c);
        // 下载卡也要一起重算：装完/卸载后「可下载 / 可升级」与按钮态都变了。
        // 旧实现只刷两张已安装卡，下载卡停在旧快照直到用户动搜索框（M50）。
        self.remote_recompute();
    }

    /// 一次目录扫描喂两张卡（已安装 + 首选解码器）。
    ///
    /// `list_decoders()` 会把目录里的每个 DLL 都 LoadLibrary 一遍；分头调两个 refresh 就是
    /// 把这份代价付两遍（切页卡顿的次要来源）。**两张卡永远一起刷**——它们是同一份扫描的
    /// 两个视图，只刷一张就是 2026-10-29 那个"装完能解、首选页还是旧的"报障。
    pub(crate) fn refresh_decoder_cards(&self, c: &Config) {
        let s = catalog::scan();
        self.decoder_refresh_from(&s);
        self.decode_refresh_from(&s, c);
    }

    fn decoder_refresh_from(&self, s: &catalog::Scan) {
        // ★ 计数不再在这里写：它是 `decoder_view` 的派生信号（未搜 = N 个、搜着 = M / N 个），
        //   这里只灌全量列表，计数随之重算——少一处"两边各算一次"的漂移面。
        let base = catalog::summary(s);
        let off = s.decoders.iter().filter(|p| !p.enabled).count();
        set(
            &self.decoder_state,
            if off > 0 {
                format!("{base}，{off} 个已停用")
            } else {
                base
            },
        );
        if self.decoders.get() != s.decoders {
            self.decoders.set(s.decoders.clone());
            // ★ 行集变了必须借**同值写** bump 搜索词版本：过滤视图是挂在搜索词上的
            //   派生信号（`Signal::set` 无条件自增版本并通知），不 bump 的话重扫/卸载
            //   之后视图仍停在上一次的行集上——表现为"文件删了、列表还挂着那一行"。
            let q = self.decoder_filter.get();
            self.decoder_filter.set(q);
        }
    }

    /// 扫解码器目录 → 重建「首选解码器」行 → 行信号单例对齐（新增建、消失删、现存回灌配置值）。
    ///
    /// `s` 由 [`Handles::refresh_decoder_cards`] 一次扫描提供；本函数自己不再扫目录。
    fn decode_refresh_from(&self, s: &catalog::Scan, c: &Config) {
        let rows = ext_rows_from(
            &s.decoders,
            &crate::core::formats::available_builtins()
                .copied()
                .collect::<Vec<_>>(),
            &c.decoders_preferred,
        );
        DECODE_ROWS.with(|m| {
            let mut g = m.borrow_mut();
            g.retain(|ext, _| rows.iter().any(|r| &r.ext == ext));
            for r in &rows {
                match g.get_mut(&r.ext) {
                    // 已有信号：快照换成新候选，显示值回灌配置（条目失效回落自动）。
                    Some(row) => {
                        row.ids = r.ids.clone();
                        if row.sig.get() != r.current {
                            row.sig.set(r.current);
                        }
                        row.last.set(r.current);
                    }
                    None => {
                        g.insert(
                            r.ext.clone(),
                            DecodeRow {
                                sig: signal(r.current),
                                ids: r.ids.clone(),
                                last: std::cell::Cell::new(r.current),
                            },
                        );
                    }
                }
            }
        });
        // 全量数据落位；派生过滤视图挂在搜索词版本上，行集变了要借**同值写**
        // bump 它（Signal::set 无条件自增版本并通知），派生重算逼 DynList 重排。
        let changed = self.ext_rows_all.get() != rows;
        if changed {
            self.ext_rows_all.set(rows.clone());
            let q = self.ext_filter.get();
            self.ext_filter.set(q);
        }
        if self.ext_count.get() != rows.len() {
            self.ext_count.set(rows.len());
        }
    }
}

/// 目录变了之后的**底层刷新**：解码线程重扫 + 插件列表缓存失效。
///
/// 不依赖设置窗是否开着——`poll_installs` 在窗关掉之后仍然要收尾（宿主的既有承诺），
/// 那条路径上只有这里能调。设置页还开着时，[`Handles::refresh_after_dir_change`] 在这个
/// 之上再补**两张卡的信号**（扫描只做一次：它把同一份 `catalog::scan()` 结果喂给两张卡）。
///
/// ★ 放这里而不是 `decoders`/`extensions`：那两个层**双向禁互引**（AGENTS §一），
/// 只有 ui 这一层同时看得到它们。
pub fn refresh_catalogs() {
    crate::decoders::request_rescan();
    crate::extensions::invalidate_installed_cache();
}

fn set(slot: &Signal<String>, v: String) {
    if slot.get() != v {
        slot.set(v);
    }
}

pub fn push_to_hub(hub: &Hub, c: &Config) {
    // 同 `runtime` 那条轮询的口径：`Handles` 是 `Copy`，拷出来再调，别让 `Ref` 跨过 `push`。
    let handles = hub.borrow().as_ref().copied();
    if let Some(h) = handles {
        h.push(c);
    }
}

fn sig(v: bool) -> Signal<bool> {
    signal(v)
}

/// 构建「设置」窗的请求（不依赖具体 ctx 类型）。
///
/// 抽出来是为了让**两条入口共用同一扇窗**：主窗热键/菜单走
/// [`open_settings`]（`EventCtx`），系统托盘右键「进入设置」走 `TrayCtx`。
/// 两者都只有 `open_window(WindowRequest)` 这一环是 ctx 相关的，其余（Handles
/// 单例的建立/回灌、捕获态复位、`Window` 构造）与此无关，故收进这里返回
/// `WindowRequest` 交给调用方 `open_window`。
pub(crate) fn settings_window(config: &Rc<RefCell<Config>>, hub: &Hub) -> WindowRequest {
    let hub: Hub = hub.clone();
    // 单例窗（.single("settings")）已开时 windui 只聚焦、content 不重建（windui
    // app/mod.rs 单例测试 builds==0）。每次开都另造一套信号会让「窗口握旧的、
    // runtime 同步读新的」——设置改动静默丢失。故只在首次开窗建 Handles；之后
    // 复用同一套信号并用最新配置回灌显示值（关窗期间窗外改过的配置随之跟上）。
    if hub.borrow().is_none() {
        let c = config.borrow();
        let (ext_rows_all, ext_filter, ext_view) = decode_signals();
        let (decoders, decoder_filter, decoder_view, decoder_count) = installed_signals();
        // 「可下载」的三件套：全量（网络来的）→ 搜索词 → 派生视图 + 派生状态行。
        let remote = signal(Vec::new());
        let remote_state: Signal<String> = signal(String::new());
        let (remote_filter, remote_view, remote_status) = remote_signals(remote, remote_state);
        let plugin = PluginUi::new(&c);
        // 卡片展开态初始值：直接读 ini 里那组"收起的卡"，别先全展开再等 `push` 收敛
        // （开窗那一帧会闪一下十张卡全摊开的样子）。
        let expanded = |card: Card| !c.ui_cards_collapsed.iter().any(|x| x == card.id());
        let h = Handles {
            stay: sig(c.stay_on_top),
            minimal_mode: sig(c.minimal_mode),
            checker: sig(c.checker),
            filmstrip: sig(c.filmstrip),
            long_fit: sig(c.long_image_fit),
            plugin_result_open: sig(c.plugin_result_open),
            long_image_preview: sig(c.long_image_preview),
            dcb: signal(c.dbl_click.index() as usize),
            slide_secs: signal(c.slide_interval.to_string()),
            anim_speed: signal(c.anim_speed.ui_index()),
            wheel: signal(c.wheel.index() as usize),
            ctrl_wheel: signal(c.ctrl_wheel.index() as usize),
            alt_wheel: signal(c.alt_wheel.index() as usize),
            shift_wheel: signal(c.shift_wheel.index() as usize),
            init_win: signal(c.init_window.ui_index()),
            borderless: sig(c.borderless),
            win_size: signal(format!("{}, {}", c.window_w, c.window_h)),
            prefetch: sig(c.prefetch),
            anim_autoplay: sig(c.anim_autoplay),
            to_tray: sig(c.close_to_tray),
            space_preview: sig(c.space_preview),
            space_hold_close: sig(c.space_hold_close),
            drag_image: sig(c.drag_image),
            show_toolbar_buttons: sig(c.show_toolbar_buttons),
            allow_multiple: sig(c.allow_multiple),
            opacity: signal(opacity_to_slider(c.opacity)),
            opacity_label: signal(format!("{}%", c.opacity)),
            tab: signal(TAB_OPTIONS),
            decoder_count,
            decoder_state: signal(String::new()),
            decoders,
            decoder_view,
            decoder_filter,
            decoders_seen: sig(false),
            remote,
            remote_state,
            install_progress: signal(None),
            remote_filter,
            remote_view,
            remote_status,
            plugin,
            ext_rows_all,
            ext_view,
            ext_count: signal(0),
            ext_filter,
            // 各张卡的初始展开态：按 ini 里那组"收起的卡"（空 = 全部展开）。
            card_installed: sig(expanded(Card::DecodersInstalled)),
            card_download: sig(expanded(Card::DownloadSubscriptions)),
            card_preferred: sig(expanded(Card::DecodersPreferred)),
            card_keys: sig(expanded(Card::KeysKeyboard)),
            card_mouse: sig(expanded(Card::KeysMouse)),
            card_plugins: sig(expanded(Card::KeysPlugins)),
            card_appearance: sig(expanded(Card::OptionsAppearance)),
            card_window: sig(expanded(Card::OptionsWindow)),
            card_browse: sig(expanded(Card::OptionsBrowse)),
            card_system: sig(expanded(Card::OptionsSystem)),
            card_ext_installed: sig(expanded(Card::PluginsInstalled)),
            card_ext_available: sig(expanded(Card::DownloadCatalog)),
            card_ext_audit: sig(expanded(Card::PluginsAudit)),
            ui_theme: signal(c.ui_theme.ui_index()),
            download_source: signal(c.download_source.ui_index()),
            update: UpdateState::new(),
        };
        drop(c);
        *hub.borrow_mut() = Some(h);
    } else {
        let c = config.borrow();
        let handles = hub.borrow().as_ref().copied();
        if let Some(h) = handles {
            h.push(&c);
            h.refresh_labels(&c);
            // 关窗期间解码器目录可能变过：让 tick 的 refresh_decoders 重扫一轮
            // （解码器列表与后缀行同扫，两处口径不会各停在不同时刻）。
            h.decoders_seen.set(false);
        }
    }

    // 快捷键捕获态（窗口级 on_shortcut 读它拦截下一键）+ 每行显示文本：取进程级
    // 单例（见 shortcuts_ui）。每次开窗先复位捕获、再把文本对回当前配置——单例
    // 窗已开时 content 不重建，只有现成这对信号能把状态拉平到旧树上。
    let (capturing, texts) = shortcuts_ui();
    capturing.set(None);
    sync_hotkey_texts(&config.borrow(), None, &texts);
    // m363：全局搜索浮层的信号单例（必须在窗口外建，content 闭包跑在 SignalScope 里）。
    let search = search_ui::search_ui();
    search.close();
    // 下载页信号同样在窗口外建好，避免落在 content 闭包的 SignalScope 里被回收。
    let _ = download_signals();
    // m363：静态表齐全性自检（缺登记只记日志）+ 动态行登记——
    // 快捷键动作名（纯静态可枚举，开窗时一次登记）。
    // 解码器 / 插件条目随各页构建时按当前视图登记（见 decoders_tab / extensions_tab）。
    search_index::check_static_coverage();
    for (i, a) in Action::ALL.iter().enumerate() {
        search_index::register_dynamic(a.name(), TAB_SHORTCUTS, "keys.keyboard", i + 1);
    }
    // ★ 插件快捷键的单例必须在这里建好：下面 `open_window` 的内容闭包运行在 windui 的
    //   `SignalScope` 里，在那儿首次创建的信号会归这扇窗所有、关窗即回收 —— 单例里
    //   留下死句柄，下次一读就 panic（2026-10-31 秒退的根因）。
    shortcuts::plugin_hk_bootstrap(&config.borrow());

    let config = config.clone();
    let cap_sc = capturing;
    let cfg_sc = config.clone();
    let texts_sc = texts.clone();
    let sc_search = search;
    // 设置窗只展示下载进度、消费清单刷新；安装结果由主 runtime 唯一消费。
    let hub_tick: Hub = hub.clone();
    let cfg_tick = config.clone();
    Window::new("设置", 640, 480)
        .resizable(false)
        .centered(true)
        .owned(true)
        .single("settings")
        .on_interval(Duration::from_millis(250), move |ctx| {
            // 先把句柄拷出来：`borrow()` 的临时量会活到整个 if-let 体，
            // 而下面 `decoder_install_done` / `remote_poll` 都会动信号（见 runtime 的同款注释）。
            let Some(h) = hub_tick.borrow().as_ref().copied() else {
                return;
            };
            // 进度先于结果落地：下载刚结束时 `progress()` 已经是 None，先把按钮从
            // 「100%」翻回静态文案，再让 `decoder_install_done` 按新装状态重画。
            let p = crate::decoders::install::progress().map(|p| {
                let pct = p.percent();
                (p.id, pct)
            });
            if h.install_progress.get() != p {
                h.install_progress.set(p);
                ctx.mark_dirty();
            }
            let mut dirty = false;
            if h.remote_poll() {
                dirty = true;
            }
            if h.plugin.poll() {
                dirty = true;
            }
            if download_signals().poll(&cfg_tick) {
                dirty = true;
            }
            if dirty {
                download_signals().enter(&cfg_tick.borrow());
                ctx.mark_dirty();
            }
        })
        // 捕获态：焦点在本窗口时，下一键被抓成一条 Hotkey 写回配置。**取消捕获**=点击别处
        // 使本框失焦（见 hotkey_box 的 on_blur），故这里不再把 Esc 当取消——Esc 是一个正常
        // 可绑定主键。纯修饰键等不构成主键的键被忽略（继续等下一键）。撞键由 set_binding 强制唯一。
        .on_shortcut(move |_ctx, ev| {
            // m363：Ctrl+K 打开设置全局搜索浮层。捕获态（宿主 / 插件的下一键录入）
            // 优先——用户在捕获框里正想绑 Ctrl+K 时不能被搜索抢走，故先判两处 capturing。
            let capturing_now = shortcuts::plugin_hk_ui()
                .and_then(|u| u.capturing.get())
                .is_some()
                || cap_sc.get().is_some();
            if !capturing_now && search_ui::open_shortcut(&sc_search, &ev) {
                return true;
            }
            // 插件快捷键：捕获目标记在另一个信号里（按插件 id），与主机快捷键互不干扰。
            // 写的是同一份 `plugins/<id>/settings.json` —— 这就是"两处同步"的实体：
            // 不是两份数据互相同步，而是**只有一个真源**。
            let plugin_cap = shortcuts::plugin_hk_ui();
            let capturing_plugin = plugin_cap.as_ref().and_then(|u| u.capturing.get());
            if let Some(id) = capturing_plugin {
                if !ev.pressed {
                    return true;
                }
                let Some(ki) = super::to_key_input(&ev) else {
                    return true;
                };
                let Some(hk) = Hotkey::from_event(&ki) else {
                    return true;
                };
                // m278：裸空格保留给「空格看图」，插件也不许占（钩子永不吞键，
                // 占了就是一次按键同时跑两件事）。拒绝后清捕获态，框回到「（空）」。
                if hk.is_reserved() {
                    log::warn!("插件快捷键：裸空格已保留给「空格看图」");
                    if let Some(u) = plugin_cap {
                        u.capturing.set(None);
                    }
                    let cfg = cfg_sc.borrow();
                    shortcuts::sync_plugin_hotkey_texts(&cfg, None);
                    return true;
                }
                let item = crate::extensions::plugin_hotkey_items(&cfg_sc.borrow())
                    .into_iter()
                    .find(|item| item.run_key == id);
                if let Some(item) = item {
                    if let Err(e) = crate::extensions::set_plugin_hotkey(
                        &cfg_sc.borrow(),
                        &id,
                        &item.key,
                        &hk.to_spec(),
                    ) {
                        log::warn!("插件「{id}」快捷键保存失败：{e}");
                    } else {
                        // 同一个键在宿主/别的插件里出现 ⇒ 旧的清空（最后绑定的人赢）。
                        crate::extensions::vacate_hotkey(&mut cfg_sc.borrow_mut(), &hk, Some(&id));
                    }
                }
                if let Some(u) = plugin_cap {
                    u.capturing.set(None);
                }
                // 两边文本都刷：宿主那一栏可能刚刚被清空。
                let cfg = cfg_sc.borrow();
                shortcuts::sync_plugin_hotkey_texts(&cfg, None);
                let (cap_host, texts_host) = shortcuts::shortcuts_ui();
                shortcuts::sync_hotkey_texts(&cfg, cap_host.get(), &texts_host);
                return true;
            }
            let Some(a_idx) = cap_sc.get() else {
                return false;
            };
            if !ev.pressed {
                return true;
            }
            let Some(ki) = super::to_key_input(&ev) else {
                return true;
            };
            let Some(hk) = Hotkey::from_event(&ki) else {
                return true;
            };
            // m278：宿主捕获同样不许抓裸空格。快捷键页里有只读行「空格看图 /
            // 空格（固定）」说明去向，这里只负责"抓到也不写回"。
            if hk.is_reserved() {
                log::warn!("快捷键：裸空格已保留给「空格看图」");
                cap_sc.set(None);
                sync_hotkey_texts(&cfg_sc.borrow(), cap_sc.get(), &texts_sc);
                return true;
            }
            let Some(a) = Action::from_index(a_idx) else {
                cap_sc.set(None);
                sync_hotkey_texts(&cfg_sc.borrow(), cap_sc.get(), &texts_sc);
                return true;
            };
            // 先清同键的旧持有者（宿主动作 + 插件），再绑 —— 顺序反了会把自己清掉，
            // 症状就是"很多键绑不上"（2026-10-31 实测）。见 `bind_host_action`。
            crate::extensions::bind_host_action(&mut cfg_sc.borrow_mut(), a, hk);
            cap_sc.set(None);
            sync_hotkey_texts(&cfg_sc.borrow(), cap_sc.get(), &texts_sc);
            shortcuts::sync_plugin_hotkey_texts(&cfg_sc.borrow(), None);
            true
        })
        .content(move || {
            let Some(h) = hub.borrow().as_ref().copied() else {
                return Element::label("设置已关闭");
            };
            let pages = [
                options_page(&h, config.clone()),
                shortcuts_page(&h, config.clone(), capturing, texts),
                extensions_page(&config, &h),
                download_page(&config, &h),
                about_page(&h),
            ];
            let mut stack = Element::stack().fill().weight(1.0);
            for (i, page) in pages.into_iter().enumerate() {
                let sel = h.tab;
                stack = stack.child(page.fill().visible_when(move || sel.get() == i));
            }
            let cfg_switch = config.clone();
            let on_switch: OnSwitch = {
                Rc::new(move |ctx, idx| {
                    if idx == TAB_EXTENSIONS {
                        // 进「扩展」页：已安装解码器与首选解码器共扫一次，
                        // 已安装插件只读本地目录，自检只读账本，全都零网络。
                        h.enter_decoders(&cfg_switch.borrow());
                        // 插件可能在设置窗关着时被自动隔离 / 外部增删：进页先重读，
                        // 否则「解除隔离」按钮永远不出现（M50）。
                        h.plugin.reload(&cfg_switch);
                        // F-04：只读运行记录同样在进页时取一次公开账本快照；
                        // `reload_audit` 不写盘、不联网，也不会改任何授权状态。
                        h.plugin.reload_audit();
                        ctx.mark_dirty();
                    } else if idx == TAB_DOWNLOADS {
                        // 进「下载」页只读本地订阅缓存，不自动联网；刷新与下载全靠显式点击。
                        download_signals().enter(&cfg_switch.borrow());
                        ctx.mark_dirty();
                    }
                })
            };
            let base = Element::row()
                .fill()
                .child(nav_rail(h.tab, on_switch))
                .child(stack)
                .bg(to_color(BG))
                .cross(Align::Stretch);
            // m363：Ctrl+K 搜索浮层叠在设置窗最外层节点上；popup 是锚点的实例方法，
            // 内容挂在最外层不进任何一页的滚动容器（否则浮层被页面裁剪）。
            base.popup(search.open, search_ui::build_popup_content(search, h))
        })
}

/// 安装收尾时**该说一句**的话（E29）。
///
/// 轮询挪到应用级那一拍之后，手上的 `ctx` 是应用级消息宿主自己的——框架只把窗口路径的
/// `DispatchResult.toast` 落成浮层，在宿主 ctx 上弹提示等于没弹。于是话先排在这里，由
/// **活动看图窗**的 `global_tick` 取走弹一次；一扇看图窗都没有时整批丢掉（用户
/// 2026-11-28 口径：零窗不弹提示，设置页信号与日志照写）。
const MAX_NOTICES: usize = 8;

fn notices() -> &'static Mutex<Vec<(String, bool)>> {
    static Q: OnceLock<Mutex<Vec<(String, bool)>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}

/// 排一句 `(正文, 是否错误档)`。满了丢最旧——提示是回声，账在日志里。
pub(crate) fn push_notice(text: String, err: bool) {
    let mut q = notices().lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= MAX_NOTICES {
        q.remove(0);
    }
    q.push((text, err));
}

/// 活动看图窗取走全部待弹的话（取走即空，一次不重复弹）。
pub fn take_notices() -> Vec<(String, bool)> {
    let mut q = notices().lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut *q)
}

/// 没有看图窗承载提示时丢弃。★ 不静默：这是"用户注定看不到"的那一类，得留一行。
pub fn clear_notices() {
    let dropped = take_notices().len();
    if dropped > 0 {
        log::info!("[install-notice] dropped={dropped} reason=no-viewer-window");
    }
}

/// 应用级轮询每 250 ms 消费一次；设置窗关着、甚至一扇看图窗都没有时也要收尾（E29）——
/// 启用、重扫、写配置都在这儿做完，只有"说一句"排进 `push_notice` 交给活动看图窗。
pub fn poll_installs(config: &Rc<RefCell<Config>>, hub: &Hub) {
    // 回调会写信号/配置，不能把 Hub 的 Ref 带进去。
    let h = hub.borrow().as_ref().copied();
    if let Some(out) = install::poll() {
        decoder_install_done(config, h, out);
    }
    if let Some(out) = crate::extensions::install::poll() {
        extensions_tab::plugin_install_done(config, h.map(|h| h.plugin), out);
    }
}

fn decoder_install_done(config: &Rc<RefCell<Config>>, h: Option<Handles>, out: install::Outcome) {
    if let Some(h) = h {
        h.install_progress.set(None);
    }
    match out.result {
        Ok(path) => {
            let disabled = {
                let mut c = config.borrow_mut();
                c.decoders_disabled.retain(|x| x != &out.id);
                c.decoders_disabled.clone()
            };
            crate::decoders::set_disabled(disabled);
            crate::core::config::mark_dirty();
            // ★ 底层刷新无条件跑：这个收尾函数存在的理由就是"设置窗关着也要收尾"。
            refresh_catalogs();
            if let Some(h) = h {
                // 两卡一起刷（2026-10-29 报障：只刷已安装卡 ⇒ 首选页的后缀集要关窗重开才更新）。
                h.refresh_decoder_cards(&config.borrow());
                h.remote_recompute();
            }
            log::info!("已安装解码器「{}」（{}）并启用", out.name, path.display());
            push_notice(format!("已安装「{}」并启用", out.name), false);
        }
        Err(msg) => {
            log::warn!("解码器下载失败（{}）：{msg}", out.id);
            if let Some(h) = h {
                h.set_remote_state("下载失败".to_string());
            }
            push_notice("下载失败".to_string(), true);
        }
    }
}

/// 从主窗（`EventCtx`）打开设置单例窗——真正建窗逻辑在 [`settings_window`]，
/// 这里只把请求交给当前 ctx。托盘那条入口见 [`crate::ui::tray`]。
pub fn open_settings(ctx: &mut EventCtx, config: &Rc<RefCell<Config>>, hub: &Hub) {
    let req = settings_window(config, hub);
    ctx.open_window(req);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 缩略图条是**一根 bool**：设置页勾选、右键勾选、快捷键 T 与 ini 都写同一位。
    /// 从反着的初值出发验证 sync 真的翻过来，再验证 push 把配置原样填回信号。
    #[test]
    fn filmstrip_toggle_roundtrips_through_the_ini_key() {
        for film in [false, true] {
            let mut c = Config {
                filmstrip: !film,
                ..Default::default()
            };
            let h = test_handles();
            h.filmstrip.set(film);
            let _ = h.sync(&mut c);
            assert_eq!(c.filmstrip, film, "sync 勾选态 {film}");

            let h2 = test_handles();
            h2.filmstrip.set(!film);
            h2.push(&c);
            assert_eq!(h2.filmstrip.get(), film, "push 勾选态 {film}");
        }
    }

    pub(crate) use super::test_handles;

    /// 出厂默认：设置页所有卡片收起，列表与 [`Card::ALL`] 一一对应（漏抄一边就红）。
    #[test]
    fn default_collapsed_cards_cover_every_registered_card() {
        let want: Vec<String> = Card::ALL.iter().map(|c| c.id().to_string()).collect();
        assert_eq!(
            Config::default().ui_cards_collapsed,
            want,
            "出厂 ui_cards 必须与 Card::ALL 一一对应"
        );
        let h = test_handles();
        h.push(&Config::default());
        assert!(
            Card::ALL.into_iter().all(|c| !h.card(c).get()),
            "出厂配置推给句柄后所有卡都应收起"
        );
    }

    /// 设置页卡片的展开态落盘（m243）：界面 → 配置按 [`Card::id`] 收集，配置 → 界面按
    /// 同一张表回填。两向合起来才是用户要的"关窗再开还是刚才那样"。
    #[test]
    fn card_states_round_trip_through_config() {
        // 从"全展开"起步（用户把出厂全收起的卡逐张点开后的状态）。
        let h = test_handles();
        let mut c = Config::default();
        c.ui_cards_collapsed.clear();
        h.push(&c);
        h.sync(&mut c);
        assert!(
            c.ui_cards_collapsed.is_empty(),
            "全展开时盘上不该有收起的卡"
        );
        // 收起四张，**故意选不同页**：枚举与字段要是按位置瞎对，这几行会串页。
        h.card(Card::OptionsWindow).set(false);
        h.card(Card::PluginsAudit).set(false);
        h.card(Card::DownloadSubscriptions).set(false);
        h.card(Card::DownloadCatalog).set(false);
        h.sync(&mut c);
        assert_eq!(
            c.ui_cards_collapsed,
            vec![
                "options.window".to_string(),
                "plugins.audit".to_string(),
                "download.subscriptions".to_string(),
                "download.catalog".to_string()
            ],
            "收起集必须按 Card::ALL 的顺序落进 ui_cards"
        );
        // 再跑一帧不许重复标脏——`sync` 是每帧轮询，标脏就是每帧重绘 + 每帧落盘。
        assert!(!h.sync(&mut c), "状态没变时 sync 不许标脏");
        // 配置 → 界面：换一套信号模拟"关窗再开"，`push` 得把那四张重新收起来。
        let h2 = test_handles();
        h2.push(&c);
        assert!(
            !h2.card(Card::OptionsWindow).get(),
            "重开设置页时 options.window 应仍是收起"
        );
        assert!(!h2.card(Card::PluginsAudit).get());
        assert!(!h2.card(Card::DownloadSubscriptions).get());
        assert!(!h2.card(Card::DownloadCatalog).get());
        assert!(h2.card(Card::KeysMouse).get(), "没被收起的卡必须展开");
        // ini 里那串清掉（用户手删 / 全部展开）⇒ 下一次 push 全部恢复展开。
        c.ui_cards_collapsed.clear();
        h2.push(&c);
        assert!(
            h2.card(Card::OptionsWindow).get(),
            "ui_cards 清空后所有卡都该展开"
        );
    }

    /// 设置窗关着（`ui = None`）时插件安装收尾：启用必须落地，那句"该说一句"的话排队
    /// 给活动看图窗（E29）。
    /// ★ 这里**不再借任何窗口 ctx**——旧写法非要有枚 `EventCtx` 才能编译，而那正是
    ///   "收尾被拴在某一扇窗上"的形状；轮询搬到应用级那一拍之后，收尾与有无看图窗无关。
    #[test]
    fn host_audit_plugin_install_without_hub_enables_and_queues_the_notice() {
        let cfg = Rc::new(RefCell::new(Config::default()));
        cfg.borrow_mut().extensions_disabled = vec!["test-plugin".into()];
        clear_notices();
        extensions_tab::plugin_install_done(
            &cfg,
            None,
            crate::extensions::install::Outcome {
                id: "test-plugin".into(),
                name: "test".into(),
                result: Ok(()),
            },
        );
        assert!(
            cfg.borrow().extensions_disabled.is_empty(),
            "启用这一步不许因为没窗而跳过"
        );
        let q = take_notices();
        assert_eq!(q.len(), 1, "成功也要有一句（设置窗关着时它是唯一的证据）");
        assert_eq!(q[0].0, "已安装插件：test");
        assert!(!q[0].1, "成功不算错误档");

        extensions_tab::plugin_install_done(
            &cfg,
            None,
            crate::extensions::install::Outcome {
                id: "test-plugin".into(),
                name: "test".into(),
                result: Err("private detail".into()),
            },
        );
        let q = take_notices();
        assert_eq!(q[0].0, "下载失败", "只给人话，原文进日志");
        assert!(q[0].1, "失败必须走错误档");
    }

    /// 解码器那一侧同形：启用 + 重扫落地，提示排队；错误原文不外泄。
    #[test]
    fn host_audit_decoder_install_without_hub_enables_and_queues_the_notice() {
        let cfg = Rc::new(RefCell::new(Config::default()));
        cfg.borrow_mut().decoders_disabled = vec!["test-decoder".into()];
        clear_notices();
        decoder_install_done(
            &cfg,
            None,
            install::Outcome {
                id: "test-decoder".into(),
                name: "test".into(),
                result: Ok("test_1.dll".into()),
            },
        );
        assert!(cfg.borrow().decoders_disabled.is_empty());
        let q = take_notices();
        assert_eq!(q[0].0, "已安装「test」并启用");
        assert!(!q[0].1);

        decoder_install_done(
            &cfg,
            None,
            install::Outcome {
                id: "test-decoder".into(),
                name: "test".into(),
                result: Err("private detail".into()),
            },
        );
        let q = take_notices();
        assert_eq!(q[0].0, "下载失败");
        assert!(q[0].1);
    }

    /// 五个标签页的首元素顶距必须统一：每个页的首内容元素（scroll 内层 col 的首子，
    /// 或 col 的首子）顶缘 = 页面顶缘 + `PAGE_TOP_MARGIN`。任何页给首元素额外加顶距
    /// （旧版解码器头部 `.padding_xy(0,8)` 把按钮下压 8px、各页顶距不齐的根因）都会判红。
    ///
    /// ★ 同轮加验「垂直滚动条靠右」全 UI 不变量（2026-10-17 用户口径）：windui 把滚动条
    /// 钉在**滚动节点自身**的 `abs.right()` 上（padding 只收内容、不收节点边），所以滚动
    /// 条贴右窗缘 ⇔ 滚动节点贴右窗缘。options/shortcuts/about 的滚动节点就是页根
    /// （`Element::scroll().fill()`）；decoders/decode 用 `list_signal` 自带滚动，滚动
    /// 节点 = 页 col 的最后一个子。任何页的滚动节点右缘比窗口右缘（640）早收线都判红——
    /// 这正是解码器/解码两页曾把左右 pad 挂在外层 col 上时滚动条悬空 16px 的病灶形状。
    #[test]
    fn settings_tab_first_rows_top_align() {
        use windui::core::Tree;
        use windui::text::NullTextEngine;

        let config = Rc::new(RefCell::new(Config::default()));
        let h = test_handles();
        let (capturing, texts) = shortcuts_ui();
        let pages: Vec<Element> = vec![
            options_page(&h, config.clone()),
            shortcuts_page(&h, config.clone(), capturing, texts),
            extensions_page(&config, &h),
            download_page(&config, &h),
            about_page(&h),
        ];
        let mut stack = Element::stack().fill().weight(1.0);
        for p in pages {
            stack = stack.child(p.fill());
        }
        let ui = Element::row()
            .fill()
            .child(Element::leaf().width(88).height_match())
            .child(stack);

        let mut tree = Tree::new();
        let root = ui.build(&mut tree);
        tree.root = Some(root);
        let size = Size::new(640, 480);
        tree.layout_root(size, &mut NullTextEngine);

        let stack_id = tree.get(root).expect("row 根").children[1];
        let named = [
            (0usize, "options"),
            (1, "shortcuts"),
            (2, "extensions"),
            (3, "download"),
            (4, "about"),
        ];
        for (i, name) in named {
            let page_id = tree.get(stack_id).expect("stack").children[i];
            let page_abs = tree.abs_bounds(page_id);
            // 首内容元素：scroll 页面 children[0] 是内层 col（其首子才是内容）；
            // col 页面 children[0] 即内容。统一取「带 padding 容器的直接首子」。
            let kids = &tree.get(page_id).expect("page").children;
            let first = if kids.len() == 1 && tree.get(kids[0]).expect("inner").children.len() > 1 {
                tree.get(kids[0]).expect("inner").children[0]
            } else {
                kids[0]
            };
            let top = tree.abs_bounds(first).y;
            assert_eq!(
                top,
                page_abs.y + PAGE_TOP_MARGIN,
                "{name} 首行顶距应为 PAGE_TOP_MARGIN({})，实为 {}（各页顶距必须统一）",
                PAGE_TOP_MARGIN,
                top - page_abs.y
            );
            // 滚动条靠右不变量：本页「承载滚动的那个节点」的绝对右缘必须等于窗口右缘。
            // 四页现在都是 `Element::scroll()` 当页根（解码器页里的三张卡按内容堆叠，
            // 不再自带滚动容器），所以滚动节点一律就是页根。
            let scroll_id = page_id;
            assert_eq!(
                tree.abs_bounds(scroll_id).right(),
                size.w,
                "{name} 的滚动节点右缘应贴窗口右缘（滚动条就画在这里）；\
                 差值 {} = 该页左右留白又被挂回外层容器了",
                size.w - tree.abs_bounds(scroll_id).right()
            );
        }
    }

    /// 「选项」页 m224 分组：四张卡、15 行一项不少、折叠是活开关。
    ///
    /// ★ 折叠判据落在**卡片自己**的高度上（`CARD_HEADER_H`），不落在正文 bounds：
    ///   windui 的 `visible_when(false)` 只把节点从可见子表里摘掉，上一帧量到的
    ///   bounds 原样留着（与 shortcuts 页那条折叠用例同一口径）。
    #[test]
    fn options_page_four_cards_hold_all_rows_and_collapse() {
        use windui::core::Tree;
        use windui::text::NullTextEngine;

        let h = test_handles();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let ui = options_page(&h, cfg).fill();
        let mut tree = Tree::new();
        let root = ui.build(&mut tree);
        tree.root = Some(root);
        let size = Size::new(640, 480);
        tree.layout_root(size, &mut NullTextEngine);

        let inner = tree.get(root).expect("scroll").children[0];
        let cards = tree.get(inner).expect("页 col").children.clone();
        assert_eq!(
            cards.len(),
            4,
            "选项页应有四张卡：看图 / 界面 / 窗口 / 系统"
        );
        // m244：系统与网络卡 2→3（新增「文件关联」入口行——它没有 ini 键，状态住注册表）。
        // m246：外观卡 5→6（补「缩略图条」），整页 17→18 行。
        // m253：外观卡 6→7（补「缩略图条在左侧」），整页 18→19 行。
        // m262：外观卡 7→6（勾选 + 位置下拉合成三选一），整页 19→18 行。
        // m266：图片预读「系统与网络」→「看图」，两卡 3/4 变 2/5，整页仍 18 行。
        // m269：窗口卡 5→6（新增「无边框」），启动窗口同时收成二选一；整页 18→19 行。
        // m273：只重排窗口卡与看图卡的卡内项序、第三张卡改名「看图」——**行数一个没变**，
        //   所以下面这组数是"重排没顺手丢一项 / 没顺手多塞一项"的守门员。
        // m324：看图卡 5→6（新增「长按空格松手收起」），整页 19→20 行。
        // m328：外观→界面（看图保持原名，只搬走空格两项到窗口）；
        //   四卡 6/6/6/2 → 4/6/8/2，整页仍 20 行。
        // m332：看图卡 4→5（新增「播放倍速」，m335 改名「动图/文档播放速度」），
        //   整页 20→21 行。
        // m334：看图卡 5→6（新增「动图/文档自动播放」），整页 21→22 行。
        // m335：速度行与「幻灯片间隔」交换，行数不变。
        // 2026-12-12：撤掉贴左方案，缩略图条三选一改回勾选——仍是同一行，行数不变。
        // m392：看图卡 +1（新增「插件结果自动打开」勾选，与 scan open.url 同口径的开关），整页 22→23 行。
        // m393（C9）：看图卡再 +1（新增「大图预览先出」开关），整页 23→24 行。
        // 2026-12-22：「下载源」从选项 ▸ 系统移到「关于 ▸ 版本更新」下拉，系统卡 2→1，整页 24→23。
        // 2026-12-28：整份「恢复默认设置」从快捷键页迁进系统卡，系统卡 1→2（+1 条收起时不占高的
        // 两步确认条 = 3 个子节点），整页 23→24 项。
        let want = [8, 6, 8, 3];
        let mut rows = 0;
        for (i, (card, n)) in cards.iter().zip(want).enumerate() {
            let node = tree.get(*card).expect("卡");
            assert_eq!(
                node.children.len(),
                2,
                "卡 {i} 应为「标题条 + 正文」两个子节点"
            );
            let body = node.children[1];
            let got = tree.get(body).expect("正文").children.len();
            assert_eq!(got, n, "卡 {i} 行数不对（分组串位了？）");
            rows += got;
        }
        assert_eq!(
            rows - 1,
            24,
            "24 项一项都不能在分组里丢（系统卡末子是确认条，不是设置行）"
        );

        // m328：卡序变成 看图 / 界面 / 窗口 / 系统，窗口卡是第 3 张。
        let expanded_card_h = tree.get(cards[2]).expect("窗口卡").bounds.h;
        let expanded_content_h = tree.get(root).expect("页面").content_h;
        h.card_window.set(false);
        tree.layout_root(size, &mut NullTextEngine);
        assert_eq!(
            tree.get(cards[2]).expect("窗口卡").bounds.h,
            CARD_HEADER_H,
            "收起「窗口」后卡片应只剩标题条那么高"
        );
        assert!(
            tree.get(root).expect("页面").content_h < expanded_content_h,
            "收起一张卡后整页内容高度应下降"
        );
        h.card_window.set(true);
        tree.layout_root(size, &mut NullTextEngine);
        assert_eq!(
            tree.get(cards[2]).expect("窗口卡").bounds.h,
            expanded_card_h,
            "再点「窗口」应展开回原高"
        );
    }

    /// E29 那张话队：一次取空、按上限丢最旧、`clear_notices` 整批丢弃。
    /// ★ 本用例是队里唯一的写者（`poll_installs` 在测试里不会被调），所以不额外上锁；
    ///   哪天有第二个写者进来，按 `decoders::tests` 的 `GLOBAL_STATE_LOCK` 那一条做。
    #[test]
    fn install_notices_drain_once_and_drop_the_oldest() {
        clear_notices();
        assert!(take_notices().is_empty(), "起点必须是空队");

        push_notice("已安装「a」并启用".to_string(), false);
        push_notice("下载失败".to_string(), true);
        let got = take_notices();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], ("已安装「a」并启用".to_string(), false));
        assert_eq!(got[1], ("下载失败".to_string(), true), "错误档要跟着走");
        assert!(take_notices().is_empty(), "取走即空，不许同一句话弹两遍");

        for i in 0..(MAX_NOTICES + 3) {
            push_notice(format!("n{i}"), false);
        }
        let got = take_notices();
        assert_eq!(got.len(), MAX_NOTICES, "队列必须有界（这是进程级静态）");
        assert_eq!(got.first().unwrap().0, "n3", "满了丢最旧，不是丢最新");

        push_notice("last".to_string(), true);
        clear_notices();
        assert!(take_notices().is_empty(), "零看图窗时整批丢弃");
    }
}
