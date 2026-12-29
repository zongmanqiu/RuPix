//! 运行时装配：常驻应用宿主 + 多个看图窗口 + 16ms 兜底轮询。
//!
//! 分层位置：`runtime` 是最顶层，允许引 windui（`ui`/`platform` 之外的最后接线点）。
//! 元素树在 `ui::window`，状态机在 `core::viewer`，解码在 `core::decode` + 解码器层——
//! 本模块只负责把它们接到 windui 的事件循环上。
//!
//! # 一个进程、一个托盘、N 个窗口（2026-11-04 用户裁定）
//!
//! 「多开」的口径是**窗口可以有多个，但进程与系统托盘都只有一个**。所以这里不再有
//! "主窗"这个概念：装配走 windui 的常驻模式（[`App::run_resident`]）——不建主窗，托盘
//! 挂在应用级消息宿主上，界面全部由 [`Window`] 按需建出、关掉即销毁。
//!
//! 由此得到三条硬性质，改代码时别推翻：
//!
//! 1. **每个看图窗口是平等的**：关掉任意一个只销毁它自己，没有"关错了就退程序"。
//! 2. **托盘只有一个**：它属于应用（进程），不属于任何窗口。窗口全关时托盘还在
//!    （`close_to_tray` 开着）或进程直接退出（关着）。
//! 3. **窗口状态必须一窗一份**：viewer / chrome / 解码线程 / 目录监视 / 差分量全在
//!    [`WinRt`] 里；跨窗口唯一的只有 [`Shared`]（配置、设置页句柄、窗口注册表）。
//!
//! # 时序
//!
//! 解码线程在窗口内容树建好之前就必须起好（`Viewer` 构造要它），而结果通道先建；
//! 每个窗口一条解码线程、一份回程（`DecodeSink`：Meta 通道 + 唤醒），互不串台。
//! ★ **契约边界（2026-11-05 裁决：按 DLL 串行，m229 落地）**：每 worker 一份私有后端 ⇒ 多开时
//! 两窗真并行解；同一枚 DLL 靠 per-DLL 有界等待的锁收口。正本 `docs/架构总览.md` §二。
//!
//! ★ m318：m90 的"回包直接叫醒一帧"在常驻多窗模式下已恢复——解码线程回包后
//! 按窗补投 `WM_TIMER`（[`crate::platform::window_wake`]），目标窗的 `on_interval`
//! 立即跑一拍；16ms 轮询仍是动画节拍与兜底。多窗互不误唤醒，单窗时代的"半拍"代价不再需要。

/// 默认打开方式的自愈调度（m314：启动满 60 秒首查，之后每 60 分钟）。
pub mod assoc;
/// 宿主本体自更新的后台编排（检查 / 下载 / 进程外覆盖）。
pub mod update;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windui::core::EventCtx;
use windui::prelude::*;

use crate::core::config::{Config, InitWindow};
use crate::core::decode::{DecodeSink, Decoder, Done, MetaEvent};
use crate::core::session::{PanelCloseReason, ViewModel};
use crate::core::viewer::Viewer;
use crate::extensions::session::BuiltinPanelProbe;
use crate::platform::dir_watch::{DirEvent, DirWatcher};
use crate::ui::canvas::handle_key;
use crate::ui::chrome::{Chrome, CopyWait};
use crate::ui::companion::{pair_step, Pane};
use crate::ui::settings::Hub;
use crate::ui::view_model::ViewModelCard;
use crate::ui::window::build_root;

/// 兜底轮询的间隔（悬浮层显隐 / 启动动作补刀 / 回包收取 / 动画节拍）。
///
/// 请求值 16 ms 只是名义值：Windows 定时器按 15.6 ms 量化，`SetTimer(16)` 实际约
/// 31 ms 一拍。它是动画节拍与兜底；主画面回包另有按窗唤醒（见模块头与
/// [`crate::platform::window_wake`]），不再等这一拍。
const POLL: Duration = Duration::from_millis(16);

/// 唤醒目标 interval 的周期。它只用于让 windui 注册第二个 `WM_TIMER` id；
/// 平时一小时才自然触发一次，真正的用途是解码线程 `PostMessage` 投它。
const WAKE_KEEPALIVE: Duration = Duration::from_secs(3600);
/// [`WAKE_KEEPALIVE`] 在窗口 `on_interval` 注册顺序里的平台 id（1 起 = 下标 + 1）。
/// 本窗只注册 `POLL`（id 1）和它（id 2）；增减 interval 必须同步改这里。
const WAKE_TIMER_ID: u32 = 2;

/// 窗口标题。所有看图窗口同一个名字：任务栏靠缩略图区分，标题栏是我们自绘的。
const TITLE: &str = "RuPix";

/// 建窗后补刀的启动动作（配置里定不下来的、只能在运行期下发的窗口操作）。
///
/// 为什么是队列而不是两个布尔旗：windui 的 `EventCtx` **只有一个窗口操作槽**
/// （`EventOutcome::window_op: Option<WindowOp>`），同一次分发里第二次请求会把
/// 第一次直接顶掉。启动首帧同时要发"置顶"和"不透明度"，后者把前者盖了——
/// 表现就是"设置里勾了启动时置顶，窗口没置顶、右键菜单里也没勾"。
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartOp {
    Topmost,
    Maximize,
}

/// WindowOp 是单槽；返回实际是否提交，调用者据此更新 applied/pending。
fn submit_window_op(
    ctx: &mut EventCtx,
    window_op_sent: &mut bool,
    send: impl FnOnce(&mut EventCtx),
) -> bool {
    if *window_op_sent {
        return false;
    }
    send(ctx);
    *window_op_sent = true;
    true
}

/// 还原固定尺寸只适用于固定尺寸档；最大化档由系统还原（2026-11-15 全屏退役，
/// 原「全屏档自己管还原」判据随全屏删除）。
fn needs_restored_size(was_maximized: bool, maximized: bool, mode: InitWindow) -> bool {
    was_maximized && !maximized && mode == InitWindow::Fixed
}

/// 「图片尺寸」档的窗口客户区：图片原始像素等比缩进工作区（m269 起，m271 归到
/// `InitWindow::Natural` 这一档，不再由无边框触发）。
///
/// ★ 等比是硬要求：框架 `set_client_size` 分别夹宽高，直接丢 6000×4000 会变成
///   1920×1080 的 16:9 窗口，「窗口形状 = 图片形状」就不成立。下限 100 与
///   `.min_size(100, 100)` 对齐；小图整体放大到最短边 100，仍然保形。
fn fit_image_into(w: u32, h: u32, max_w: u32, max_h: u32) -> (i32, i32) {
    let (mw, mh) = (max_w.max(100) as f64, max_h.max(100) as f64);
    let (fw, fh) = (w.max(1) as f64, h.max(1) as f64);
    let s = (mw / fw).min(mh / fh).min(1.0);
    let (mut cw, mut ch) = ((fw * s).round(), (fh * s).round());
    // 极端宽高比（1×100000）会把短边算成 0，随后 `100.0/cw` 是 inf、尺寸饱和成
    // i32::MAX。先把两边夹到至少 1。
    cw = cw.max(1.0);
    ch = ch.max(1.0);
    let s_min = (100.0 / cw).max(100.0 / ch);
    if s_min > 1.0 {
        cw *= s_min;
        ch *= s_min;
    }
    (cw.round().max(1.0) as i32, ch.round().max(1.0) as i32)
}

fn fit_image_to_work_area(w: u32, h: u32) -> (i32, i32) {
    let (aw, ah) = crate::platform::window_frame::work_area();
    fit_image_into(w, h, aw, ah)
}

fn apply_pending_window(
    ctx: &mut EventCtx,
    sent: &mut bool,
    pending: &Cell<Option<(InitWindow, u32, u32)>>,
    applied: &Cell<(InitWindow, u32, u32)>,
) -> bool {
    let Some(cur @ (mode, w, h)) = pending.get() else {
        return false;
    };
    let ws = ctx.window_state();
    if *sent {
        return false;
    }
    let completed = match mode {
        // 最大化档：已最大化即完成并消费待办——windui `maximize` 本就「已最大化则
        // 无操作」，但不消费会让一枚永远消费不掉的待办占着这条通道。
        InitWindow::Maximized => ws.maximized || submit_window_op(ctx, sent, |ctx| ctx.maximize()),
        // 尺寸两档在最大化形态下不成立：等还原之后再发（原「先退全屏」特判随全屏退役删除）。
        _ if ws.maximized => false,
        InitWindow::Fixed => {
            let (fw, fh) = crate::platform::window_frame::frameless_frame();
            submit_window_op(ctx, sent, |ctx| {
                ctx.set_window_size(w as i32 - fw, h as i32 - fh)
            })
        }
        // 「图片尺寸」档不在这条路上量尺寸：窗口要等解码知道图多大才算得出来，
        // 由 `on_frame` 里的 `natural_size` 账每帧跟（换图才动手）。这里直接算完成，
        // 免得一枚永远消费不掉的待办占着唯一的窗口操作槽。
        InitWindow::Natural => true,
    };
    if completed {
        pending.set(None);
        applied.set(cur);
    }
    completed
}

/// 关窗裁决的三条去路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseAction {
    /// 取消这次关闭：既不关窗，也不隐藏（锁定态）。
    Cancel,
    /// 关掉这个窗口，进程继续（还有别的窗口，或「关闭到托盘」要求进程留在托盘）。
    Close,
    /// 关掉这个窗口，并且这是最后一个 → 整个进程退出。
    Quit,
}

/// 关窗裁决（`on_close_request` 的纯逻辑部分）：优先级 = 锁定 > 还有别的窗口 > 托盘 > 退出。
///
/// 单独成函数只为一件事——**可测**。多窗口之后这里多了一条判据（"还有别的窗口"），
/// 而它藏着一个不显眼的坑：若只看 `close_to_tray`，用户关掉三扇窗里的第一扇就会把整个
/// 程序带走。写死在闭包里就没人测得出来。
fn close_action(locked: bool, others_open: bool, close_to_tray: bool) -> CloseAction {
    if locked {
        CloseAction::Cancel
    } else if others_open || close_to_tray {
        // `close_to_tray` = 进程留在托盘（图标常显），窗口本身照样关掉：现状那条
        // "隐藏窗口 + 清图"的老路在多窗口下没法公平表达（隐藏的是哪一扇？），
        // 而它当初换来的是"唤回来是空窗"——现在关窗后再开也是空窗，观感一致。
        CloseAction::Close
    } else {
        CloseAction::Quit
    }
}

/// 把配置里的极简模式差分推给当前窗口；返回窗口态是否真的翻了（要不要重绘）。
///
/// ★ 判据是 `applied`（上次从配置推出去的值），**不是** `chrome.minimal_mode` 现值：
/// m330 起菜单 / 快捷键 / 设置页三处入口都写配置，本来可以拿现值比；保留 `applied`
/// 是为了**配置没变就不碰窗口**——`Signal::set` 是 App 级标脏，每帧写一次等于永久重绘。
/// 直接改 `chrome`（旧版菜单路径 / 测试）也不会被覆盖回去（m51-D 的老不变量）。
fn apply_minimal_mode(chrome: &Chrome, want: bool, applied: &Cell<bool>) -> bool {
    if applied.get() == want {
        return false;
    }
    applied.set(want);
    let changed = chrome.minimal_mode.get() != want;
    chrome.minimal_mode.set(want);
    changed
}

/// 切图后把旋转角度归零、重新绑到当前这张图；返回是否真的换过绑定。
///
/// ★ m329：角度是**按图**的（`rotate_path` 绑定，与 `LiveTint.path` 同一条判据）。
///   换图时只让绘制层"按 0° 画"是不够的：打开着的旋转窗还显示旧角度，改它也不会
///   作用于新图——用户看到的是一个"没有作用对象"的窗。所以这里把信号也归零，
///   stepper 下一拍跟着跳回 0，窗继续对当前图有效。
///
/// `rotate_base`（取消基线）一起归零：切图后「取消」应该回到新图的 0°，
/// 不能把上一张的角度盖过来。
fn note_image_change(last: &RefCell<Option<PathBuf>>, current: &Option<PathBuf>) -> bool {
    let mut slot = last.borrow_mut();
    if slot.as_deref() == current.as_deref() {
        return false;
    }
    *slot = current.clone();
    true
}

fn view_title(view: &ViewModel) -> String {
    match view {
        ViewModel::Text(v) => v
            .title
            .clone()
            .unwrap_or_else(|| "内置参考面板".to_string()),
        ViewModel::Table(v) => v.title.clone().unwrap_or_else(|| "订阅状态".to_string()),
        ViewModel::Form(v) => v.title.clone().unwrap_or_else(|| "参数".to_string()),
        ViewModel::Image(v) => v.title.clone().unwrap_or_else(|| "图片视图".to_string()),
        ViewModel::Region(v) => v.title.clone().unwrap_or_else(|| "区域标注".to_string()),
    }
}

/// 把当前图 / 关闭事件只投给声明了订阅的内置参考面板，并把产出的 ViewModel 交给信息面板。
fn sync_builtin_panel(
    chrome: &Chrome,
    panel: &RefCell<BuiltinPanelProbe>,
    generation: &Cell<u64>,
    current: &Option<PathBuf>,
) -> bool {
    if let Some(path) = current {
        let gen = generation.get().saturating_add(1);
        generation.set(gen);
        let path_text = path.to_string_lossy().into_owned();
        let events = panel.borrow_mut().on_current_image(&path_text, gen);
        if events.is_empty() {
            return false;
        }
        let cards: Vec<ViewModelCard> = {
            let panel = panel.borrow();
            panel
                .views()
                .iter()
                .enumerate()
                .map(|(index, view)| ViewModelCard {
                    key: format!("rupix.builtin.panel:{index}"),
                    title: view_title(view),
                    view: view.clone(),
                })
                .collect()
        };
        chrome.info.set_panel_views(cards);
        true
    } else {
        let events = panel.borrow_mut().on_close(PanelCloseReason::ImageClosed);
        if events.is_empty() {
            return false;
        }
        chrome.info.set_panel_views(Vec::new());
        true
    }
}

/// 换图时关掉**绑定在旧图上的表单窗**：跳转与 RAW 参数。
///
/// 两个窗都是"打开时把旧图的数字抄进输入框、提交时按旧图解释"的一次性表单：
/// - 跳转：`count` / 单位是打开那一刻的，换图后校验的是旧总数；
/// - RAW 参数：提交会 `viewer.open(旧 path)`，把画面拉回旧文件。
///
/// 它们不像属性卡那样每帧刷新（`refresh_metadata_if`），也不像旋转窗那样可以
/// 重绑（正在输的数字属于旧图），所以换图即关——下一次点入口按新图重建。
/// ★ 辅图版跳转（`goto-companion`）不在此列：它绑的是右栏辅图，辅图可能被钉住不随
///   主图翻；主图的 `ctx` 也关不掉它，强行关会在"钉住辅图"时误伤。
fn close_image_bound_forms(ctx: &mut EventCtx, viewer: &Rc<RefCell<Viewer>>) {
    let scope = crate::ui::singleton::window_scope(viewer);
    for name in ["goto", "raw-params"] {
        let key = crate::ui::singleton::scoped(name, scope);
        if windui::event::window_open(&key) {
            ctx.close_window(&key);
        }
    }
}

fn rebind_rotate(chrome: &Chrome, current: Option<&std::path::Path>) -> bool {
    if chrome.rotate_path.get().as_deref() == current {
        return false;
    }
    chrome.rotate_deg.set(0.0);
    chrome.rotate_base.set(0.0);
    chrome.rotate_seen.set(0.0);
    chrome
        .rotate_path
        .set(current.map(std::path::Path::to_path_buf));
    true
}

/// 把三个会话态（棋盘格 / 缩略图条 / 锁定）从配置对齐到当前窗口。
///
/// 与极简模式不同，这里**直接拿配置当真值**：三个开关的所有入口（菜单、浮条、
/// 标题栏、键盘）都当场写配置并推设置页（m53-L），不存在"只改窗口不改配置"的
/// 临时态，所以不存在把用户操作每帧覆写回去的风险。
fn apply_session_flags(chrome: &Chrome, cfg: &Config, seen_gen: &std::cell::Cell<u64>) -> bool {
    // 多窗口：`set_*` 只有第一个窗口看得到 changed=true，其余窗口靠全局代次
    // 知道自己也该重绘（2026-11-24 审计 M09）。
    let gen = crate::ui::chrome::session_flags_gen();
    let mut changed = seen_gen.replace(gen) != gen;
    // m245：按钮显隐是全局配置的运行时镜像；值变了也要标脏，否则切换后不重绘。
    changed |= crate::ui::chrome::set_toolbar_buttons(cfg.show_toolbar_buttons);
    // m269：形态开关也是全局镜像；值变了要标脏，否则切换后不重绘、热区也还旧着。
    changed |= crate::ui::chrome::set_borderless(cfg.borderless);
    // 无边框不开放主辅视图：进入这个形态时把会话态收回单图，
    // 否则隐藏的辅图仍会影响步长/快捷键，留下一套看不见的旁路。
    if cfg.borderless && chrome.companion.get() {
        chrome.companion.set(false);
        chrome.active_pane.set(Pane::Primary);
        changed = true;
    }
    let was_strip = chrome.filmstrip.get();
    for (slot, want) in [
        (&chrome.checker, cfg.checker),
        (&chrome.filmstrip, cfg.filmstrip),
        (&chrome.locked, cfg.locked),
    ] {
        if slot.get() != want {
            slot.set(want);
            changed = true;
        }
    }
    // m254：条刚被打开、且现在是开着的 ⇒ 请 `paint` 检查一次
    // 「放不下就先放大窗口」。只置一次，消费即清（见 `Chrome::strip_fit_request`）。
    if chrome.filmstrip.get() && !was_strip {
        chrome.strip_fit_request.set(true);
    }
    changed
}

/// 把配置里的看图窗口配色推给渲染令牌（全局 `AtomicU8`）+ 框架主题源，返回**是否真的变了**。
///
/// 与 [`apply_session_flags`] 分开成两个函数，因为它们的真值来源不同：那三个开关是
/// 窗口自己的信号（有"只改窗口不落盘"的临时态需要小心），主题则**只有配置一个真值**，
/// 令牌层是它的一次投影。分开还让测试能单独验"同值不重复重绘"。
///
/// 每帧调它是有意的：`set_theme` 是"同值返回 false"的幂等写，一次 relaxed 原子操作，
/// 比"记住上次推了什么"再比对省心，也不会漏掉任何一条改配置的路径（设置页下拉、
/// 手改 ini 后重载、将来的命令行参数）。
///
/// ★ m385：第二件事是把深浅档推给 **windui 框架主题源**（`ThemeHandle`）。
/// 框架自绘的滚动条滑块 / 分隔条 / 菜单 / 复选框走 `theme::current()`，而它在每帧
/// `begin_frame` 由这个句柄刷新——所以必须写句柄，直接写 `theme::set_current()` 会被
/// 下一帧覆盖。tokens 令牌与框架主题**都从同一个 `cfg.ui_theme` 取深浅**，一处真值。
/// 句柄用 `set()` 的幂等由调用方负责：这里只在 base 真变了时才 set，避免每帧跨窗重绘。
fn apply_theme(
    cfg: &Config,
    theme_src: &ThemeHandle,
    pushed: &mut Option<(crate::ui::tokens::Theme, String, bool)>,
    settings_open: bool,
) -> bool {
    // 深浅档由 ui_theme（老配置/现有下拉）单点决定，色值由 theme.name 指向的文件覆盖。
    // 文件只覆盖色值、不改深浅——下拉是深浅的唯一真值。
    let base = crate::ui::tokens::Theme::from_config(cfg.ui_theme);
    let base_changed = crate::ui::tokens::set_theme(base);
    // 先设深浅再读文件：apply_theme_file 复位/覆盖的是**当前档**的表。
    let (_note, colors_changed) = crate::ui::tokens::apply_theme_file(&cfg.theme_name);
    // ★ m385：深浅档或 ini 色值任一变化，都要重建框架主题——菜单 / 滚动条的颜色
    //   取自框架主题，而它的 MenuTheme 由 tokens 当前色灌入（见 framework_theme_for）。
    //   旧版只在 base_changed 时 set，导致改 theme.ini 色值（未换深浅）菜单纹丝不动。
    // ★ m385 续：**还差一路**——主题菜单的回调为"当帧就换色"会自己先 `set_theme`，
    //   令牌增量因此被它吃掉（`base_changed == false`）；切口无 ini 覆盖时
    //   `colors_changed` 也是 false，框架主题就一直停在旧档，菜单要重启才跟上。
    //   所以再比一次"推过的是不是当前这一对"，这条与令牌 delta 无关。
    let stale = !matches!(
        pushed.as_ref(),
        Some((b, n, s)) if *b == base && n == &cfg.theme_name && *s == settings_open
    );
    if base_changed || colors_changed || stale {
        theme_src.set(if settings_open {
            framework_theme_for_settings()
        } else {
            framework_theme_for(base)
        });
        *pushed = Some((base, cfg.theme_name.clone(), settings_open));
    }
    base_changed || colors_changed || stale
}

/// 由 tokens 深浅档构造对应的 windui 框架主题（m385）：深 → `Theme::dark()`，
/// 浅 → 默认主题；保留应用级字体覆盖。
///
/// ★ m385 续：菜单浮层的颜色（`MenuTheme`）改用 tokens 的浮层色灌入，
/// 让右键菜单和看图窗口的胶囊 / 浮层同源——此前菜单恒取 windui 内置 palette 的
/// `surface`（深色档 = slate-800 `#1E293B` 深蓝灰），既不随 theme.ini 变，
/// 切深/浅也只有内置两套，用户看着就是「一直深蓝」。
/// 注意菜单底要**不透明**：`pill_bg` 带 alpha（深色 `#1C1C1EE1`），直接当菜单底会透出画面。
fn framework_theme_for(_base: crate::ui::tokens::Theme) -> windui::theme::Theme {
    use crate::ui::tokens as tk;
    // `_base` 已由 apply_theme 先推到 tokens；下面的菜单色读 live tokens 即可。
    // 设置页与对话框的框架控件（下拉/勾选/输入框/滚动条）共享同一个全局 ThemeHandle，
    // 必须恒为白底浅控件；看图窗的深浅只通过下面的 `t.menu.*` 单独灌进 tokens 浮层色，
    // 不能让深色主窗把白底设置页里的控件一起染黑。
    let mut t = windui::theme::Theme {
        font_family: Some(tk::FAMILY_UI.to_string()),
        ..Default::default()
    };
    let opaque = |c: windui::geometry::Color| windui::geometry::Color::rgb(c.r, c.g, c.b);
    t.menu.bg = Some(opaque(tk::pill_bg()));
    t.menu.border = Some(tk::pill_sep());
    t.menu.text = Some(tk::overlay_text());
    t.menu.text_disabled = Some(tk::overlay_text_muted());
    t.menu.hover = Some(tk::btn_hover());
    t.menu.accent = Some(tk::overlay_text_active());
    // ★ m385 续二：投影也要跟主题走。框架默认是**黑色 22%**，浅色档没问题，
    //   深色档压在近黑的画面上等于没画——用户看到的就是"深色菜单贴在图上看不出边界"。
    //   tokens 的 `shadow` 深浅方向相反（浅黑 / 深白），这里直接灌进去。
    t.menu.shadow_color = Some(tk::shadow());
    t
}

/// 设置窗打开时用的框架主题：控件仍是浅色 default，菜单浮层也锁浅色系。
///
/// 设置页恒为浅底深字（与看图窗口的 `ui_theme` 无关），而下拉弹层与看图窗右键菜单
/// 共用同一个全局 `MenuTheme`。若让 `menu.bg` 跟 tokens 的 `pill_bg()` 走，深色档的
/// 近黑胶囊色会把浅色设置页里的 Gitee/GitHub 下拉弹层染黑（用户实机截图报障）。
/// 因此设置窗打开期间菜单单独取浅色令牌，关窗后再恢复浮层跟随主题。
fn framework_theme_for_settings() -> windui::theme::Theme {
    use crate::ui::tokens as tk;
    let mut t = windui::theme::Theme {
        font_family: Some(tk::FAMILY_UI.to_string()),
        ..Default::default()
    };
    let c = |rgb: [u8; 3]| windui::geometry::Color::rgb(rgb[0], rgb[1], rgb[2]);
    t.menu.bg = Some(c(tk::BG));
    t.menu.border = Some(c(tk::BORDER));
    t.menu.text = Some(c(tk::TEXT));
    t.menu.text_disabled = Some(c(tk::TEXT_SECONDARY));
    t.menu.hover = Some(c(tk::CARD_HEADER_BG));
    t.menu.accent = Some(c(tk::ACCENT));
    t
}

/// 收解码线程的两条回包通道（主画面结果 + 查询元信息），返回是否需要重绘。
///
/// 唤醒 pump 与兜底轮询共用这一份：先到先收，`mpsc` 保证同一条回包只被收走一次。
fn drain_decode(v: &mut Viewer, done_rx: &Receiver<Done>, meta_rx: &Receiver<MetaEvent>) -> bool {
    let mut arrived = false;
    // 一次收干净：连按方向键时可能积压多个结果，只关心最后一个。
    while let Ok(done) = done_rx.try_recv() {
        // 看门狗销账（P1.1 C1）：回包到了，这笔就不算"卡住了"。
        // 过期早退的空串 Err Done 也走这里——它同样是回包，同样销账。
        crate::core::decode_watchdog::note_done(done.seq);
        // m349：慢帧取证——单笔回包消费超 50 ms 点名（哪一笔回包吃掉了主循环）。
        let t0 = Instant::now();
        arrived |= v.apply(done);
        let ms = t0.elapsed().as_millis();
        if ms >= 50 {
            log::warn!("[slow-frame] viewer::apply took {ms}ms");
        }
    }
    // 查询事件同帧一起收：先 Meta 后 Frame 是常态；Meta 落在 Frame 之后
    // 是解码器时序异常，`apply_meta` 会因 `loaded.is_some()` 忽略它。
    while let Ok(ev) = meta_rx.try_recv() {
        arrived |= v.apply_meta(ev);
    }
    arrived
}

/// 回包落地后推进状态机（防抖重解 / 本地换档 / 动画），返回是否需要重绘。
///
/// `tick` 只在窗口可见时跑：看不见的画面不值得烧 CPU（最小化期间尤其），
/// 恢复可见后 tick 自然把欠下的那份重解发了。`poll_levels` 照收——只是换个
/// 位图、不花钱，漏收会让恢复可见时先闪一下旧档。
fn advance(v: &mut Viewer, visible: bool) -> bool {
    let mut arrived = false;
    if visible {
        // m349：慢帧取证——状态机推进超 100 ms 点名（tick 里有换档 / 重解 / 预读）。
        let t0 = Instant::now();
        arrived |= v.tick();
        let ms = t0.elapsed().as_millis();
        if ms >= 100 {
            log::warn!("[slow-frame] viewer::tick took {ms}ms");
        }
    }
    arrived |= v.poll_levels();
    arrived
}

// ── 跨窗口共享的那一份 ────────────────────────────────────────

/// 进程内唯一：配置、设置页句柄、窗口注册表、全局任务节流戳。
struct Shared {
    config: Rc<RefCell<Config>>,
    hub: Hub,
    /// 框架主题源（m385）：建 App 后从 `app.theme_handle()` 取，存这里供 `apply_theme`
    /// 两处调用点（看图窗 tick / 零窗口轮询）共用。`ThemeHandle` 是可克隆的共享句柄，
    /// `set()` 全场生效且下一帧刷进 `theme::current()`——所以框架自绘的滚动条、分隔条、
    /// 菜单都跟着 `ui_theme` 走，不再固定在建 App 时那一份浅色。
    /// 用 Option 因为 Shared 先于 App 构造，建好 App 后再填。
    theme_handle: RefCell<Option<ThemeHandle>>,
    /// 已经**推给框架主题源**的那一对 `(深浅档, 配色文件名)`（m385 续）。
    ///
    /// 为什么不能只看令牌增量：主题菜单的回调为了"当帧就换色"会**自己**先调
    /// `tokens::set_theme`，等 tick 里 `apply_theme` 再跑时 `base_changed` 恒为 false；
    /// 若该档没有 ini 覆盖，`apply_theme_file` 也报 false ⇒ 框架主题永远不 set，
    /// 菜单 / 滚动条 / 分隔线要**重启**才跟上（用户实测就是这个）。
    /// 判据改成"推过的是不是这一对"，与令牌那条 delta 解耦。
    pushed_theme: RefCell<Option<(crate::ui::tokens::Theme, String, bool)>>,
    /// 打开着的看图窗口。**弱引用**——注册表不能把窗口吊住：窗口关掉时它的控件树与
    /// 回调要随框架一起释放，解码线程才会跟着停（`Decoder::drop` 关队列）。
    wins: RefCell<Vec<Weak<WinRt>>>,
    /// 窗口 id 发号器（1 起）。
    next_id: Cell<u64>,
    /// 最近一次处于激活态的窗口 id（0 = 一个都没有）。全局任务（安装轮询 / 插件回执 /
    /// 上次异常退出提示）在它的 `ctx` 上跑——那些会弹提示，必须落在用户正看的那扇窗。
    active: Cell<u64>,
    /// 「上次异常退出 → 建议安全模式」的一次性旗。
    hint_pending: Cell<bool>,
    /// 已经下发到托盘的显隐（装配期那份由 `Tray::start_hidden` 定）。
    tray_shown: Cell<bool>,
    /// 启动时刻：工作集裁剪的两刀按它计时。
    started_at: Instant,
    /// 工作集裁剪的调度状态：`trim_stage` 管启动两刀，`idle_trimmed` 管空闲裁剪。
    trim_stage: Cell<u8>,
    idle_trimmed: Cell<bool>,
    last_install_poll: Cell<Instant>,
    /// 关联自愈的上次触发时刻。`None` = 本次会话还没查过（首查按 `started_at`
    /// 满 [`assoc::FIRST_DELAY`] 才放行，避开启动期）。
    last_assoc_check: Cell<Option<Instant>>,
}

impl Shared {
    /// 框架主题源（m385）：返回克隆句柄给 `apply_theme`。
    /// 真句柄在 run() 里建好 App 后装入，两处调用点（窗口 tick / 零窗口轮询）都在其后；
    /// 万一更早被调到，给一枚游离句柄兜底——宁可这一次切换不影响框架主题，也不 panic。
    fn theme_handle(&self) -> ThemeHandle {
        self.theme_handle.borrow().clone().unwrap_or_else(|| {
            ThemeHandle::detached(windui::theme::Theme {
                font_family: Some(crate::ui::tokens::FAMILY_UI.to_string()),
                ..Default::default()
            })
        })
    }

    /// 清掉已经销毁的窗口，返回仍活着的数量。
    ///
    /// ★ 顺手把 `active` 复位：那个 id 指着的窗口要是正好被关掉了，全局段就再没人跑
    /// （`is_active()` 对所有窗口都假）——安装轮询、插件回执、配置落盘会一起静默停摆。
    /// 置 0 之后下一拍由任意一个窗口的 `tick` 兜底认领。
    fn prune(&self) -> usize {
        let n = {
            let mut v = self.wins.borrow_mut();
            v.retain(|w| w.strong_count() > 0);
            v.len()
        };
        if n > 0 && self.get(self.active.get()).is_none() {
            self.active.set(0);
        }
        n
    }

    fn add(&self, w: &Rc<WinRt>) {
        self.wins.borrow_mut().push(Rc::downgrade(w));
    }

    /// 退出兜底：把所有还活着的窗口的阅读位置立即落盘（m333）。
    ///
    /// `quit_app` / 托盘退出不经过每扇窗的 `WM_CLOSE`，不能只靠 `WinRt::close`；
    /// 这里与 `config::flush_save` 并列，保证"无论从哪条路退出，阅读位置都写下去"。
    fn flush_reading(&self) {
        let wins: Vec<Rc<WinRt>> = self
            .wins
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        for w in wins {
            w.save_reading_now();
        }
    }

    /// 取一个新的窗口 id（1 起，进程内唯一）。
    fn alloc_id(&self) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    fn get(&self, id: u64) -> Option<Rc<WinRt>> {
        self.wins
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find(|w| w.id == id)
    }

    /// 全部活着的窗口，按建窗顺序（先建的在前）。多开时托盘「显示窗口」逐扇唤回要用它。
    ///
    /// ★ 与 [`newest`](Self::newest) 同源：`Weak::upgrade` 成功才算活着。正在关闭的窗口
    /// 此刻仍能升级出来（框架回调还持有它），所以它也会被算进来——这与 `newest` 的既有
    /// 口径一致，不在这里另立判据。
    fn alive(&self) -> Vec<Rc<WinRt>> {
        self.prune();
        self.wins
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    /// 最近的窗口：优先 `active`，其次注册表里最后一个（`wins` 按建窗顺序追加）。
    fn newest(&self) -> Option<Rc<WinRt>> {
        self.prune();
        if let Some(w) = self.get(self.active.get()) {
            return Some(w);
        }
        self.wins
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .next_back()
    }
}

// ── 一个看图窗口 ──────────────────────────────────────────────

/// 主图翻页的步长（纯函数，供 `WinRt::nav_step` 与单测共用）。
///
/// 联动 + 主序列来源的 `+2` 是为**文件对**设计的（13+14 → 15+16）；一旦主图
/// 进入页式文件内部翻页，辅图页已经冻结，再 +2 会把主图直接跳过一页，
/// 两边永远对不上。故页式文件内部一律 +1，只有换文件时才走 `pair_step`。
fn navigation_step(
    companion: bool,
    source: crate::ui::companion::CompanionSource,
    link: crate::ui::companion::LinkMode,
    indexed: bool,
) -> isize {
    if !companion || indexed {
        1
    } else {
        pair_step(source, link)
    }
}

/// 一个看图窗口的全部运行期状态。**除 [`Shared`] 之外的一切都在这里**。
struct WinRt {
    id: u64,
    shared: Rc<Shared>,
    viewer: Rc<RefCell<Viewer>>,
    chrome: Rc<Chrome>,
    done_rx: Rc<RefCell<Receiver<Done>>>,
    meta_rx: Rc<RefCell<Receiver<MetaEvent>>>,
    applied_minimal: Cell<bool>,
    applied_stay: Cell<bool>,
    applied_window: Cell<(InitWindow, u32, u32)>,
    applied_opacity: Cell<u8>,
    /// 上一次下发的「动图/文档自动播放」（m334）。只在配置翻转时动手——
    /// 每帧强推会把用户按 P 的手动暂停又拽回播放。
    applied_anim_autoplay: Cell<bool>,
    /// 上一次见到的全局主题令牌。主题是**全局原子**，而重绘是**按窗**的：
    /// 只靠“改令牌的那一帧”标脏，只会有第一扇窗变色，其余窗口要等下一次输入。
    /// 每窗各存一份“见过的值”，窗口段差分标整窗。
    /// (深浅档, 浮层色表版本)：档位没变但主题文件改了色时，靠 rev 触发重绘。
    seen_theme: Cell<(crate::ui::tokens::Theme, u64)>,
    /// 上一次见到的全局会话镜像代次（工具按钮 / 无边框）。多窗口下让每扇窗
    /// 都能对同一次切换重绘（M09）。
    session_flags_seen: Cell<u64>,
    startup_ops: RefCell<Vec<StartOp>>,
    was_maximized: Cell<bool>,
    /// 无边框形态是否已经推给框架（框架默认不透明，故初值 false）。
    borderless_applied: Cell<bool>,
    /// 上次按哪张图、哪个自然尺寸调过窗口（仅「图片尺寸」档用；换图即重算，
    /// 不每帧重复下发。与无边框无关——那是另一条轴）。
    natural_size: RefCell<Option<(PathBuf, u32, u32)>>,
    /// 上一拍看到的当前图片路径。换图时用来关掉**绑定在旧图上的表单窗**
    /// （跳转 / RAW 参数）：它们把旧图的数字/总数抄进了输入框，留着只会对不上号。
    last_image_path: RefCell<Option<PathBuf>>,
    /// 首枚真正接入的宿主内置参考面板：只收声明订阅，向信息面板交 ViewModel。
    builtin_panel: RefCell<BuiltinPanelProbe>,
    /// 当前图代次：单调递增，旧代次通知不再投递。
    panel_generation: Cell<u64>,
    size_settle: Cell<u32>,
    size_seen: Cell<(InitWindow, u32, u32)>,
    window_pending: Cell<Option<(InitWindow, u32, u32)>>,
    restored_size_pending: Cell<bool>,
    watcher: RefCell<Option<DirWatcher>>,
    watched_dir: RefCell<Option<PathBuf>>,
    watch_retry_at: Cell<Instant>,
    last_dir_rescan: Cell<Instant>,
    /// 解码线程回包后向本窗补投 `WM_TIMER` 的句柄（0 = 窗口还没建好）。
    wake_hwnd: Arc<AtomicIsize>,
    /// 本窗口自己的目录变化通道（两个窗口开在两个目录时不能互相串）。
    dir_tx: std::sync::mpsc::Sender<DirEvent>,
    dir_rx: RefCell<Receiver<DirEvent>>,
    /// 阅读位置（m333）：上一拍看到的完整状态。变化才置节流计时；
    /// 书切换时先把旧书立即写盘，避免"看到 B 的第一帧才想起没存 A"。
    reading_seen: RefCell<Option<crate::core::reading::Memento>>,
    /// 节流落盘时刻；`None` = 没有待写状态。
    reading_due_at: Cell<Option<Instant>>,
}

impl Drop for WinRt {
    /// 窗口状态销毁时把唤醒句柄清零：晚到的回包最多发现 0，不会往可能已被系统复用的
    /// `HWND` 上继续投 `WM_TIMER`。
    fn drop(&mut self) {
        self.wake_hwnd.store(0, Ordering::Relaxed);
        let _ = self
            .builtin_panel
            .borrow_mut()
            .on_close(PanelCloseReason::PanelClosed);
        // 托盘「退出」走 `quit_app → DestroyWindow`，不经过 `WM_CLOSE`；窗口在这里
        // 被销毁时把当前阅读位置落盘，否则 `run()` 返回后 `flush_reading` 的
        // `Weak::upgrade` 全部失败，最后一次进度丢失（M01）。
        self.save_reading_now();
    }
}

impl WinRt {
    /// 建一个看图窗口的全部状态（还没建窗本身：那一步由 [`Self::request`] 交给框架）。
    fn create(shared: Rc<Shared>, initial: Option<PathBuf>) -> Rc<Self> {
        let (done_tx, done_rx) = channel::<Done>();
        let (meta_tx, meta_rx) = channel::<MetaEvent>();
        // 解码线程回包后的按窗唤醒：句柄在首帧 `window_tick` 里从
        // `windui::platform::native_window_handle()` 回填；首帧之前为 0，由 16ms 兜底。
        let wake_hwnd = Arc::new(AtomicIsize::new(0));
        let wake_for_decode = wake_hwnd.clone();
        let sink = DecodeSink {
            meta: meta_tx,
            wake: Box::new(move || {
                let h = wake_for_decode.load(Ordering::Relaxed);
                if h != 0 {
                    crate::platform::window_wake::post_interval_tick(h, WAKE_TIMER_ID);
                }
            }),
        };
        let decoder = Rc::new(Decoder::spawn_with_sink(done_tx, Some(sink)));
        let config = shared.config.clone();
        let viewer = Rc::new(RefCell::new(Viewer::new(decoder, config.clone())));
        let minimal = config.borrow().minimal_mode;
        let chrome = Chrome::new(minimal);
        {
            let c = config.borrow();
            chrome.checker.set(c.checker);
            chrome.filmstrip.set(c.filmstrip);
            chrome.locked.set(c.locked);
            chrome.info.init_from(&c);
            chrome.files.init_from(&c);
        }
        // 尺寸档的初值：装配期那份由 `startup_ops` 负责，故这里取配置值，
        // 首帧不会重复下发。
        let applied_window = Cell::new({
            let c = config.borrow();
            (c.init_window, c.window_w, c.window_h)
        });
        let applied_opacity = Cell::new(0u8);
        let startup_ops = RefCell::new({
            let c = config.borrow();
            let mut v = Vec::new();
            if c.stay_on_top {
                v.push(StartOp::Topmost);
            }
            if c.init_window == InitWindow::Maximized {
                v.push(StartOp::Maximize);
            }
            v
        });
        // m269：框架默认建的是不透明窗，所以 applied 初值 false；盘上勾了无边框，
        // 首帧自然会把透明形态推下去。m271：尺寸跟随改由「图片尺寸」档驱动，
        // 按「路径 + 自然尺寸」记账，与无边框拆成两条轴。
        let borderless_applied = Cell::new(false);
        let natural_size: RefCell<Option<(PathBuf, u32, u32)>> = RefCell::new(None);
        let now = Instant::now();
        let (dir_tx, dir_rx) = channel::<DirEvent>();
        let me = Rc::new(Self {
            id: shared.alloc_id(),
            shared: shared.clone(),
            viewer,
            chrome,
            done_rx: Rc::new(RefCell::new(done_rx)),
            meta_rx: Rc::new(RefCell::new(meta_rx)),
            applied_minimal: Cell::new(minimal),
            applied_stay: Cell::new(config.borrow().stay_on_top),
            applied_window,
            applied_opacity,
            applied_anim_autoplay: Cell::new(config.borrow().anim_autoplay),
            seen_theme: Cell::new((crate::ui::tokens::theme(), crate::ui::tokens::theme_rev())),
            session_flags_seen: Cell::new(crate::ui::chrome::session_flags_gen()),
            startup_ops,
            was_maximized: Cell::new(false),
            borderless_applied,
            natural_size,
            last_image_path: RefCell::new(None),
            builtin_panel: RefCell::new(BuiltinPanelProbe::new()),
            panel_generation: Cell::new(0),
            size_settle: Cell::new(0),
            size_seen: Cell::new({
                let c = config.borrow();
                (c.init_window, c.window_w, c.window_h)
            }),
            window_pending: Cell::new(None),
            restored_size_pending: Cell::new(false),
            watcher: RefCell::new(None),
            watched_dir: RefCell::new(None),
            watch_retry_at: Cell::new(now),
            last_dir_rescan: Cell::new(now),
            wake_hwnd,
            dir_tx,
            dir_rx: RefCell::new(dir_rx),
            reading_seen: RefCell::new(None),
            reading_due_at: Cell::new(None),
        });
        shared.add(&me);
        // 带图启动：裸数据会压入待办队列，由全局段补弹参数窗。
        if let Some(p) = initial {
            crate::ui::raw_dialog::open_path(&me.viewer, &me.shared.config, &p);
        }
        me
    }

    /// 把状态交给框架：一个无边看图窗口（内容树 / 轮询 / 快捷键 / 关窗拦截）。
    fn request(self: &Rc<Self>) -> WindowRequest {
        let (fw, fh) = crate::platform::window_frame::frameless_frame();
        let (w, h) = {
            let c = self.shared.config.borrow();
            (c.window_w as i32 - fw, c.window_h as i32 - fh)
        };
        let tick_poll = self.clone();
        let tick_wake = self.clone();
        let key = self.clone();
        let close = self.clone();
        let content = self.clone();
        let activation = self.clone();
        let id = self.id;
        let request = Window::new(TITLE, w.max(100), h.max(100))
            .frameless(true)
            .bg(crate::ui::tokens::empty_bg())
            .min_size(100, 100)
            .centered(true)
            // 单例键只用来让托盘"显示窗口"命中一个已开的窗口（命中即激活）。
            .single(format!("viewer-{id}"))
            .icon(crate::ui::brand::app_icon())
            // 前台归属：全局任务（安装轮询 / 插件回执 / 上次异常退出提示）要落在
            // **用户此刻真在看的那一扇**上——那些会弹提示。
            .on_window_activated(move |_ctx, active| {
                if active {
                    activation.shared.active.set(activation.id);
                }
            })
            .on_interval(POLL, move |ctx| tick_poll.tick(ctx))
            // 第二个 interval 只当按窗唤醒的落点（见 `WAKE_TIMER_ID`）。
            .on_interval(WAKE_KEEPALIVE, move |ctx| tick_wake.tick(ctx))
            .on_shortcut(move |_ctx, ev| key.on_key(&ev))
            .on_close_request(move |ctx| close.close(ctx));
        request.content(move || {
            build_root(
                &content.viewer,
                &content.chrome,
                &content.shared.config,
                &content.shared.hub,
            )
        })
    }

    /// 本窗是否就是"用户此刻在看的那一扇"。全局任务只在这个窗口上跑。
    fn is_active(&self) -> bool {
        self.shared.active.get() == self.id
    }

    /// 本窗的插件结果路由身份（与 canvas 的 `origin_id` 同一口径：`viewer` 的 `Rc` 地址）。
    /// 跨窗必不同、窗活着就不变，只作比较不解引用。
    fn origin_id(&self) -> usize {
        Rc::as_ptr(&self.viewer) as usize
    }

    /// 16ms 主循环：先全局段（只在活动窗口跑），再窗口段。
    fn tick(self: &Rc<Self>, ctx: &mut EventCtx) {
        // m349 停顿取证：相邻两拍的真实间隔。泵/present/定时器停摆会在这里现形——
        // slow-frame 只看得到本拍内部的耗时，看不到拍与拍之间；m349 排查"翻页时秒级
        // 卡顿"靠的就是这一条（结论：present 被 GPU 争用阻塞，见 .plan m349 §停顿）。
        // 阈值 150ms：正常节拍 16ms，超过即点名。
        static LAST_TICK_START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev_ms = LAST_TICK_START.swap(now_ms, std::sync::atomic::Ordering::Relaxed);
        if prev_ms > 0 {
            let gap = now_ms.saturating_sub(prev_ms);
            if gap >= 150 {
                log::warn!("[tick-gap] {gap}ms");
            }
        }
        // m349：慢帧取证——整拍超过 200 ms 点名（正常一拍 < 2 ms）。
        let t0 = Instant::now();
        // 兜底：进程里第一个跑起来的窗口就是"用户在看的那扇"（`on_window_activated`
        // 只在**变化**时回调，新窗口刚建出来那一下不一定有这一声）。
        if self.shared.active.get() == 0 {
            self.shared.active.set(self.id);
        }
        if self.is_active() {
            self.global_tick(ctx);
        }
        self.window_tick(ctx);
        let ms = t0.elapsed().as_millis();
        if ms >= 200 {
            log::warn!("[slow-frame] 16ms tick took {ms}ms");
        }
    }

    /// 全局段：跨窗口只该做一次的事，而且要有 `ctx`（会弹提示的）。
    fn global_tick(&self, ctx: &mut EventCtx) {
        let shared = &self.shared;
        let config = shared.config.clone();
        let hub = shared.hub.clone();

        // 宿主更新**不在这里**收：`global_tick` 只在活动看图窗跑，关到托盘（零窗口）后
        // 下载完成的终态就没人接。消费点在 `run()` 的应用级 interval 上，见 M08。
        // 安装收尾的话（E29）：轮询本身已在应用级那一拍跑（零看图窗也要收尾），提示仍
        // 落在**用户正看着的这扇窗**上。一扇都没有时这些话由应用级那一拍整批丢掉。
        let notices = crate::ui::settings::take_notices();
        let had = !notices.is_empty();
        for (text, err) in notices {
            if err {
                ctx.toast_err(text);
            } else {
                ctx.toast(text);
            }
        }
        if had {
            ctx.mark_dirty();
        }
        // 关联自愈（m314 建、m315 改为 opt-in）：**只有 `assoc_heal` 打开才跑**。
        // 勾后缀 ≠ 授权我们反复动注册表——自愈分不清"别的程序抢走了默认"和"用户自己
        // 在系统设置里改成了别的程序"，所以这一步必须是用户显式选择（默认关）。
        // 时间门在这（每帧一次 `elapsed()`），真正干活在后台线程：`heal` 判破时会走
        // `apply`，末尾 `SHChangeNotify` 会让资源管理器重读关联与图标缓存，落在 16 ms
        // 的帧里就是一次可感知的卡顿。启动不立刻查的理由见 `runtime::assoc` 模块文档。
        // ★ 关着时**不**更新时间戳：勾上开关后下一帧就放行，而不是再等满一小时。
        let assoc_due = match shared.last_assoc_check.get() {
            None => shared.started_at.elapsed() >= crate::runtime::assoc::FIRST_DELAY,
            Some(t) => t.elapsed() >= crate::runtime::assoc::INTERVAL,
        };
        if assoc_due {
            let heal_on = config.borrow().assoc_heal;
            if heal_on {
                shared.last_assoc_check.set(Some(Instant::now()));
                crate::runtime::assoc::kick(config.borrow().assoc_exts.clone());
            }
        }
        // 工作集裁剪（对齐 CurSeen）：把字体扫描 / DLL 加载 / 启动后才开的窗口（如
        // 设置）残留的可归还页还回系统，任务管理器数字落回个位数。仅裁可归还页，按需自动
        // 调回，对「常驻后台、间歇交互」的看图器零代价。两层触发：
        //  1) 启动两刀：4s / 12s 各裁一次兜底（首刀推迟到字体扫描 ~0.9s 落定后再裁，
        //     留更多启动窗口给字体/DLL 收尾，减少启动期系统调用开销——C6 调参）。
        //  2) 空闲裁剪：启动 12s 后，用户空闲 >=2.0s 即裁一次、活动后重置——专门覆盖
        //     「启动后才开的窗口 / 关窗后残留的常驻控件树页」；阈值从 1.5s 放宽到 2.0s
        //     （C6：更少、更平滑的空闲裁切，降低常驻期间的系统调用频率，贴合"快"定位）。
        let elapsed = shared.started_at.elapsed().as_millis() as u64;
        let stage = shared.trim_stage.get();
        if (stage == 0 && elapsed >= 4000) || (stage == 1 && elapsed >= 12000) {
            crate::platform::working_set::trim();
            shared.trim_stage.set(stage + 1);
        }
        if elapsed >= 12000 {
            if crate::platform::working_set::idle_millis() >= 2000 {
                if !shared.idle_trimmed.get() {
                    crate::platform::working_set::trim();
                    shared.idle_trimmed.set(true);
                }
            } else {
                shared.idle_trimmed.set(false);
            }
        }
        // 「上次异常退出」提示：只在**首帧**弹一次（`take` 即熄旗）。
        if shared.hint_pending.get() {
            shared.hint_pending.set(false);
            crate::ui::recovery_hint::show(ctx, crate::platform::panic_guard::log_path());
        }
        // 抓手光标按显示器 DPI 复核（脏读一次系统度量，代价可忽略）。
        crate::ui::hand_cursor::refresh_for_dpi();
        // 插件后台调用完成：UI 线程只取结果，不参与启动/等待/终止。
        // 换图**不清卡**：`sync_plugin_scope` 报告需要重跑的卡 key，这里逐张找回
        // 插件重发同一条命令（2026-11-15 插件输出卡跨图自动刷新）。手动 ✕ 关卡
        // 后卡不在面板，自然不再重跑；旧任务被取消的结果由 poll 臂按 `cancelled` 静默。
        let current_plugin_path = self.viewer.borrow().current_path();
        // 本轮**实际发起重跑**的卡 key（m347 用户口径「结果过期且即将重跑时静默丢弃」）。
        // poll 取出过期 Ok 结果时，若它的 key 在这份集里，说明卡正被重跑接管——
        // 静默丢弃、不弹 toast（见下面 stale 分支）；不在集里才保留原 toast（真意外）。
        let mut rerunning: Vec<String> = Vec::new();
        let refresh_keys = self
            .chrome
            .info
            .sync_plugin_scope(current_plugin_path.as_deref());
        if !refresh_keys.is_empty() {
            // 整图在循环外只取一份：`whole_image_for_plugin` 旋转过就要做一次整图像素
            // 变换，装进 for 里就是"有几张卡转几遍"（与右键菜单 m166 同一笔账）。
            let pixels = self.viewer.borrow().whole_image_for_plugin();
            let list = crate::extensions::discover_configured(&config.borrow());
            for key in refresh_keys {
                let Some(ext) = list.iter().find(|e| e.run_key == key) else {
                    log::warn!("[plugin-panel] id={key} verdict=dropped（插件已不在，卡移除）");
                    self.chrome.info.remove_plugin_card(&key);
                    continue;
                };
                // 只有「命令型 + 声明 image.read + 当前有图」才谈得上自动重跑，
                // 其余（编辑型 / 无图）旧数据留在卡上会误导：宁可空不可错，撤卡。
                if !matches!(ext.manifest.kind, crate::core::ext::Kind::Command)
                    || !ext
                        .manifest
                        .has_capability(crate::core::ext::Capability::ImageRead)
                    || current_plugin_path.is_none()
                {
                    self.chrome.info.remove_plugin_card(&key);
                    continue;
                }
                // 在跑就静默停：这份旧结果是为新任务让路，不该打扰用户。
                let _ = crate::extensions::run::cancel(&key);
                let path = current_plugin_path.clone();
                // 与右键菜单同一条路：能力分流 / 8MP 闸 / 抽样判据全在 `start_command`
                // 内部（`pixels_to_send` 是唯一正本），UI 不另抄。
                if let Err(e) = crate::extensions::run::start_command(
                    ext.clone(),
                    path,
                    None,
                    pixels.clone(),
                    self.origin_id(),
                ) {
                    log::warn!("[plugin-panel] id={key} verdict=restart-failed：{e}");
                    self.chrome.info.remove_plugin_card(&key);
                } else {
                    // 重跑成功：这条 key 的过期结果（可能在队列里还没被 poll 取走）
                    // 由 poll 的 stale 分支静默丢弃，不弹"结果未显示"打扰用户。
                    rerunning.push(key);
                }
            }
        }
        for job in crate::extensions::poll_for(self.origin_id()) {
            match job.result {
                Ok(crate::extensions::run::JobOutput::Text {
                    text,
                    outputs,
                    output_error,
                    copied,
                    open_url,
                    open_image,
                }) => {
                    let mut shown_in_panel = false;
                    // M57：解码已在插件回包线程做完，这里只剩搬运与展示——`output_error`
                    // 带回来的就是以前那一步会失败的原因，卡片构造本身不再可能失败。
                    let had_outputs = !outputs.is_empty() || output_error.is_some();
                    if had_outputs {
                        let same_image = job.target.as_deref() == current_plugin_path.as_deref();
                        if !same_image {
                            if rerunning.contains(&job.id) {
                                // 卡正被本轮重跑接管（m347）：这份过期结果静默丢弃，
                                // 新任务的结果随后原位替换，不弹 toast 打扰用户。
                                log::info!(
                                    "[plugin-panel] id={} verdict=stale-silent（卡已重跑，过期结果丢弃）",
                                    job.id
                                );
                            } else {
                                log::warn!(
                                    "[plugin-panel] id={} verdict=stale（输出对应图片已切换）",
                                    job.id
                                );
                                ctx.toast_err("插件输出对应图片已切换，结果未显示");
                            }
                        } else if let Some(bad) = output_error {
                            log::warn!("[plugin-panel] id={} verdict=bad-output：{bad}", job.id);
                            ctx.toast_err(format!("插件输出无法显示：{bad}"));
                            crate::ui::plugin_result::show(
                                ctx,
                                &job.id,
                                &job.plugin,
                                &text,
                                copied,
                            );
                        } else {
                            let card = crate::ui::info_panel::plugin_output::card_from_outputs(
                                &job.id,
                                &job.plugin,
                                outputs,
                            );
                            if !crate::ui::chrome::borderless() {
                                if !self.chrome.info.open.get() {
                                    self.chrome.info.set_open(true);
                                    self.chrome.info.persist(&config);
                                }
                                if self.chrome.info.panel_visible() {
                                    self.chrome.info.push_plugin_card(card.clone());
                                    ctx.mark_layout_dirty();
                                    ctx.mark_dirty();
                                    if copied {
                                        ctx.toast_ok("已复制到剪贴板");
                                    }
                                    shown_in_panel = true;
                                }
                            }
                            if !shown_in_panel {
                                let fallback =
                                    crate::ui::info_panel::plugin_output::summary_text(&card);
                                crate::ui::plugin_result::show(
                                    ctx,
                                    &job.id,
                                    &job.plugin,
                                    if fallback.is_empty() {
                                        &text
                                    } else {
                                        &fallback
                                    },
                                    copied,
                                );
                            }
                        }
                    }
                    if !shown_in_panel && !had_outputs {
                        crate::ui::plugin_result::show(ctx, &job.id, &job.plugin, &text, copied);
                    }
                    // 打开动作在结果窗弹出之后做：先让用户看见"扫到什么"，
                    // 再让系统窗口跳出来；失败只 toast，不撤掉结果。
                    // C7（m392）：默认关（`plugin_result_open` 为 false）时只列出、不自动打开，
                    // 开 = 对插件识别 / 扫码结果按配置打开（与 scan 现有 open.url 同口径）。
                    if config.borrow().plugin_result_open {
                        if let Some(url) = open_url {
                            match crate::platform::shell::open_target(&url) {
                                Ok(()) => {
                                    log::info!("[plugin-open] id={} kind=url", job.id);
                                    crate::extensions::run::record_host_action(
                                        Some(job.run_id.0),
                                        &job.plugin_id,
                                        crate::core::oplog::HostActionKind::OpenUrl,
                                        true,
                                        None,
                                    );
                                }
                                Err(e) => {
                                    log::warn!("[plugin-open] id={} kind=url err={e}", job.id);
                                    crate::extensions::run::record_host_action(
                                        Some(job.run_id.0),
                                        &job.plugin_id,
                                        crate::core::oplog::HostActionKind::OpenUrl,
                                        false,
                                        None,
                                    );
                                    ctx.toast_err(format!("打开网址失败：{e}"));
                                }
                            }
                        }
                        if let Some((ext_name, bytes)) = open_image {
                            match crate::platform::shell::save_temp_image(&ext_name, &bytes) {
                                Ok(p) => {
                                    // 插件回传的图开**新看图窗口**，不交系统关联：
                                    // 本机把 `.png` 关联到 RuPix 自己时，二次启动会被单实例
                                    // 收走、按多开开关分岔——没开多开就在"当前窗"换图，用户
                                    // 正在看的那张就被插件产物顶掉了（2026-11-04 用户实测）。
                                    // 宿主自己开新窗：行为与多开开关无关，也不再赌系统关联。
                                    open_window(shared, ctx, Some(p));
                                    log::info!("[plugin-open] id={} kind=image window=new", job.id);
                                    crate::extensions::run::record_host_action(
                                        Some(job.run_id.0),
                                        &job.plugin_id,
                                        crate::core::oplog::HostActionKind::OpenImage,
                                        true,
                                        None,
                                    );
                                }
                                Err(e) => {
                                    log::warn!("[plugin-open] id={} kind=image err={e}", job.id);
                                    crate::extensions::run::record_host_action(
                                        Some(job.run_id.0),
                                        &job.plugin_id,
                                        crate::core::oplog::HostActionKind::OpenImage,
                                        false,
                                        None,
                                    );
                                    ctx.toast_err(format!("打开图片失败：{e}"));
                                }
                            }
                        }
                    }
                }
                Ok(crate::extensions::run::JobOutput::Settings) => {
                    log::info!("[plugin-settings] id={} verdict=saved", job.id);
                }
                Ok(crate::extensions::run::JobOutput::Edited {
                    path,
                    width,
                    height,
                    rgba,
                    orient,
                }) => {
                    // 回传的是屏上朝向那一份，按**送入时冻结**的 orient 转回源朝向再装。
                    let applied = self
                        .viewer
                        .borrow_mut()
                        .install_edited_displayed(&path, width, height, rgba, orient);
                    crate::extensions::run::record_host_action(
                        Some(job.run_id.0),
                        &job.plugin_id,
                        crate::core::oplog::HostActionKind::EditApply,
                        applied,
                        None,
                    );
                    if applied {
                        log::info!(
                            "[plugin-edit] id={} file={} size={}x{} rot={} flip={} verdict=applied",
                            job.id,
                            path.display(),
                            width,
                            height,
                            orient.0,
                            orient.1
                        );
                        // 出口位置由插件自己决定（run_ui 在参数窗、老插件在右键菜单），
                        // 这里不指路，免得指错。
                        ctx.toast_ok(format!("已应用「{}」的编辑（原图未覆盖）", job.plugin));
                    } else {
                        log::warn!(
                            "[plugin-edit] id={} file={} verdict=dropped（图已关闭）",
                            job.id,
                            path.display()
                        );
                        ctx.toast_err(format!(
                            "「{}」的编辑结果无法上屏（图已关闭？）",
                            job.plugin
                        ));
                    }
                }
                Err(e) => {
                    if job.cancelled {
                        // 跨图重跑静默取消的旧结果：给新任务让路，不打扰用户、不动卡。
                        log::info!("[plugin-cancel] id={} verdict=silent", job.id);
                    } else {
                        // 失败（非取消）：撤卡 + 提示——宁可空不可错，
                        // 旧图的统计数据留在卡上会误导。
                        self.chrome.info.remove_plugin_card(&job.id);
                        ctx.toast_err(format!("{}：{}", job.plugin, e));
                    }
                }
            }
        }
        // ★ 解码挂死熔断（2026-11-04）：worker 超时后把"当时正在用的解码器"记进 core 的
        //   熔断集（进程内已生效，`decoders::decode_with` 会挡在调用之前）。
        //
        //   **只在本会话停用，不写 ini**（2026-11-04 修正）。理由是 ABI 口径：
        //   解码器"可重入但不必 MT-safe"，宿主承诺**串行调用**。一次调用挂死不返回时，
        //   那条线程还留在 DLL 里，本进程里再进去一次就是并发违约——所以本会话必须挡住。
        //   但"这个解码器坏了"是**错误的推广**：挂的是这一次调用，进程一退，僵尸没了，
        //   重新启动再试一次是安全且值得的。写进 `decoders_disabled` 会把一次偶发事故
        //   变成"这个格式永远打不开"，而用户根本不知道是自己哪次操作造成的。
        for id in crate::core::decode::take_hung_decoders() {
            crate::decoders::add_disabled(&id);
            let ev = crate::core::oplog::AuditEvent::DecoderLifecycle(
                crate::core::oplog::DecoderLifecycle {
                    op_id: crate::platform::oplog::next_op_id(),
                    decoder_id: id.clone(),
                    event: crate::core::oplog::DecoderEvent::HungDisabled,
                    detail: Some("decode timeout; disabled for this session".into()),
                },
            );
            if let Err(e) = crate::platform::oplog::append(&ev) {
                log::warn!("[oplog] event={} verdict=degraded err={e}", ev.name());
            }
            log::warn!("[decode-hang] id={id} verdict=disabled-for-this-session");
            ctx.toast_err(format!(
                "解码器「{id}」解图超时，本次运行不再使用它（重启后自动恢复）"
            ));
        }
        // 三振隔离：编排层连续计数达到上限的插件，这里写 ini 并告知用户。
        for id in crate::extensions::run::take_isolations() {
            let name = crate::extensions::discover_configured(&config.borrow())
                .into_iter()
                .find(|e| e.manifest.id == id)
                .map(|e| e.manifest.name)
                .unwrap_or_else(|| id.clone());
            {
                let mut c = config.borrow_mut();
                if !c.extensions_isolated.iter().any(|x| x == &id) {
                    c.extensions_isolated.push(id.clone());
                }
            }
            crate::core::config::mark_dirty();
            log::warn!("插件「{name}」({id}) 连续失败，已自动隔离");
            ctx.toast_err(format!("插件「{name}」连续失败，已隔离（设置→插件可解除）"));
        }
        // 设置窗改动 → 写回配置并落盘（差分轮询：读信号值比对，成本可忽略）。
        // ★ 把 `Handles` **拷出来**再干活，别握着 `Ref`：`if let Some(h) = hub.borrow()…`
        // 的临时量按 Rust 2021 的规矩要活到整个 if-let 体结束，等于让下面这一整段都占着
        // hub 的不可变借用——而其中 `refresh_decoders` 在扫解码器目录、`mark_dirty` 会触发
        // 重绘，任何一处回头 `hub.borrow_mut()`（关窗、重开设置窗）就是同线程 panic。
        // `Handles` 本来就 `Copy`（一组信号句柄），拷出来零成本。
        let hub_handles = hub.borrow().as_ref().copied();
        if let Some(h) = hub_handles {
            let mut c = config.borrow_mut();
            let dirty = h.sync(&mut c);
            h.refresh_labels(&c);
            drop(c);
            if dirty {
                ctx.mark_dirty();
            }
            // 解码器页：只在刚切到那一页时扫一次（不在主循环反复扫）。
            // ★ 一次扫两张卡（解码器列表 + 后缀行），两处口径不会各停在不同时刻。
            h.refresh_decoders(&config.borrow());
        }
        // 看图窗口配色（m200）：设置页换下拉 → 配置变了 → 这里下一帧换令牌并重绘。
        // 只影响浮层那一组颜色；设置页自己的配色是另一个人写的常量，不经过这里。
        // m385：同时把深浅推给框架主题源（滚动条 / 分隔条 / 菜单不再固定浅色）。
        if apply_theme(
            &config.borrow(),
            &shared.theme_handle(),
            &mut shared.pushed_theme.borrow_mut(),
            hub.borrow().is_some(),
        ) {
            // 主题令牌是整窗读者（背景 / 标题 / 浮条 / 状态文字），不是某个节点；
            // 标局部脏区会出现“菜单变了、主画面还旧色”的半截状态。
            ctx.mark_dirty_all();
            // 定时器回调里的 mark_dirty_all 已足够出帧；再显式要一帧是兜底：
            // 主题是全局原子，任何一条改配置的路径都不该等到下一次用户输入才见效。
            windui::anim::request_repaint();
        }
        // 配置保存防抖（M1）：UI 侧只置脏，这里到期统一落盘。
        crate::core::config::poll_save(&config.borrow());
        // 空格预览：开关差分（同值零动作）。接管判定/解码/开窗全在哨兵线程。
        crate::platform::spacehook::set_enabled(config.borrow().space_preview);
        crate::platform::spacehook::set_hold_close(config.borrow().space_hold_close);
        // 信息面板的卡片跟随当前图：图片切换 / 解码完成时重算并刷新。
        // ★ 门控：面板不可见、或「图片信息」卡没开时连 stat 都不做。
        let info = &self.chrome.info;
        let visible = info.panel_visible();
        let wanted = visible && info.info_active.get();
        crate::ui::info_panel::properties::refresh_metadata_if(&self.viewer, wanted);
    }

    /// 本窗主图翻页的步长。
    ///
    /// 联动 + 主序列来源的 `+2` 是为**文件对**设计的（13+14 → 15+16）；一旦主图
    /// 进入页式文件内部翻页，辅图页已经冻结，再 +2 会把主图直接跳过一页，
    /// 两边永远对不上。故页式文件内部一律 +1，只有换文件时才走 `pair_step`。
    fn nav_step(&self) -> isize {
        if crate::ui::chrome::borderless() {
            return 1;
        }
        navigation_step(
            self.chrome.companion.get(),
            self.chrome.companion_source.get(),
            self.chrome.companion_link.get(),
            self.viewer.borrow().anim_info().is_some_and(|a| a.paged),
        )
    }

    /// 窗口段：本窗口自己的一切。
    fn window_tick(&self, ctx: &mut EventCtx) {
        // 主题色是全局令牌，任何一扇窗（设置页改了 / 菜单改了 / 手改 ini / 主题文件改了色）
        // 改了它，本窗下一拍就整窗重绘；不能等下一次鼠标事件才刷。
        // ★ 比 (档位, 色表版本)：档位不变但主题文件里的色值改了时，rev 会涨，这里照样重绘。
        let theme = (crate::ui::tokens::theme(), crate::ui::tokens::theme_rev());
        if self.seen_theme.replace(theme) != theme {
            self.chrome.invalidate_theme_caches();
            ctx.mark_dirty_all();
            // 信息面板深 / 浅两棵树靠 `visible_when` 切换；换肤也要重排，
            // 否则上一套的测量结果会留到下一帧。
            ctx.mark_layout_dirty();
        }
        // `native_window_handle` 只在 UI 线程、事件/定时器分发期间有效；这里正是
        // `WM_TIMER` 的回调里，写下的就是本窗句柄。每拍一次 store 只是一条 relaxed 写。
        if let Some(h) = windui::platform::native_window_handle() {
            self.wake_hwnd.store(h, Ordering::Relaxed);
        }
        let config = self.shared.config.clone();
        // 拖拽/命令行打开的裸数据：在这里补弹参数窗（那些入口没有 EventCtx）。
        //
        // ★ 必须放在**窗口段**而不是全局段（m232）：参数窗现在按窗口分格，全局段只有
        //   "活动的那一扇"在跑——于是后台窗口排的裸数据会一直等到它被点中才弹窗，
        //   用户看到的是"我拖进来的文件没反应"。窗口段每扇窗都跑，各取各的队。
        crate::ui::raw_dialog::poll_pending(ctx, &self.viewer, &config);
        // 旋转角度（m280 / m329）：先处理"换图"——归零并重新绑定，再差分标脏。
        // 两件事分开：绑定变了要整窗重绘（即使角度同为 0），角度变了也要重绘。
        let cur_path = self.viewer.borrow().current_path();
        // 换图同时关掉"绑定在旧图上的表单窗"（跳转 / RAW 参数）。与旋转不同：
        // 那两个窗的输入值属于旧图，重绑无意义，关掉后下一次点入口按新图重建。
        if note_image_change(&self.last_image_path, &cur_path) {
            close_image_bound_forms(ctx, &self.viewer);
            if sync_builtin_panel(
                &self.chrome,
                &self.builtin_panel,
                &self.panel_generation,
                &cur_path,
            ) {
                ctx.mark_layout_dirty();
            }
        }
        if rebind_rotate(&self.chrome, cur_path.as_deref()) {
            ctx.mark_dirty_all();
        }
        // stepper 在独立对话框里改信号，这里拿的是**主窗**的 ctx，
        // 标脏一定落到主窗；差分比对，同值零动作，不会让空闲窗口空转重绘。
        // 与上面 `poll_pending` 同一条「窗口段每扇窗各跑各的」跨窗范式。
        let deg = self.chrome.rotate_deg.get();
        if (deg - self.chrome.rotate_seen.get()).abs() > f64::EPSILON {
            self.chrome.rotate_seen.set(deg);
            ctx.mark_dirty_all();
        }

        // 一次性提示走顶部消息窗，不占浮条的状态格：那一格只放「图片进度 · 缩放百分比
        // [· 帧/页号]」，被一句话顶掉就丢了基础信息（用户 2026-11-06）。取走即清空，
        // 下一拍不会重复弹；每窗一份 Viewer，多开时各弹各的。
        if let Some(s) = self.viewer.borrow_mut().take_note() {
            ctx.toast(s);
        }
        // 启动置顶 / 最大化：一次只发一个，发完出队（见 `StartOp` 的说明）。
        let op = {
            let mut q = self.startup_ops.borrow_mut();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        };
        let mut window_op_sent = false;
        if let Some(op) = op {
            submit_window_op(ctx, &mut window_op_sent, |ctx| match op {
                StartOp::Topmost => ctx.toggle_topmost(),
                StartOp::Maximize => ctx.maximize(),
            });
        }
        // 极简模式即时生效：`sync` 刚把勾选写进配置，这一帧就推给当前窗口。
        let want_minimal = config.borrow().minimal_mode;
        if apply_minimal_mode(&self.chrome, want_minimal, &self.applied_minimal) {
            ctx.mark_dirty();
        }
        // 窗口置顶 / 窗口大小 / 固定尺寸即时生效（m54）：三项原来只影响下次
        // 开窗，设置页贴着「下次启动生效」。置顶只在**配置值**变过时动手，
        // 且按窗口现态决定翻不翻——m330 起标题栏 📌 / 快捷键也写配置，所以
        // "配置值变了"就等于"用户刚点了"，不再有会话态与配置各说各话的窗口。
        let ws = ctx.window_state();
        let mode = config.borrow().init_window;
        if needs_restored_size(self.was_maximized.get(), ws.maximized, mode) {
            self.restored_size_pending.set(true);
        }
        if mode != InitWindow::Fixed {
            self.restored_size_pending.set(false);
        }
        self.was_maximized.set(ws.maximized);
        let want_stay = config.borrow().stay_on_top;
        let stay_due = !window_op_sent && self.applied_stay.get() != want_stay;
        if stay_due
            && (ws.topmost == want_stay
                || submit_window_op(ctx, &mut window_op_sent, |ctx| ctx.toggle_topmost()))
        {
            self.applied_stay.set(want_stay);
        }
        // 尺寸档：下拉换档立即下发；文本框改尺寸等稳定期，避免中途值把窗口
        // 改成一条（`sync` 已经按「解析成功才写配置」过滤掉不完整输入）。
        {
            let (mode, w, h) = {
                let c = config.borrow();
                (c.init_window, c.window_w, c.window_h)
            };
            let last = self.applied_window.get();
            let cur = (mode, w, h);
            if cur != last {
                // 换档立即下发；固定尺寸文本框要等同一个值稳定 40 帧。
                if mode != last.0 {
                    // 换档立即下发（m269 后已无「按首图开窗」那枚启动待办）。
                    self.size_seen.set(cur);
                    self.window_pending.set(Some(cur));
                    self.size_settle.set(0);
                } else if cur != self.size_seen.get() {
                    self.window_pending.set(None);
                    self.size_seen.set(cur);
                    self.size_settle.set(0);
                } else if self.size_settle.get() >= 40 {
                    self.window_pending.set(Some(cur));
                } else {
                    self.size_settle.set(self.size_settle.get() + 1);
                }
            } else {
                self.window_pending.set(None);
                self.size_seen.set(cur);
                self.size_settle.set(0);
            }
        }
        let want_bl = config.borrow().borderless;
        // m271：「图片尺寸」档的尺寸由本帧的跟随逻辑算（见下面 natural_size 那段），
        // 档位差分下发的那一份要让路，否则一拍里两个 set_client_size 抢同一个槽。
        // 顺手把 `applied_window` 对齐：不然它永远追不上 `cur`，每帧都要重设一遍待办。
        if mode == InitWindow::Natural {
            let c = config.borrow();
            self.applied_window
                .set((c.init_window, c.window_w, c.window_h));
            self.window_pending.set(None);
        }
        if apply_pending_window(
            ctx,
            &mut window_op_sent,
            &self.window_pending,
            &self.applied_window,
        ) {
            self.restored_size_pending.set(false);
        }
        // 三个会话态（m53-L）：所有切换入口都当场写配置并推设置页，所以配置
        // 是唯一真值——这里每帧对齐一次，设置页勾「棋盘格」也就即时上屏。
        if apply_session_flags(&self.chrome, &config.borrow(), &self.session_flags_seen) {
            ctx.mark_dirty();
        }
        // 锁定兜底（m342 评审）：某个面板控件（分隔条 / 窗口按钮 / 卡片标题 / 滚动条）
        // 可能正握着指针捕获，而锁定会把它的父链**禁用**——windui 对禁用节点直接丢事件，
        // 那记 `Up` 永远到不了，捕获就冻结在一个死节点上：此后所有指针事件都投给它，
        // 连画布上的解锁钮都点不动。这里每拍强制释放一次；重排只在"刚翻成锁定"那一拍做，
        // 否则每帧白刷整窗。`ctx` 缺失的快捷键路径靠这条兜底。
        let locked = self.chrome.locked.get();
        if locked {
            ctx.release_capture();
            if !self.chrome.locked_seen.replace(true) {
                ctx.mark_layout_dirty();
            }
        } else {
            self.chrome.locked_seen.set(false);
        }
        // 左栏（文件面板）本拍该不该占宽度：文件列表开着，或包层树有层可列（m300 的
        // 回落形态）。可见性翻的那一拍要重排——`visible_when` 只保证重绘。
        {
            let on = !crate::ui::chrome::borderless()
                && (config.borrow().file_list
                    || !self.chrome.files.state.tree_nodes.borrow().is_empty());
            if self.chrome.files.visible.replace(on) != on {
                ctx.mark_layout_dirty();
            }
        }
        // 信息面板会话态：回写内容宽、刷新可见性、消费重排请求，并在"用户拖动"
        // 与"窗口缩放"之间分流。传的基准宽是**扣掉左栏之后**的可用区——右栏的
        // 比例 / 像素换算都以它为准，于是"拖左栏不会改变右栏的档位"。
        let total_w = ctx.bounds().w;
        let left_w = crate::ui::window::left_px(&self.chrome);
        self.chrome
            .info
            .tick(ctx, (total_w - left_w).max(1), &config);
        // 动图/文档播放速度（m332，m335 改名）：配置是唯一真值，`Viewer` 只是投影。差分对齐；
        // 改速只重排下一帧的时刻，不重解当前帧（见 `Viewer::set_anim_speed`）。
        {
            let want = config.borrow().anim_speed;
            let mut v = self.viewer.borrow_mut();
            if v.anim_speed() != want {
                v.set_anim_speed(want);
            }
        }
        // 动图/文档自动播放（m334）：只在配置翻转时推给 Viewer。每帧强推会
        // 把用户按 P 的手动暂停又拽回播放；新图起点由 `install` 自己读配置。
        let want_autoplay = config.borrow().anim_autoplay;
        if self.applied_anim_autoplay.get() != want_autoplay {
            self.applied_anim_autoplay.set(want_autoplay);
            self.viewer.borrow_mut().set_anim_autoplay(want_autoplay);
        }
        // 阅读位置（m333）：变化防抖 600 ms 落盘，书切换时旧书立即写。
        self.tick_reading();
        // m254：条放不下时 `paint` 算好的放大目标在这里落地（物理像素，工作区由框架夹）。
        // 窗口操作槽一拍只发一个：被占就放回去，下一拍再试。
        if let Some((w, h)) = self.chrome.strip_resize.take() {
            if submit_window_op(ctx, &mut window_op_sent, |ctx| ctx.set_window_size(w, h)) {
                log::debug!("缩略图条放不下，窗口先放大到 {w}x{h}");
            } else {
                self.chrome.strip_resize.set(Some((w, h)));
            }
        }
        // 不透明度：改动才下发（改样式/重算整帧都有成本，每帧重设没必要）。
        //
        // 菜单**不再**需要"展开期间强制 100%"的特判：呈现已改走逐像素
        // alpha（UpdateLayeredWindow），菜单面板由框架的 `opaque_overlays`
        // 整块豁免透明度——窗口保持半透明，只有菜单不透明。
        let want = config.borrow().opacity;
        if want != self.applied_opacity.get()
            && submit_window_op(ctx, &mut window_op_sent, |ctx| ctx.set_window_opacity(want))
        {
            self.applied_opacity.set(want);
        }
        let mut arrived = false;
        // 目录监控是否触发了清单变化（需在借出 viewer 的块外决定要不要 mark_dirty）。
        let mut dir_changed = false;
        {
            let mut v = self.viewer.borrow_mut();
            // m349：慢帧取证——单笔回包的消费超过 50 ms 就点名（16 ms 一拍的主循环里，
            // 一笔回包吃掉 50 ms 就是可感知的掉帧）。平时零输出。
            let apply_t0 = Instant::now();
            arrived |= drain_decode(&mut v, &self.done_rx.borrow(), &self.meta_rx.borrow());
            let apply_ms = apply_t0.elapsed().as_millis();
            if apply_ms >= 50 {
                log::warn!(
                    "[slow-frame] drain_decode took {apply_ms}ms（本拍收到的回包数见上一行 debug）"
                );
            }
            // 目录监控重臂：看图目录变了就换 watcher（新开图 / 参数窗确认 / 空格预览开图
            // 后，当前目录都变了）。比对放在收变化信号之前，保证新 watcher 装上后下一波
            // 变化能被收到。★ 借出来比（m106）：这一格每 16 ms 走一次，而目录几乎从不真变。
            let cur_dir = v.gallery_dir();
            // 监控线程可能因网络盘掉线 / 句柄异常自己退出：结构体还在但已死。
            // 把它当成"没装配"重臂一次，否则当前目录的自动刷新永久失效（M07）。
            {
                let dead = self
                    .watcher
                    .borrow()
                    .as_ref()
                    .is_some_and(|w| !w.is_alive());
                if dead {
                    *self.watcher.borrow_mut() = None;
                    *self.watched_dir.borrow_mut() = None;
                }
            }
            let changed = {
                let watched = self.watched_dir.borrow();
                cur_dir != watched.as_deref()
            };
            if changed && Instant::now() >= self.watch_retry_at.get() {
                let owned = cur_dir.map(|p| p.to_path_buf());
                match owned.as_deref() {
                    Some(d) => {
                        *self.watcher.borrow_mut() = DirWatcher::new(d, self.dir_tx.clone()).ok();
                        if self.watcher.borrow().is_none() {
                            log::warn!("目录监控装配失败：{}", d.display());
                        }
                    }
                    None => *self.watcher.borrow_mut() = None,
                }
                // 装配失败时不要把新目录记成"已监控"：留着旧值，下一拍
                // `cur_dir != watched` 仍成立，就能重试；否则一次瞬时失败
                // （句柄被占、线程耗尽）会让该目录永久失去目录监控。
                if owned.is_none() || self.watcher.borrow().is_some() {
                    *self.watched_dir.borrow_mut() = owned;
                    self.watch_retry_at.set(Instant::now());
                } else {
                    self.watch_retry_at
                        .set(Instant::now() + std::time::Duration::from_secs(5));
                }
            }
            // 收目录变化信号：50ms 节流，一次只重扫一次——把资源管理器里一整波
            // 拷贝合并成一次 `read_dir`。在节流窗口内**不 drain**，让事件留在通道
            // 里，保证最后一波变化一定被扫到（不会因"恰好在窗口里被消费掉"而漏扫）。
            let now = Instant::now();
            if now.duration_since(self.last_dir_rescan.get()).as_millis() >= 50 {
                let mut dirty = false;
                while self.dir_rx.borrow_mut().try_recv().is_ok() {
                    dirty = true;
                }
                if dirty {
                    self.last_dir_rescan.set(now);
                    // 物理变化到达：先让清单缓存代次失效，再重扫（与旧 watcher 线程里
                    // 的顺序一致，但依赖方向从 platform→core 收回运行时）。
                    crate::core::gallery::note_dir_change();
                    // `_shared`：同一次文件变动会被每扇窗各报一次，只让第一扇窗真读盘
                    // （清单缓存在 `core::gallery::listing_for_event`，按代次失效）。
                    if v.rescan_dir_shared() {
                        dir_changed = true;
                    }
                }
            }
            // ★ 最小化/不可见期间停止解码调度：看不见的画面不值得烧 CPU——
            //   尤其动画 GIF 会一直拉下一帧、缩放落定后的重解码也在此列。
            //   结果包照收（不积压队列），只是不再发起新的解码请求；
            //   窗口恢复后 tick 自然把欠下的那份重解发了。
            arrived |= advance(&mut v, ctx.window_state().visible);
            // ★ 排序（m275，ini 键 sort_by / sort_desc）：配置是唯一真值，每帧对齐一次——
            //   右键「排序 ▸」改完当场重排，手改 ini 也在下一次 tick 生效。
            //   重排**不动当前这张**（它是锚点），所以不必重解码、不用等下一帧画面。
            //   与 `apply_session_flags` 同一个套路：比一比，变了才动手。
            if v.sync_sort() {
                dir_changed = true;
            }
            // 看门狗巡检（P1.1 C1）：解码线程卡死时这里不会收到回包，
            // 所以巡检放在**兜底轮询**里（而不是回包泵里——那正是不会响的地方）。
            // 到点只记一条 warn，不弹提示：阈值没有现场数据校准过，误报比不报更坏。
            crate::core::decode_watchdog::watchdog_check();
        }
        // 「永远居中」：侦测「最大化 → 常规」这一次跳变，把窗口复位成
        // 固定尺寸档的配置值并由平台层按工作区居中。`set_window_size` 在
        // 最大化态是空操作，所以必须等还原之后再发；跳变检测保证它只在
        // 真的还原那一帧触发一次。
        let ws = ctx.window_state();
        // 有待办的窗口动作时让路：同一帧只有一个窗口操作位，先发这个会把
        // 队列里那枚顶掉，而且 `window_pending` 已被清空、不会重试。
        if self.restored_size_pending.get()
            && !ws.maximized
            && !ws.minimized
            && self.window_pending.get().is_none()
        {
            // 尺寸**当帧从配置读**。过去这里用装配期捕获的那一份，于是「改了固定尺寸
            // → 最大化 → 还原」回到的是**旧**尺寸，新值非得重启才生效（审计 O3）。
            let (fw, fh) = crate::platform::window_frame::frameless_frame();
            let (cw, ch) = {
                let c = config.borrow();
                (c.window_w as i32 - fw, c.window_h as i32 - fh)
            };
            if submit_window_op(ctx, &mut window_op_sent, |ctx| ctx.set_window_size(cw, ch)) {
                self.restored_size_pending.set(false);
            }
        }
        // ★ m269 无边框形态：窗口贴图片尺寸、自绘 chrome 全隐、图片透明区透出桌面。
        // 框架那侧只收一枚 bool（补丁 028）：alpha=255 仍走逐像素分层、底色透明、
        // 最终 DIB 的 alpha 下限 1 ⇒ 看得见下层但鼠标落回本窗（**不穿透**）。
        // 窗口操作槽一拍只发一个，被占就下一拍补，所以判据一律是「状态」不是「事件」。
        if want_bl != self.borderless_applied.get()
            && submit_window_op(ctx, &mut window_op_sent, |ctx| {
                ctx.set_transparent_background(want_bl)
            })
        {
            self.borderless_applied.set(want_bl);
            // 形态切换会让自绘外框那圈有无变化，尺寸账作废重算一次。
            *self.natural_size.borrow_mut() = None;
            ctx.mark_dirty();
        }
        let ws = ctx.window_state();
        // ★ m271「图片尺寸」档：窗口客户区跟着**当前这张图**走，与无边框正交。
        //   换图（路径或自然尺寸变了）/ 改档 / 最大化都会重算；一拍只发一个窗口操作，
        //   槽被占就下一拍补，所以判据一律是「状态」不是「事件」。
        if mode != InitWindow::Natural || ws.maximized || ws.minimized {
            // 离开该档、或正处在最大化：清账。回到常规态时按当前图重新开窗。
            *self.natural_size.borrow_mut() = None;
        } else if !window_op_sent {
            let key = {
                let v = self.viewer.borrow();
                v.current_path().zip(v.info_dims())
            };
            if let Some((path, (w, h))) = key {
                let fresh = self.natural_size.borrow().as_ref() != Some(&(path.clone(), w, h));
                if fresh && w > 0 && h > 0 {
                    let (cw, ch) = fit_image_to_work_area(w, h);
                    // `set_client_size` 收的是**客户区**像素；frameless 窗那圈不显示的
                    // 系统边框仍算进外框，减掉它可见窗口才恰好等于图片尺寸。
                    let (fw, fh) = crate::platform::window_frame::frameless_frame();
                    if submit_window_op(ctx, &mut window_op_sent, |ctx| {
                        ctx.set_window_size((cw - fw).max(1), (ch - fh).max(1))
                    }) {
                        *self.natural_size.borrow_mut() = Some((path, w, h));
                    }
                }
            }
        }
        // 悬浮层自动隐藏（静止 2s 且指针不在贴边区）。真实光标位置作为第二判据
        // 传进去：`last_pos` 可能已是过期记录（leave 通知被拖动/缩放吞掉）。
        let view_rect = self.viewer.borrow().view_rect();
        // ★ 光标只在**极简模式**才要（m107）：`tick_hide` 第一行就在传统模式直接 return，
        //   而默认档恰是传统模式 ⇒ 每拍一次 `GetCursorPos` 纯白花。
        let cursor = if self.chrome.minimal_mode.get() {
            crate::platform::cursor::screen_pos()
        } else {
            None
        };
        if self.chrome.tick_hide(view_rect, cursor) {
            ctx.mark_dirty();
        }
        // 平移限速的补帧（M8）：落在间隔里被挂起的那一帧到点就画出去。
        if self.chrome.tick_pan_pace() {
            ctx.mark_dirty();
        }
        // 滚轮翻页的节奏闸兜底（A3 / m64）。
        if let Some(dir) = self.chrome.tick_wheel_pace() {
            let step = self.nav_step();
            self.viewer.borrow_mut().step(dir * step);
            ctx.mark_dirty();
        }
        // 键盘翻页的节奏闸兜底（m81）。
        if let Some(dir) = self.chrome.tick_key_pace() {
            let step = self.nav_step();
            self.viewer.borrow_mut().step(dir * step);
            ctx.mark_dirty();
        }
        // 幻灯片放映（m167）：到点翻一张。间隔每次现读配置。
        let pace = std::time::Duration::from_secs(config.borrow().slide_interval as u64);
        if self.chrome.tick_slideshow(pace) {
            let step = self.nav_step();
            self.viewer.borrow_mut().step(step);
            ctx.mark_dirty();
        }
        // 进度横条**只在换了一格的那一帧**重绘（默认档 = 每间隔 8 次）。
        if self.chrome.slide_step_tick() {
            ctx.mark_dirty();
        }
        // 后台复制的回执（m74）：复制是无痕副作用，成与败都必须由这一帧说出去。
        match self.chrome.tick_copy() {
            CopyWait::Copied => ctx.toast_ok("整张画面已复制（PNG）"),
            CopyWait::Failed(e) => ctx.toast_err(e),
            CopyWait::Waiting | CopyWait::Idle => {}
        }
        if let Some(out) = self.chrome.tick_save() {
            match out {
                Ok(()) => ctx.toast_ok("涂鸦已另存（PNG）"),
                Err(e) => ctx.toast_err(e),
            }
        }
        if arrived || dir_changed {
            ctx.mark_dirty();
        }
    }

    fn on_key(&self, ev: &windui::event::KeyEvent) -> bool {
        if !ev.pressed {
            return false;
        }
        // 注：`ShortcutCtx` 只有"交还焦点/请求关闭"两个动作，开不了文件对话框，
        // 故 Ctrl+O 那类要弹窗的入口放在画布右键菜单里。
        handle_key(
            None,
            // 窗口级兜底没有画布那份 `LiveState`：实时型插件的热键在这里退回"起进程"，
            // 主路径是画布聚焦时的 `on_event`（正常看图就在那里）。
            None,
            &self.viewer,
            &self.chrome,
            &self.shared.config,
            &self.shared.hub,
            ev,
        )
    }

    /// 关窗裁决。返回 `true` = 放行关闭。
    /// 这扇窗真的要走了：把它名下「每窗一份」的东西清掉（m232）。
    ///
    /// 现在只有两处：待弹的裸数据参数（`raw_dialog`）与属性信号格（`properties`）。
    /// 都按 `singleton::window_scope` 分格，所以清理是"摘掉这一格"，不碰别人的。
    fn release_window_scoped(&self) {
        let scope = crate::ui::singleton::window_scope(&self.viewer);
        crate::ui::raw_dialog::forget_window(scope);
        crate::ui::info_panel::properties::forget_window(scope);
    }

    /// 阅读位置节流（m333）：状态变了才置一次 600 ms 计时；书切换时旧书立即落盘。
    ///
    /// 这里用**节流**而不是尾随防抖：动图/分页文档播放时页码一直在变，尾随防抖
    /// 会让计时永远重置——播十分钟，一次也不落盘。节流保证"每 600 ms 至少写一次
    /// 最新状态"，停手后的最后一拍也一定写。
    fn tick_reading(&self) {
        let Some(state) = self.viewer.borrow().reading_state() else {
            // 画面还没切到清单当前项 / 正在按号跳页：**不消费防抖计时**。
            // 否则恢复 PDF 第 5 页的中途会把第 0 页当成新位置写下去。
            return;
        };
        let changed = self.reading_seen.borrow().as_ref() != Some(&state);
        if changed {
            let old = self.reading_seen.borrow().clone();
            if let Some(old) = old {
                if old.key != state.key {
                    crate::core::reading::put(old);
                }
            }
            *self.reading_seen.borrow_mut() = Some(state);
            if self.reading_due_at.get().is_none() {
                self.reading_due_at
                    .set(Some(Instant::now() + Duration::from_millis(600)));
            }
        }
        if self
            .reading_due_at
            .get()
            .is_some_and(|due| Instant::now() >= due)
        {
            if let Some(state) = self.reading_seen.borrow().clone() {
                crate::core::reading::put(state);
            }
            self.reading_due_at.set(None);
        }
    }

    /// 立即写当前阅读位置（关窗 / 进程退出）。画面还没切到清单当前项时，
    /// 退回上一拍看到的状态——宁可用旧一帧，也不把上一张的页码记成新书。
    fn save_reading_now(&self) {
        let state = {
            let v = self.viewer.borrow();
            // 按号跳页在途：当前 loaded 还是旧页，写下去就是错的。等落地后
            // 由下一次 tick / 关窗再写；此时宁可不记。
            if v.is_seeking() {
                self.reading_due_at.set(None);
                return;
            }
            v.reading_state()
        };
        let state = state.or_else(|| self.reading_seen.borrow().clone());
        if let Some(state) = state {
            crate::core::reading::put(state);
        }
        self.reading_due_at.set(None);
    }

    fn close(&self, ctx: &mut EventCtx) -> bool {
        self.save_reading_now();
        let config = self.shared.config.clone();
        crate::core::config::flush_save(&config.borrow());
        let others = self.shared.prune() > 1;
        let act = close_action(
            self.chrome.locked.get(),
            others,
            config.borrow().close_to_tray,
        );
        // 这条判据留一行 **info**：排查"窗口不见了但进程还在"时，第一个要问的就是
        // "到底是哪一支拦下了关窗"，而它只看三个布尔量。
        log::info!(
            "[close] id={} locked={} others={} close_to_tray={} action={:?}",
            self.id,
            self.chrome.locked.get(),
            others,
            config.borrow().close_to_tray,
            act
        );
        match act {
            // 锁定（🔒）吞掉用户侧关窗（Alt+F4 / 系统 ×／自绘 ×，语义：拦截器返回
            // false = 取消）。应用主动关不走本决策链，不受影响。
            CloseAction::Cancel => false,
            // 还有别的窗口 / 关到托盘：关这一扇，进程不动。托盘图标由
            // `close_to_tray` 决定在不在（显隐在应用级轮询里跟随配置）。
            CloseAction::Close => {
                self.release_window_scoped();
                true
            }
            // 最后一扇且没开「关闭到托盘」：连进程一起退。
            // ★ 走补丁 025 的 `quit_app`——常驻模式没有主窗可 `request_close`，
            //   这条是应用级退出的唯一入口（与托盘「退出」同一条路）。
            CloseAction::Quit => {
                ctx.quit_app();
                true
            }
        }
    }
}

/// UI 自测通道的一帧请求 → 一帧响应（m353 / E01 阶段②）。
///
/// 认 `cmd:"ui-state"`（读状态）与 `cmd:"ui-input"`（白名单事件注入）；零窗口回 `code=3`，未知动词回
/// `code=2`。状态采集走 [`Viewer::ui_state_snapshot`]，契约在 `core::ui_probe`。
/// 这个函数在 UI 线程的 POLL tick 里跑，不碰管道 I/O——那些在后台线程。
fn handle_ui_probe(body: &[u8], shared: &Shared) -> Vec<u8> {
    use crate::headless;
    let src = String::from_utf8_lossy(body);
    let req = match crate::core::json::parse(&src) {
        Ok(v) => v,
        Err(_) => {
            return headless::format_response_named(
                None,
                headless::EXIT_ARG,
                ",\"error\":\"请求不是合法 JSON\"",
            )
            .into_bytes();
        }
    };
    let cmd = req.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
    match cmd {
        "ui-state" => {
            // 只作用于活动看图窗；零窗口不自建窗，明确回失败。
            let Some(w) = shared.newest() else {
                return headless::format_response_named(
                    Some("ui-state"),
                    headless::EXIT_FAIL,
                    ",\"error\":\"没有活动看图窗\"",
                )
                .into_bytes();
            };
            let state = w.viewer.borrow().ui_state_snapshot();
            headless::format_response_named(
                Some("ui-state"),
                headless::EXIT_OK,
                &state.fields_json(),
            )
            .into_bytes()
        }
        "ui-input" => {
            // 白名单校验在 core::ui_probe——非法事件（键码/文本/多塞字段）一律 code=2，
            // 绝不把任意输入合成到 UI 线程。
            let Some(ev) = req
                .get("event")
                .and_then(crate::core::ui_probe::parse_event)
            else {
                return headless::format_response_named(
                    Some("ui-input"),
                    headless::EXIT_ARG,
                    ",\"error\":\"事件不在白名单或字段非法\"",
                )
                .into_bytes();
            };
            let Some(w) = shared.newest() else {
                return headless::format_response_named(
                    Some("ui-input"),
                    headless::EXIT_FAIL,
                    ",\"error\":\"没有活动看图窗\"",
                )
                .into_bytes();
            };
            let hwnd = w.wake_hwnd.load(Ordering::Relaxed);
            if let Err(e) = crate::platform::ui_probe::post_event(hwnd, &ev) {
                return headless::format_response_named(
                    Some("ui-input"),
                    headless::EXIT_FAIL,
                    &format!(",\"error\":{}", headless::quote(&e)),
                )
                .into_bytes();
            }
            let kind = match ev {
                crate::core::ui_probe::UiEvent::Wheel { .. } => "wheel",
                crate::core::ui_probe::UiEvent::PointerDown { .. } => "pointer_down",
                crate::core::ui_probe::UiEvent::PointerUp { .. } => "pointer_up",
                crate::core::ui_probe::UiEvent::PointerMove { .. } => "pointer_move",
            };
            headless::format_response_named(
                Some("ui-input"),
                headless::EXIT_OK,
                &format!(",\"injected\":{}", headless::quote(kind)),
            )
            .into_bytes()
        }
        "ui-drive" => {
            // 动作序列：每个元素仍逐元素过 core::ui_probe::parse_event 的白名单
            // 精确键校验（与 --ui-input 同口径，序列只是按序投递容器，不放宽字段）；
            // 非法元素回 code=2，绝不把任意输入合成到 UI 线程。
            let Some(actions) = req.get("actions") else {
                return headless::format_response_named(
                    Some("ui-drive"),
                    headless::EXIT_ARG,
                    ",\"error\":\"请求缺少 actions 数组\",\"required\":true",
                )
                .into_bytes();
            };
            let items = match actions {
                crate::core::json::Value::Arr(it) => it,
                _ => {
                    return headless::format_response_named(
                        Some("ui-drive"),
                        headless::EXIT_ARG,
                        ",\"error\":\"actions 必须是 JSON 数组\",\"required\":true",
                    )
                    .into_bytes()
                }
            };
            let mut events: Vec<_> = Vec::new();
            for (i, item) in items.iter().enumerate() {
                match crate::core::ui_probe::parse_event(item) {
                    Some(ev) => events.push(ev),
                    None => {
                        let fields = format!(",\"error\":\"actions[{i}] 不在白名单或字段非法\",");
                        return headless::format_response_named(
                            Some("ui-drive"),
                            headless::EXIT_ARG,
                            &fields,
                        )
                        .into_bytes();
                    }
                }
            }
            let Some(w) = shared.newest() else {
                return headless::format_response_named(
                    Some("ui-drive"),
                    headless::EXIT_FAIL,
                    ",\"error\":\"没有活动看图窗\"",
                )
                .into_bytes();
            };
            let hwnd = w.wake_hwnd.load(Ordering::Relaxed);
            for ev in &events {
                if let Err(e) = crate::platform::ui_probe::post_event(hwnd, ev) {
                    return headless::format_response_named(
                        Some("ui-drive"),
                        headless::EXIT_FAIL,
                        &format!(",\"error\":{}", headless::quote(&e)),
                    )
                    .into_bytes();
                }
            }
            let injected: Vec<&str> = events
                .iter()
                .map(|ev| match ev {
                    crate::core::ui_probe::UiEvent::Wheel { .. } => "wheel",
                    crate::core::ui_probe::UiEvent::PointerDown { .. } => "pointer_down",
                    crate::core::ui_probe::UiEvent::PointerUp { .. } => "pointer_up",
                    crate::core::ui_probe::UiEvent::PointerMove { .. } => "pointer_move",
                })
                .collect();
            headless::format_response_named(
                Some("ui-drive"),
                headless::EXIT_OK,
                &format!(",\"injected\":[{}]", injected.join(",")),
            )
            .into_bytes()
        }
        // 未知动词一律回参数错，绝不静默成功。
        _ => headless::format_response_named(
            Some(cmd),
            headless::EXIT_ARG,
            ",\"error\":\"未知动词\"",
        )
        .into_bytes(),
    }
}

pub fn run(initial: Option<PathBuf>) {
    // 图标字形：把系统自带的 Segoe MDL2 Assets 注册为私有区（PUA）回退字体。
    // 注册后所有文本里的 PUA 码位（如设置→解码器页搜索框的 E721 放大镜）自动落到
    // 这个字体渲染——DirectWrite 的系统 fallback 对 PUA 无脚本归属、匹配不到，
    // 必须显式注册（windui 文档口径）。须在 App::run 之前：渲染引擎在窗口创建时
    // 读取注册表快照。注册失败（老系统缺文件）只是图标退化为方框，其余文本不受影响。
    // 兜底不用 "C:\\Windows" 字面量（hygiene_scan 的 abs_path 规则扫盘符+反斜杠）：
    // WINDIR 缺失时用 SYSTEMDRIVE（通常 "C:"，无反斜杠不触发）拼出同一路径；
    // 双缺时退空串，注册失败仅图标退化为方框，与原行为一致。
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| {
        format!(
            "{}\\Windows",
            std::env::var("SYSTEMDRIVE").unwrap_or_default()
        )
    });
    let mdl2 = format!("{windir}\\Fonts\\segmdl2.ttf");
    let _ = windui::text::register_private_use_font(&mdl2, "Segoe MDL2 Assets");
    // 解码栈装配（幂等）：解码器后端 + SVG 渲染器。命令行入口通常已装过，
    // 但直接以库方式起窗（示例/测试）时这里必须自装。
    crate::install_decode_stack();
    // SVG 字体库后台预热（m187）：索引缓存回放 ~11 ms（仅本机首次是整扫），发生在
    // 独立线程上。就绪后首解走完整解析单趟——文字与图形同帧。放手不 join：线程只
    // 读 OnceLock/文件，退出路径零纠缠（§七 Drop 纪律）；就绪位由解码侧按需读。
    std::thread::Builder::new()
        .name("svg-font-warm".into())
        .spawn(crate::ui::svg::warm_fonts)
        .map(std::mem::forget)
        .ok();
    // ⓪ 配置先行：启动置顶与双击行为都从这来。
    let config = Rc::new(RefCell::new(Config::load()));
    // 把落盘的解码器开关灌进全局禁用集（解码线程会读它）。
    crate::decoders::set_disabled(config.borrow().decoders_disabled.clone());
    // 单笔解码超时（挂死恢复，2026-11-04）：0 = 关掉恢复机制（无限等，老行为）。
    crate::core::decode::set_decode_timeout(config.borrow().decode_timeout_s);
    // 后台解码车道（m349 T1）：预读 / 缩略图与主画面并行的线程数。
    // 必须在任何 Decoder 起线程**之前**灌入——spawn_with_sink 读的就是这组静态量。
    crate::core::decode::set_lane_workers(
        config.borrow().decode_prefetch_workers,
        config.borrow().decode_thumb_workers,
    );
    // 各扩展名的用户首选解码器同样灌进全局表（解码线程会读它；失效条目
    // 由 candidate_for_ext 静默回退自动，见 crate::decoders::preferred_candidate）。
    crate::decoders::set_preferred(config.borrow().decoders_preferred.clone());
    // 空格预览（QuickLook 式）：独立哨兵线程（低级键盘钩子 + 原生分层预览窗）。
    // 线程消息泵与主窗显隐解耦——零窗口常驻正是本功能的主场。失败只 warn：功能
    // 静默不可用，其余一切照常。
    if let Err(e) = crate::platform::spacehook::start() {
        log::warn!("空格预览哨兵线程装配失败: {e}");
    }
    let hub: Hub = Rc::new(RefCell::new(None));
    let to_tray = config.borrow().close_to_tray;

    let shared = Rc::new(Shared {
        config: config.clone(),
        hub: hub.clone(),
        theme_handle: RefCell::new(None),
        pushed_theme: RefCell::new(None),
        wins: RefCell::new(Vec::new()),
        next_id: Cell::new(1),
        active: Cell::new(0),
        hint_pending: Cell::new(
            crate::platform::session::take_prior_aborted() && !crate::decoders::safe_mode(),
        ),
        tray_shown: Cell::new(to_tray),
        started_at: Instant::now(),
        trim_stage: Cell::new(0),
        idle_trimmed: Cell::new(false),
        last_install_poll: Cell::new(Instant::now()),
        last_assoc_check: Cell::new(None),
    });

    // UI 自测通道（m353 / E01）：ui_probe=1 才起本地命名管道；默认关 = 一个可注入端点都不建。
    // 失败只 warn——自测通道起不来不影响看图主业。
    let ui_probe = if config.borrow().ui_probe {
        match crate::platform::ui_probe::UiProbe::start() {
            Ok(p) => Some(p),
            Err(e) => {
                log::warn!("[ui-probe] 自测通道启动失败: {e}");
                None
            }
        }
    } else {
        None
    };

    // ★ 常驻模式（`run_resident`）：不建主窗。界面全部由 `Window` 建出，
    //   托盘挂在应用级消息宿主上——这正是"一个进程、一个托盘、N 个窗口"的形状。
    //
    // 托盘恒装配（图标按开关显隐）：零窗口时它也是唯一入口（开窗 / 退出），
    // 所以不能等用户勾上「关闭到托盘」才装。
    let mut app = App::resident(TITLE)
        .icon(crate::ui::brand::app_icon())
        // 字体统一（2026-11-14 用户口径）：框架自绘的菜单 / tooltip / toast 与
        // 所有没显式设 family 的文本都走同一枚界面字体。字号不在这里（windui 的
        // 默认 14 只影响我们没设 size 的元素；应用内元素一律显式用 `tokens::SIZE_BODY`）。
        .theme(windui::theme::Theme {
            font_family: Some(crate::ui::tokens::FAMILY_UI.to_string()),
            ..Default::default()
        })
        .tray(crate::ui::tray::build(
            to_tray,
            config.clone(),
            hub.clone(),
            {
                let shared = shared.clone();
                Rc::new(move |tctx: &mut TrayCtx| {
                    // 多开时逐扇唤回（最近在用的那扇压最上），单窗时就是那一条。
                    for req in wake_requests(&shared, false, None) {
                        tctx.open_window(req);
                    }
                })
            },
        ));
    let tray_handle = app.tray_handle();
    // m385：取框架主题源存入 Shared。此后 apply_theme 的两处调用点都从这里拿句柄，
    // 按 cfg.ui_theme 切深/浅——框架自绘的滚动条 / 分隔条 / 菜单不再固定浅色。
    let theme_src = app.theme_handle();
    // ★ 启动即对齐一次：apply_theme 只在 base_changed 时 set，而 tokens 默认档就是深色，
    //   深色用户首帧 base_changed=false ⇒ 框架主题会停在 App 构建时那份浅色 default，
    //   永远不被纠正。这里按配置强制 set 一次，堵住这个启动缺口（set 幂等、不会多刷）。
    let base0 = crate::ui::tokens::Theme::from_config(config.borrow().ui_theme);
    theme_src.set(framework_theme_for(base0));
    // 刚才这一推要记账：不记，首帧 apply_theme 会把同一份当成"没推过"再推一次
    // （无害但白刷一帧），记了才是真正的幂等。
    *shared.pushed_theme.borrow_mut() = Some((base0, config.borrow().theme_name.clone(), false));
    *shared.theme_handle.borrow_mut() = Some(theme_src);

    // 二次启动转发：与 `main` 的 `claim_instance` 用同一 `APP_ID`。
    // 常驻模式下没有主窗可激活（`activate(0)` 自行跳过），argv 转发与回调照常——
    // **这正是多开的语义分岔点**：
    //   · `allow_multiple` 关 → 在最近的窗口里换图（历史行为，永远只有一个窗口）；
    //   · `allow_multiple` 开 → 新开一个窗口（同一进程、同一个托盘）。
    let second_tx = app.channel::<Vec<String>>({
        let shared = shared.clone();
        let config = config.clone();
        move |ctx, argv| {
            let path = crate::initial_path(&argv);
            match path {
                Some(p) => {
                    log::info!("二次启动打开：{}", p.display());
                    if config.borrow().allow_multiple {
                        open_window(&shared, ctx, Some(p));
                    } else if let Some(w) = shared.newest() {
                        crate::ui::raw_dialog::open_path(&w.viewer, &config, &p);
                        // 把（可能被别的窗口盖住的）那扇窗提到前台：同一个单例键再开一次，
                        // 平台命中即激活、配置被丢弃。
                        ctx.open_window(w.request());
                    } else {
                        open_window(&shared, ctx, Some(p));
                    }
                }
                None => {
                    log::info!("二次启动：未带文件，仅唤回窗口");
                    for req in wake_requests(&shared, false, None) {
                        ctx.open_window(req);
                    }
                }
            }
        }
    });
    app = app.single_instance(crate::APP_ID, move |argv| {
        let _ = second_tx.send(argv);
    });

    // 应用级轮询（常驻模式下挂在应用级消息宿主上，零窗口也照跑）：这里做**不属于某一扇
    // 看图窗**的事——配置落盘、设置同步、托盘显隐、宿主更新的终态、零窗口时的退出裁决。
    // 这里的 `ctx` 是消息宿主自己的：它能开窗（框架把 `open_window` 落在应用级设施上），
    // 所以"更新说明窗"不依赖任何看图窗还开着。要往用户正看着的那一扇弹提示的全局任务
    // （安装进度、插件回执、异常退出提示）仍在活动窗口的 `global_tick` 里。
    app = app.on_interval(POLL, {
        let shared = shared.clone();
        let config = config.clone();
        let hub = hub.clone();
        let tray_handle = tray_handle.clone();
        // UI 自测通道（m353）：服务端句柄随闭包活到 app 结束，Drop 时停后台线程。
        let ui_probe = ui_probe;
        move |ctx| {
            let alive = shared.prune();
            if alive == 0 {
                shared.active.set(0);
            }
            // 托盘图标跟着「关闭到托盘」显隐。**只在翻转时下发**——`set_visible` 会踢一帧。
            let want_tray = config.borrow().close_to_tray;
            if shared.tray_shown.get() != want_tray {
                shared.tray_shown.set(want_tray);
                tray_handle.set_visible(want_tray);
            }
            // 设置窗的改动（零窗口时也可能开着）→ 写配置并落盘。
            let handles = hub.borrow().as_ref().copied();
            if let Some(h) = handles {
                let mut c = config.borrow_mut();
                let _ = h.sync(&mut c);
                drop(c);
            }
            crate::core::config::poll_save(&config.borrow());
            // 主题令牌 + 框架主题源（零窗口时也要跟上，下一次开窗才是对的配色）。
            let _ = apply_theme(
                &config.borrow(),
                &shared.theme_handle(),
                &mut shared.pushed_theme.borrow_mut(),
                hub.borrow().is_some(),
            );
            // 宿主更新（M08）：后台线程只投递结果，收事件与落地（弹说明窗 / 起脚本 /
            // 退出）都在这一拍。排在配置同步之后——「检查更新」的两个地址是从 ini 读的，
            // 要用刚同步完的那份；排在空进程兜底之前——Ready 自己会投退出，不必等下一拍。
            crate::runtime::update::poll(ctx, &config, &hub);
            // 安装轮询（E29）：解码器/插件下载的**收尾**必须在一扇看图窗都没有时也能做完
            // （启用、重扫、写配置），所以它属于这一拍；至于"说一句"，排队给活动看图窗，
            // 零窗时当场丢弃并留一行取证——用户口径：没有看图窗就不弹提示。
            if shared.last_install_poll.get().elapsed() >= Duration::from_millis(250) {
                shared.last_install_poll.set(Instant::now());
                crate::ui::settings::poll_installs(&config, &hub);
            }
            if alive == 0 {
                crate::ui::settings::clear_notices();
            }
            // 空进程兜底：`close_to_tray` 关着却又一个窗口都没有 —— 没窗口就没入口，
            // 留着就是任务管理器里一枚点不动的进程。直接结束（与托盘「退出」同义）。
            if alive == 0 && !config.borrow().close_to_tray {
                windui::platform::post_quit();
            }
            // UI 自测通道（m353）：drain 后台线程收到的请求，采集状态后回写。
            // 放在 tick 末尾，且只在打开开关时——默认路径零开销。
            if let Some(probe) = ui_probe.as_ref() {
                while let Some(req) = probe.try_recv() {
                    let resp = handle_ui_probe(&req.body, &shared);
                    req.reply(resp);
                }
            }
        }
    });

    // 启动：先把第一个窗口建出来（带命令行文件），再进消息循环。
    // 走托盘/热键那条旁路队列（`App::start_window` 的同一形状），保证"窗口在进循环
    // 之前就排上"，而不是等第一拍定时器——那会让双击图片后黑屏 30 ms。
    //
    // ★ 必须走 `start_window_request()`，**不能**写成
    //   `let first = WinRt::create(..); app = app.start_window(first.request());`
    //   ——那行局部变量会活到 `run()` 的栈帧结束，也就是 `run_resident()` 返回、
    //   进程退出为止：第一扇窗的运行期状态（图、缩略图条、目录表、解码线程）
    //   因此**永远不释放**。实测后果：关掉它之后 `Shared::newest()` 仍能升级出它，
    //   托盘「显示窗口」把这扇"已经关掉"的窗口原样再开一次，旧图就回来了
    //   （用户报的"关到托盘再打开，图片没清除"正是这个）。
    app = app.start_window(start_window_request(&shared, initial.clone()));

    app.run_resident();

    // 退出兜底（K44）：权威落盘原来**只**挂在 `on_close_request` 上，而托盘「退出」走的是
    // 框架 `quit_app() → DestroyWindow`——那条路不经过 `WM_CLOSE`。放在 `run()` 返回之后：
    // 无论从哪条路退出，落盘必然执行且只此一处。
    crate::core::config::flush_save(&config.borrow());
    shared.flush_reading();
    // 空格预览的低级钩子挂在系统钩子链上。显式停用把收权从「赌进程消亡时系统替我摘」
    // 变成一句明写的动作；投递走控制线程（摘钩必须在装配它的那条线程上）。
    crate::platform::spacehook::set_enabled(false);
    // 压缩包 v0：退出时收走全部展开目录（含上次被杀进程留下的残留）；运行期不删。
    crate::core::archive::cleanup_all();
}

/// 托盘 / 二次启动要的那批窗口请求。
///
/// - `force_new == true` → 只有一条：**新建**一扇。
/// - 否则 → 把手上**所有**窗口各提交一次。每条的 `.single` 键（`viewer-{id}`）在平台
///   登记表里命中时只把它 `show_and_activate` 到前台，配置被丢弃（`FnOnce` 内容构建器
///   随之作废），不会重建窗口、也不会丢窗口状态。最近在用的那扇排在**最后一笔**，于是
///   它是最后被激活的，压在最上层。
/// - 一个窗口都没有时退化成新建一扇：零窗口常驻里这是唯一入口。
///
/// ★ 多开之前这里只返回 `newest()` 一条，多开后点托盘只回得来最近那一扇，其余窗口
/// 仍被盖着——用户读到的是"我的窗丢了"。改为逐扇唤回后行为与单窗/零窗口一脉相承：
/// 点托盘 = 手上的图都回来。
fn wake_requests(
    shared: &Rc<Shared>,
    force_new: bool,
    initial: Option<PathBuf>,
) -> Vec<WindowRequest> {
    if force_new {
        return vec![new_window_request(shared, initial)];
    }
    let mut wins = shared.alive();
    if wins.is_empty() {
        return vec![new_window_request(shared, initial)];
    }
    // 最近在用的那扇挪到最后一笔：平台按批内顺序逐个 `show_and_activate`，
    // 最后一笔落地 = 最上层（用户期待的"回到我在看的那扇"）。
    let top = shared.active.get();
    if let Some(i) = wins.iter().position(|w| w.id == top) {
        let w = wins.remove(i);
        wins.push(w);
    }
    log::info!(
        "唤回窗口 {} 扇（最上一扇 id={}）",
        wins.len(),
        wins.last().map(|w| w.id).unwrap_or(0)
    );
    wins.iter().map(|w| w.request()).collect()
}

/// 新建一扇并交出它的开窗请求。
fn new_window_request(shared: &Rc<Shared>, initial: Option<PathBuf>) -> WindowRequest {
    let w = WinRt::create(shared.clone(), initial);
    log::info!("新开看图窗口 id={}（现有 {} 个）", w.id, shared.prune());
    w.request()
}

/// 建出**启动窗口**并把它的开窗请求交回去。
///
/// 存在的唯一理由是把窗口状态的作用域关在函数里：`WinRt` 只能被框架的窗口回调持有，
/// 调用方手里不该留任何 `Rc`。写成一个函数而不是内联，是为了让"要不要留一份"
/// 这件事**写不出来**——2026-11-04 那个 `let first = ...` 就是留了一份（K189）。
fn start_window_request(shared: &Rc<Shared>, initial: Option<PathBuf>) -> WindowRequest {
    let w = WinRt::create(shared.clone(), initial);
    log::info!("启动窗口 id={}", w.id);
    // `request()` 之后这里就是最后一个强引用，返回即释放；此后窗口状态由框架那侧的
    // 回调持有，窗口关掉就连同它一起销毁。
    w.request()
}

/// 开一个新的看图窗口（不看注册表，永远新建）。
fn open_window(shared: &Rc<Shared>, ctx: &mut EventCtx, initial: Option<PathBuf>) {
    ctx.open_window(new_window_request(shared, initial));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::UiTheme;

    #[test]
    fn host_audit_window_slot_preserves_first_and_retries_next_tick() {
        let pending = Cell::new(true);
        let mut sent = false;
        let first = windui::testing::run_with_ctx(|ctx| {
            assert!(submit_window_op(ctx, &mut sent, |ctx| ctx.toggle_topmost()));
            if submit_window_op(ctx, &mut sent, |ctx| ctx.set_window_opacity(80)) {
                pending.set(false);
            }
        });
        assert!(pending.get(), "被占槽的动作必须保留待办");
        assert!(matches!(
            first.window_op,
            Some(windui::event::WindowOp::ToggleTopmost)
        ));
        sent = false;
        let next = windui::testing::run_with_ctx(|ctx| {
            if submit_window_op(ctx, &mut sent, |ctx| ctx.set_window_opacity(80)) {
                pending.set(false);
            }
        });
        assert!(next.window_op.is_some());
        assert!(!pending.get());
    }

    /// 全屏退役（2026-11-15）后固定尺寸还原判据只剩「从最大化回来」一条路：
    /// 非固定档还原不请求尺寸；仍在最大化里不请求；只有刚退出最大化才请求。
    #[test]
    fn host_audit_maximize_restore_requests_fixed_size_only_right_after_leaving() {
        assert!(!needs_restored_size(true, false, InitWindow::Maximized));
        assert!(needs_restored_size(true, false, InitWindow::Fixed));
        assert!(!needs_restored_size(true, true, InitWindow::Fixed));
    }

    /// m269：窗口形状必须等比跟着图片，不能被框架「分别夹宽高」拉变形。
    #[test]
    fn borderless_fit_keeps_aspect_and_clamps_to_work_area() {
        assert_eq!(
            fit_image_into(800, 600, 1920, 1080),
            (800, 600),
            "放得下就不缩"
        );
        assert_eq!(
            fit_image_into(6000, 4000, 1920, 1080),
            (1620, 1080),
            "横图按高缩"
        );
        assert_eq!(
            fit_image_into(4000, 6000, 1920, 1080),
            (720, 1080),
            "竖图按宽缩"
        );
        assert_eq!(
            fit_image_into(32, 16, 1920, 1080),
            (200, 100),
            "小图放大仍保形"
        );
        assert_eq!(
            fit_image_into(0, 0, 1920, 1080),
            (100, 100),
            "退化输入不产生 0 尺寸"
        );
    }

    /// 关窗三条去路与优先级：锁定 > 还有别的窗口 > 关闭到托盘 > 退出。
    ///
    /// 第二组断言是这条测试存在的理由：多窗口之后，"关掉三扇窗里的第一扇"绝不能
    /// 把整个程序带走——那正是老实现（隐藏窗口 + 单窗口模型）在用户手里炸出来的样子。
    #[test]
    fn close_decision_keeps_the_process_alive_while_other_windows_open() {
        assert_eq!(
            close_action(true, true, true),
            CloseAction::Cancel,
            "锁定态只取消，不得顺手关掉"
        );
        assert_eq!(close_action(true, false, true), CloseAction::Cancel);
        assert_eq!(
            close_action(false, true, false),
            CloseAction::Close,
            "还有别的窗口时，关这一扇不该退进程（哪怕没开托盘）"
        );
        assert_eq!(
            close_action(false, false, true),
            CloseAction::Close,
            "最后一扇 + 关闭到托盘：窗口关掉，进程留在托盘"
        );
        assert_eq!(
            close_action(false, false, false),
            CloseAction::Quit,
            "最后一扇且没开托盘：连进程一起退"
        );
    }

    /// 极简模式的配置→窗口差分：m330 起所有 UI 入口都写配置，但 `applied` 闸仍保证
    /// **配置没变就不重复推**（`Signal::set` 是 App 级标脏）；直接改 chrome 也不会被
    /// 每帧覆写回去（m51-D 的老不变量）。
    #[test]
    fn minimal_mode_sync_pushes_only_when_config_changes() {
        let chrome = Chrome::new(false);
        let applied = Cell::new(false);

        // 菜单把当前窗口临时切成极简：配置没变，这一帧不许推回去。
        chrome.minimal_mode.set(true);
        assert!(!apply_minimal_mode(&chrome, false, &applied));
        assert!(
            chrome.minimal_mode.get(),
            "配置值未变时，轮询不许覆盖菜单的临时切换"
        );

        // 设置页把配置翻成开：推进 applied（窗口已经是极简，不需要重绘）。
        assert!(!apply_minimal_mode(&chrome, true, &applied));
        assert!(applied.get(), "配置值必须被记住，下一次翻转才推得动");

        // 取消勾选：当场退出极简，并报告需要重绘。
        assert!(apply_minimal_mode(&chrome, false, &applied));
        assert!(!chrome.minimal_mode.get(), "取消勾选要当场生效");
        assert!(!applied.get());
    }

    /// m329：旋转角度是**按图**的。切图必须同时做三件事——角度归零、基线归零、
    /// 重新绑定；同一张图重复 tick 不许每拍重绑，回到空窗要解绑。
    /// 用户报障的现场：窗开着切图，旧角度留在信号里、绑定却失效，再点入口没反应。
    #[test]
    fn switching_images_rebinds_the_rotate_angle() {
        use std::path::Path;
        let chrome = Chrome::new(false);
        let a = Path::new(r"C:\pics\a.jpg");
        let b = Path::new(r"C:\pics\b.jpg");

        assert!(rebind_rotate(&chrome, Some(a)), "首张图要建立绑定");
        chrome.rotate_deg.set(21.0);

        assert!(rebind_rotate(&chrome, Some(b)), "换图要重新绑定");
        assert_eq!(chrome.rotate_deg.get(), 0.0, "换图后角度必须归零");
        assert_eq!(chrome.rotate_base.get(), 0.0, "取消基线也要归零");
        assert_eq!(chrome.rotate_path.get().as_deref(), Some(b));

        assert!(!rebind_rotate(&chrome, Some(b)), "同一张图不许每拍重绑");
        assert!(rebind_rotate(&chrome, None), "回到空窗要解绑");
        assert!(chrome.rotate_path.get().is_none());
        assert!(!rebind_rotate(&chrome, None), "空窗重复 tick 不再动手");
    }

    /// m329：换图只记一次；同一张图重复 tick 不重复触发“关表单窗”。
    #[test]
    fn image_change_is_noted_once_per_path() {
        let last = RefCell::new(None);
        let a = Some(PathBuf::from(r"C:\pics\a.jpg"));
        let b = Some(PathBuf::from(r"C:\pics\b.jpg"));

        assert!(note_image_change(&last, &a), "第一张图是一次变化");
        assert!(!note_image_change(&last, &a), "同一张图不许重复触发");
        assert!(note_image_change(&last, &b), "换图要触发");
        assert!(note_image_change(&last, &None), "回到空窗也要触发");
        assert!(!note_image_change(&last, &None), "空窗重复 tick 不再动手");
    }

    /// m329：换图时主窗 tick 真的去关了「跳转 / RAW 参数」两扇表单窗，
    /// 且没有把“钉住辅图”的辅图跳转窗误关掉。
    #[test]
    fn image_bound_form_windows_are_closed_on_switch() {
        let src = include_str!("mod.rs");
        let prod = &src[..src.find("\n#[cfg(test)]").unwrap_or(src.len())];
        assert!(
            prod.contains("close_image_bound_forms(ctx, &self.viewer)"),
            "window_tick 没接上“换图关表单窗”"
        );
        assert!(
            prod.contains("\"goto\"") && prod.contains("\"raw-params\""),
            "要关的窗名单少了跳转或 RAW 参数"
        );
        assert!(
            !prod.contains("\"goto-companion\""),
            "辅图跳转不归主图 tick 管（辅图可能被钉住）"
        );
    }

    /// 形状钉子的公共量具：取生产区（`#[cfg(test)]` 之前）里 `from`→`to` 之间那段。
    /// 锚点一律用符号名——行号不参与判定（注释挪一行就让行号失效，且没有门禁读行号）。
    fn prod_span(from: &str, to: &str) -> String {
        let src = include_str!("mod.rs");
        let prod = &src[..src.find("\n#[cfg(test)]").unwrap_or(src.len())];
        let s = prod
            .find(from)
            .unwrap_or_else(|| panic!("找不到锚点 {from}"));
        let e = prod.find(to).unwrap_or_else(|| panic!("找不到锚点 {to}"));
        assert!(s < e, "锚点顺序倒了：{from} → {to}");
        prod[s..e].to_string()
    }

    /// M08：更新事件的消费点必须在**应用级** interval 上，不能在只跑活动看图窗的
    /// `global_tick` 里。挂在 `global_tick` 上的形状是：用户点完「检查更新」把窗关到
    /// 托盘 → 零窗口 → 那一拍不跑 → 下载完成的终态没人收，直到下次开窗才突然重启；
    /// 而投请求的设置/关于窗此刻是开着的，缺的只是收事件的人。
    #[test]
    fn update_events_are_consumed_by_the_app_level_tick() {
        assert!(
            prod_span("app = app.on_interval(POLL", "app = app.start_window(")
                .contains("update::poll(ctx,"),
            "更新事件必须在应用级 interval 里收（零窗口时那一拍也照跑）"
        );
        // 只查一处会放过"两边都收"：那条会把同一条终态应用两遍（说明窗开两次、
        // Ready 起两遍脚本），所以另一侧必须断言**没有**。
        assert!(
            !prod_span("fn global_tick", "fn nav_step").contains("update::poll("),
            "global_tick 只在活动看图窗跑，消费点留在里面就是 M08 本体"
        );
    }

    /// E29：安装的**收尾**归应用级那一拍（零看图窗也要把启用/重扫/落盘做完），
    /// **提示**归活动看图窗（框架只在窗口路径落地 toast，宿主 ctx 上弹了等于没弹）。
    /// 两处放错都是静默故障：前者＝关到托盘后 DLL 下完不启用；后者＝用户什么也看不到。
    #[test]
    fn install_finalization_is_app_level_while_toasts_stay_on_the_window() {
        let app = prod_span("app = app.on_interval(POLL", "app = app.start_window(");
        assert!(
            app.contains("settings::poll_installs(&config, &hub)"),
            "安装收尾没挂在应用级那一拍"
        );
        assert!(
            app.contains("clear_notices()"),
            "零看图窗时没人丢弃排队的话（用户口径：零窗不弹提示）"
        );
        let window = prod_span("fn global_tick", "fn nav_step");
        assert!(
            window.contains("take_notices()"),
            "提示没在活动看图窗里弹出"
        );
        assert!(
            !window.contains("poll_installs("),
            "收尾又搬回只跑活动窗的那一拍＝M08 同族缺陷回归"
        );
    }

    /// 三个会话态从配置对齐到窗口：设置页勾上棋盘格的那一帧就上屏；
    /// 没变化时不报重绘（静止省电的老规矩）。
    #[test]
    fn session_flags_follow_config() {
        let chrome = Chrome::new(false);
        let mut cfg = Config::default();
        assert!(
            !apply_session_flags(
                &chrome,
                &cfg,
                &Cell::new(crate::ui::chrome::session_flags_gen())
            ),
            "全默认不该报重绘"
        );

        cfg.checker = true;
        cfg.filmstrip = true;
        cfg.locked = true;
        assert!(
            apply_session_flags(
                &chrome,
                &cfg,
                &Cell::new(crate::ui::chrome::session_flags_gen())
            ),
            "翻转要报重绘"
        );
        assert!(
            chrome.strip_fit_request.get(),
            "刚打开条要请 paint 检查一次「放不下先放大窗口」"
        );
        chrome.strip_fit_request.set(false); // 相当于 paint 消费掉
        assert!(chrome.checker.get() && chrome.filmstrip.get() && chrome.locked.get());
        assert!(
            !apply_session_flags(
                &chrome,
                &cfg,
                &Cell::new(crate::ui::chrome::session_flags_gen())
            ),
            "已对齐后不该反复重绘"
        );
        assert!(
            !chrome.strip_fit_request.get(),
            "没有变化就不该反复请求放大（否则用户拉不小窗口）"
        );

        cfg.checker = false;
        assert!(apply_session_flags(
            &chrome,
            &cfg,
            &Cell::new(crate::ui::chrome::session_flags_gen())
        ));
        assert!(!chrome.checker.get(), "取消勾选棋盘格要当场生效");
        assert!(chrome.filmstrip.get(), "其余两位不该被顺手改掉");
    }

    /// 看图窗口配色随配置推给渲染令牌 + 框架主题源：首次报重绘、同值不重复报、换档立刻生效。
    ///
    /// ★ 令牌是**全局** `AtomicU8`，本用例一定把状态复原——单线程跑（仓规约
    ///   `--test-threads=1`）时它不会和别的用例交叉，但复原是不给别人留坑的底线。
    /// ★ m385：框架主题用 detached 句柄验（真句柄只能从 App 取，测试里建不了 App）。
    #[test]
    fn theme_follows_config_and_reports_once() {
        // ★ 不假设"这台机器此刻是什么主题"：tokens 那边有它自己的用例，跑在前面的
        //   已经改过全局值。先把令牌钉到深色，后面的断言才与执行顺序无关。
        crate::ui::tokens::set_theme(crate::ui::tokens::Theme::Dark);
        let theme_src = ThemeHandle::detached(windui::theme::Theme::dark());
        let light_bg = windui::theme::Theme::default().palette.bg;
        let mut cfg = Config::default();
        // 首次必须把框架主题推下去（否则框架停在内置浅色 default），此后同值不再推。
        let mut pushed = None;
        assert!(
            apply_theme(&cfg, &theme_src, &mut pushed, false),
            "首次调用必须推一次框架主题"
        );
        assert!(
            !apply_theme(&cfg, &theme_src, &mut pushed, false),
            "同值不该反复重绘"
        );
        assert_eq!(
            crate::ui::tokens::theme(),
            crate::ui::tokens::Theme::Dark,
            "默认档必须是深色"
        );
        assert_eq!(
            theme_src.current().palette.bg,
            light_bg,
            "设置页控件恒为浅色，不随主窗初始深色变黑"
        );

        cfg.ui_theme = UiTheme::Light;
        assert!(
            apply_theme(&cfg, &theme_src, &mut pushed, false),
            "换主题要报重绘"
        );
        assert_eq!(
            crate::ui::tokens::theme(),
            crate::ui::tokens::Theme::Light,
            "下拉换成浅色后令牌必须跟着换"
        );
        assert_eq!(
            theme_src.current().palette.bg,
            light_bg,
            "框架控件底色始终浅色；主窗菜单由 t.menu.* 跟随 ui_theme"
        );

        // 复原：全局状态不留给后面的用例。
        cfg.ui_theme = UiTheme::Dark;
        assert!(apply_theme(&cfg, &theme_src, &mut pushed, false));
        assert_eq!(crate::ui::tokens::theme(), crate::ui::tokens::Theme::Dark);
        assert_eq!(
            theme_src.current().palette.bg,
            light_bg,
            "切回深色主窗时设置页控件仍保持浅色"
        );
    }

    /// m385 续：主题菜单回调会**自己**先 `tokens::set_theme`（为了当帧就换色），
    /// 于是 tick 里 `apply_theme` 看到的 `base_changed` 恒为 false；内置档没有 ini
    /// 覆盖时 `colors_changed` 也是 false ⇒ 框架主题不 set，右键菜单 / 滚动条要**重启**
    /// 才跟上（用户实测报的就是这个）。这里把"回调已换令牌"的情形原样重放。
    #[test]
    fn framework_theme_follows_even_when_tokens_already_switched() {
        let theme_src = ThemeHandle::detached(windui::theme::Theme::dark());
        let light_bg = windui::theme::Theme::default().palette.bg;
        let mut cfg = Config::default();
        let mut pushed = None;
        assert!(apply_theme(&cfg, &theme_src, &mut pushed, false));
        assert_eq!(theme_src.current().palette.bg, light_bg);

        // 重放菜单项回调：令牌当场先换，配置随后才被 tick 读到。
        crate::ui::tokens::set_theme(crate::ui::tokens::Theme::Light);
        cfg.ui_theme = UiTheme::Light;
        assert!(
            apply_theme(&cfg, &theme_src, &mut pushed, false),
            "令牌已被回调换过，框架主题仍必须推下去"
        );
        assert_eq!(
            theme_src.current().palette.bg,
            light_bg,
            "菜单 / 滚动条必须当场翻浅，不该等重启"
        );

        // 复原：全局令牌不留给后面的用例。
        crate::ui::tokens::set_theme(crate::ui::tokens::Theme::Dark);
    }

    /// 设置窗恒为浅底深字，打开期间下拉弹层也必须浅色；关窗后恢复浮层跟随看图主题。
    #[test]
    fn settings_window_keeps_dropdown_popup_light() {
        use crate::ui::tokens as tk;
        let c = |rgb: [u8; 3]| windui::geometry::Color::rgb(rgb[0], rgb[1], rgb[2]);

        crate::ui::tokens::set_theme(tk::Theme::Dark);
        let theme_src = ThemeHandle::detached(windui::theme::Theme::dark());
        let cfg = Config::default();
        let mut pushed = None;
        apply_theme(&cfg, &theme_src, &mut pushed, false);
        let viewer_bg = theme_src.current().menu.bg;
        assert_ne!(
            viewer_bg,
            Some(c(tk::BG)),
            "深色看图窗的菜单底应跟浮层令牌，不是浅色设置页白底"
        );

        assert!(
            apply_theme(&cfg, &theme_src, &mut pushed, true),
            "打开设置窗应把下拉弹层切成浅色"
        );
        let cur = theme_src.current();
        let m = &cur.menu;
        assert_eq!(m.bg, Some(c(tk::BG)), "设置窗下拉弹层底应为浅色白底");
        assert_eq!(m.text, Some(c(tk::TEXT)), "设置窗下拉文字应为深色");
        assert_eq!(m.border, Some(c(tk::BORDER)), "设置窗下拉边框应为浅灰");

        assert!(
            !apply_theme(&cfg, &theme_src, &mut pushed, true),
            "设置窗开着且配置没变时不该反复重绘"
        );
        assert!(
            apply_theme(&cfg, &theme_src, &mut pushed, false),
            "关掉设置窗应恢复浮层主题"
        );
        assert_eq!(
            theme_src.current().menu.bg,
            viewer_bg,
            "关窗后看图菜单应回到原来的浮层色"
        );
    }

    /// 设置页 / 对话框永远是白底深字；即使看图窗口 `ui_theme=dark`，
    /// 全局框架控件的 palette 也必须保持浅色，否则下拉框 / 勾选框会在白页里发黑。
    /// 主窗右键菜单仍通过 `t.menu.*` 单独跟随 tokens 浮层色。
    #[test]
    fn settings_controls_stay_light_when_viewer_is_dark() {
        crate::ui::tokens::set_theme(crate::ui::tokens::Theme::Dark);
        let t = framework_theme_for(crate::ui::tokens::Theme::Dark);
        let light = windui::theme::Theme::default();
        assert_eq!(t.palette.bg, light.palette.bg, "设置页控件底色不随主窗变深");
        assert_eq!(
            t.palette.surface, light.palette.surface,
            "下拉/卡片不得发黑"
        );
        let opaque = |c: windui::geometry::Color| windui::geometry::Color::rgb(c.r, c.g, c.b);
        assert_eq!(t.menu.bg, Some(opaque(crate::ui::tokens::pill_bg())));
    }

    /// m385：右键菜单底色必须取 tokens 的浮层色（pill_bg，强制不透明），
    /// 不能是 windui 内置 palette.surface（深色档 slate-800 `#1E293B` 深蓝）——
    /// 后者正是用户报的「菜单一直深蓝，不跟主题」的病灶。
    #[test]
    fn context_menu_bg_uses_tokens_not_builtin_slate() {
        for base in [
            crate::ui::tokens::Theme::Dark,
            crate::ui::tokens::Theme::Light,
        ] {
            // pill_bg() 读全局令牌，先把它钉到本轮档位，两轮才各自可比。
            crate::ui::tokens::set_theme(base);
            let t = framework_theme_for(base);
            let menu_bg = t.menu.bg.expect("菜单底色应由 tokens 灌入");
            // 不透明：pill_bg 自带 alpha，直接当菜单底会透出画面。
            assert_eq!(menu_bg.a, 255, "{base:?}: 菜单底必须不透明");
            let builtin = match base {
                crate::ui::tokens::Theme::Dark => windui::theme::Theme::dark(),
                crate::ui::tokens::Theme::Light => windui::theme::Theme::default(),
            };
            // 深色档才是病灶：内置 slate-800 深蓝 ≠ tokens 胶囊深灰。
            // 浅色档恰好两者都是纯白，跳过这条比较（不是缺陷，只是同色巧合）。
            if matches!(base, crate::ui::tokens::Theme::Dark) {
                assert_ne!(
                    (menu_bg.r, menu_bg.g, menu_bg.b),
                    (
                        builtin.palette.surface.r,
                        builtin.palette.surface.g,
                        builtin.palette.surface.b
                    ),
                    "深色菜单底不该是内置 slate surface（深蓝病灶）"
                );
            }
            // 与同档 tokens 的 pill_bg 同 RGB（忽略其 alpha）。
            let pill = crate::ui::tokens::pill_bg();
            assert_eq!(
                (menu_bg.r, menu_bg.g, menu_bg.b),
                (pill.r, pill.g, pill.b),
                "{base:?}: 菜单底必须与胶囊同色，才是同一套浮层配色"
            );
        }
        // 复原全局令牌。
        crate::ui::tokens::set_theme(crate::ui::tokens::Theme::Dark);
    }

    /// m385 续二：菜单的**外投影**也要跟主题，且深浅方向相反。
    ///
    /// 框架内置默认恒为黑色 22%：浅色档正常，深色档压在近黑画面上等于没画——
    /// 用户 2026-12-12 报的就是「浅色有暗影、深色看不到任何边界」。
    /// 这里钉住三件事：取的是 tokens 的 `shadow`、深档必须是浅色、两档都带 alpha。
    #[test]
    fn context_menu_shadow_follows_tokens() {
        for base in [
            crate::ui::tokens::Theme::Dark,
            crate::ui::tokens::Theme::Light,
        ] {
            // shadow() 读全局令牌，先钉到本轮档位。
            crate::ui::tokens::set_theme(base);
            let t = framework_theme_for(base);
            let sh = t.menu.shadow_color.expect("菜单投影色应由 tokens 灌入");
            let want = crate::ui::tokens::shadow();
            assert_eq!(
                (sh.r, sh.g, sh.b, sh.a),
                (want.r, want.g, want.b, want.a),
                "{base:?}: 投影色必须取自 tokens.shadow（否则改 ini 改不动它）"
            );
            assert!(
                sh.a > 0 && sh.a < 255,
                "{base:?}: 投影必须带部分透明，满不透明会变成一圈硬边"
            );
            match base {
                crate::ui::tokens::Theme::Dark => assert_eq!(
                    (sh.r, sh.g, sh.b),
                    (255, 255, 255),
                    "深色档投影必须是浅色：黑影子压在近黑底上等于没画"
                ),
                crate::ui::tokens::Theme::Light => assert_eq!(
                    (sh.r, sh.g, sh.b),
                    (0, 0, 0),
                    "浅色档投影沿用黑：浮层比背景亮，要压一层暗影才立体"
                ),
            }
        }
        // 复原全局令牌。
        crate::ui::tokens::set_theme(crate::ui::tokens::Theme::Dark);
    }

    /// 页式文件 / 动图内部翻页必须只走 +1：辅图页已冻结，再 +2 会让主图跳过一页/帧。
    #[test]
    fn paged_primary_navigation_never_double_steps() {
        use crate::ui::companion::{CompanionSource, LinkMode};
        assert_eq!(
            navigation_step(true, CompanionSource::NextInPrimary, LinkMode::Linked, true),
            1,
            "页式文件内部不能 +2"
        );
        assert_eq!(
            navigation_step(
                true,
                CompanionSource::NextInPrimary,
                LinkMode::Linked,
                false
            ),
            2,
            "非页式文件仍按文件对 +2"
        );
        assert_eq!(
            navigation_step(true, CompanionSource::OwnSequence, LinkMode::Linked, false),
            1,
            "自选来源只走 +1"
        );
        assert_eq!(
            navigation_step(
                false,
                CompanionSource::NextInPrimary,
                LinkMode::Linked,
                false
            ),
            1,
            "主辅视图关闭时永远 +1"
        );
    }
}
