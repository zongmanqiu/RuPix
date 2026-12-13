//! 左栏文件面板（m382）：与右侧信息面板**对称**的独立坞。
//!
//! ★ 为什么要有这个模块：文件面板原先只是 `ImageCanvas` 内部自绘的一块（`tree_w` 从
//!   画布里"挖"出去一块），于是它拿不到 windui 的 `SplitHandle`——宽度拖动的光标、按下
//!   抓取、夹取全得手写一套，与右栏信息面板成了两套实现（用户 2026-11-30 真机反馈
//!   "为什么文件面板这里不是这样"）。现在它是真正的 widget：布局里与画布并列，
//!   中间夹一枚 [`PanelSplitHandle`](super::info_panel::PanelSplitHandle)，两栏共用
//!   同一套拖动 / 光标 / 夹取 / 标题行。
//!
//! 本模块只放**左栏自己的**东西：
//! - [`FilesPanel`]：会话态（比例信号、可见性）；
//! - [`panel_px`]：比例 → 像素（与 `tree::width_for` 同一真源，纯函数可单测）；
//! - [`FilePanel`]：widget 外壳——绘制转发给 `ui::tree`、指针处理在本模块内完成。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windui::core::{EventCtx, Widget};
use windui::event::{CursorShape, Event, MouseButton, PointerKind};
use windui::geometry::{Rect, Size};
use windui::prelude::*;
use windui::render::Canvas;
use windui::signal::{signal, Signal};
use windui::style::Style;
use windui::text::TextEngine;

use super::canvas::{FilePanelState, TreeScrub};
use super::tree;
use crate::core::config::{Config, FILE_LIST_RATIO_DEFAULT};

/// 左栏文件面板的会话态（按窗）。
///
/// 与 [`super::info_panel::InfoPanel`] 同一定式，但**刻意更薄**：左栏宽度只有"比例"
/// 一个维度（像素由 [`panel_px`] 每次现算），不像信息面板那样还要维护目标像素
/// ——后者是为了"窗口缩小再放大回来能回到原宽度"，而左栏的下限/上限本来就是比例。
pub struct FilesPanel {
    /// 左栏占**可用宽**（整窗内容宽扣掉两个抓手）的比例。唯一真值；
    /// 持久化在 `config.file_list_ratio`，建窗时灌种子（[`Self::init_from`]）。
    pub share: Signal<f32>,
    /// 本拍左栏到底显不显示（文件列表开着，或包层树有层可列，且不是无边框形态）。
    /// 由 `runtime::window_tick` 每拍回写——布局权重与 `info.tick` 的基准宽都要它。
    pub visible: Cell<bool>,
    /// 左栏状态正本（文件列表 + 包层树 + 浏览目录）。绘制、命中、键盘全读写这一份
    /// ——`ImageCanvas` 的键盘入口也拿它，所以不存在"两份游标"。
    pub state: Rc<FilePanelState>,
}

impl Default for FilesPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl FilesPanel {
    pub fn new() -> Self {
        Self {
            share: signal(FILE_LIST_RATIO_DEFAULT),
            visible: Cell::new(false),
            state: Rc::new(FilePanelState::new()),
        }
    }

    /// 建窗时把持久偏好灌成会话态。之后本窗以本结构为真值，配置只作落点。
    pub fn init_from(&self, cfg: &Config) {
        self.share.set(cfg.file_list_ratio);
        // 首帧就摆对：`runtime` 的每拍刷新要等到第一次 interval，先在这里给个种子，
        // 否则开着的左栏会先以 0 宽渲染一帧再"弹"出来。
        self.visible.set(cfg.file_list && !cfg.borderless);
    }

    /// 用户拖完抓手：把比例落进配置（值没变就不碰，避免每帧推后防抖）。
    pub fn persist_share(&self, cfg: &Rc<RefCell<Config>>) {
        let share = self.share.get();
        let cur = cfg.borrow().file_list_ratio;
        if (cur - share).abs() < 0.0001 {
            return;
        }
        cfg.borrow_mut().file_list_ratio = share;
        crate::core::config::mark_dirty();
    }
}

/// 左栏在 `avail_w` 宽里该占多少像素（逻辑 dp）。
///
/// 真源是 [`tree::width_for`]——它已经处理了"百分比 × 内容宽"、绝对下限
/// (`SIDE_PANEL_PX_MIN`)、比例上限，以及"画面至少留 `SIDE_VIEW_PX_MIN`"这条
/// **冲突时让树窄下去**的规矩。这里只做取整，不另立一套限界。
pub fn panel_px(avail_w: i32, share: f32) -> i32 {
    tree::width_for(avail_w.max(1) as f32, share) as i32
}

/// 画布 / 右栏两栏的权重（像素当权重，供 `Element::weight_when`）。
///
/// ★ m382 回归修复：`content_w` 是 runtime 传来的**整行宽扣掉左栏之后**的可用宽
/// （见 `runtime::window_tick` 与 `InfoPanel::tick`）。画布与右栏两栏的权重之和
/// 必须**正好等于 `content_w`**，这样「左栏权重(`left_px`) + 画布 + 右栏」= 整行宽，
/// windui 按权重瓜分时不会放大，左栏右缘才紧贴分隔条。
///
/// 旧实现在这里又减了一次 `left_px`（`rest = content_w - left_px`），使三栏权重和
/// 变成 `content_w`、比整行宽少了一个左栏宽，windui 于是在栏目之间按比例吐出空白——
/// 真机症状是文件列表右缘到分隔蓝线之间露出的那几像素。
pub fn pane_weights(content_w: i32, ratio: f32, right_visible: bool) -> (f32, f32) {
    let base = content_w.max(1) as f32;
    if right_visible {
        (base * ratio, base * (1.0 - ratio))
    } else {
        // 右栏收起时它不参与布局（visible_when=false 的子类不进权重池）。画布必须
        // 吃满整个 content_w；若仍只拿 base*ratio，权重池就少了右栏那份 (1-ratio)，
        // windui 按比例把剩下的栏目放大 —— 左栏被撑宽、画布左缘右移，两者之间露出
        // 一条随窗口变宽的空白（真机 m382 回归）。
        (base, 0.0)
    }
}

/// 左栏 widget：绘制转发给 `ui::tree`（文件列表 / 包层树），指针与键盘都在这里。
///
/// 它不持有自己的状态——所有可变量都在共享的 [`FilePanelState`] 里（键盘仍由画布
/// 转发进来，两条入口读写同一份，不存在两份游标）。
pub struct FilePanel {
    viewer: Rc<RefCell<crate::core::viewer::Viewer>>,
    config: Rc<RefCell<Config>>,
    state: Rc<FilePanelState>,
}

impl FilePanel {
    pub fn new(
        viewer: Rc<RefCell<crate::core::viewer::Viewer>>,
        config: Rc<RefCell<Config>>,
        state: Rc<FilePanelState>,
    ) -> Self {
        Self {
            viewer,
            config,
            state,
        }
    }
}

impl Widget for FilePanel {
    fn measure(&self, avail: Size, _style: &Style, _text: &mut dyn TextEngine) -> Size {
        // 宽度由布局的 weight 给定（见 `ui::window`），这里只声明"愿意填满"。
        Size::new(avail.w, avail.h)
    }

    fn paint(
        &self,
        _bounds: Rect,
        content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let panel = Rect::new(content.x, content.y, content.w, content.h);
        if panel.w <= 0 || panel.h <= 0 {
            return;
        }
        let file_list = self.config.borrow().file_list;
        if file_list {
            self.paint_file_list(canvas, panel);
        } else {
            self.paint_tree(canvas, panel);
        }
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &windui::event::Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        let pos = (p.pos.x as f32, p.pos.y as f32);
        match p.kind {
            PointerKind::Wheel(delta) => self.on_wheel(ctx, delta, pos, p.mods.shift),
            PointerKind::Enter | PointerKind::Move => self.on_move(ctx, pos),
            PointerKind::Up => self.on_up(ctx),
            PointerKind::Down if p.button == MouseButton::Left => self.on_down(ctx, pos),
            _ => false,
        }
    }

    /// 左栏本身没有"可拖"语义（抓手是它旁边那枚独立控件），保持箭头。
    fn cursor(&self) -> CursorShape {
        CursorShape::Arrow
    }

    /// 按下左栏**不夺焦、也不清掉画布的焦点**。
    ///
    /// 键盘（Alt+K 筛选、↑↓ 选行、Enter 打开、Esc 取消）仍由画布统一处理——画布是
    /// `autofocus` 的那一个，而 `dispatch_key` 的目标是 `Option<NodeId>`：一次 blur 就
    /// 让此后所有快捷键失灵，且界面上完全看不出原因。左侧面板与菜单栏同理，属于
    /// "附属面板"，点它不该把全局快捷键掐掉。
    fn preserves_focus(&self) -> bool {
        true
    }

    /// 锁定 / 隐藏时清交互态：两种滚动指示与两处悬停高亮。
    ///
    /// 不清的话指针拖到一半被锁住，滚动指示会冻在拖动中（`span` 还是旧值），
    /// 解锁后一有 Move 就把首行拽到别处——与画布那边 `clear_panel_hover` 同一条理由。
    fn reset_interaction(&mut self) {
        let st = &self.state;
        st.fl_scrub.set(None);
        st.tree_scrub.set(None);
        st.fl_hover.set(None);
        st.tree_hover.set(None);
    }
}

impl FilePanel {
    /// 指针在不在某个矩形里（逻辑坐标）。
    fn inside(r: Rect, pos: (f32, f32)) -> bool {
        r.contains(Point {
            x: pos.0 as i32,
            y: pos.1 as i32,
        })
    }

    /// 滚轮：在包层树上滚树、在文件列表上滚列表，**不缩放、不换图**（m300 / m368）。
    ///
    /// 方向与缩略图条同轴：Windows 向上滚给 +120，列表惯例"向下滚 = 看后面"，
    /// 所以统一经 [`wheel_nav_dir`](super::canvas::wheel_nav_dir) 翻号。
    fn on_wheel(&self, ctx: &mut EventCtx, delta: i32, pos: (f32, f32), shift: bool) -> bool {
        let st = &self.state;
        if let Some(tp) = st.tree_at.get() {
            if Self::inside(tp, pos) {
                let (acc, dir) = super::canvas::wheel_detent(st.wheel_acc.get(), delta);
                st.wheel_acc.set(acc);
                if dir != 0 {
                    let cap = tree::capacity(tp.h, tree::tree_bottom(st.tree_truncated.get()));
                    let max = tree::max_first(st.tree_nodes.borrow().len(), cap);
                    let from = st.tree_first.get();
                    let next = (from as isize
                        + super::canvas::wheel_nav_dir(dir) * (if shift { 5 } else { 1 }))
                    .clamp(0, max as isize) as usize;
                    if st.tree_first.replace(next) != next {
                        ctx.mark_dirty();
                    }
                }
                return true;
            }
        }
        if let Some(fp) = st.fl_at.get() {
            if Self::inside(fp, pos) {
                let (acc, dir) = super::canvas::wheel_detent(st.wheel_acc.get(), delta);
                st.wheel_acc.set(acc);
                if dir != 0 {
                    let hits = {
                        let e = st.fl_entries.borrow();
                        let q = st.fl_query.borrow();
                        crate::core::file_list::hit_count(&e, q.trim())
                    };
                    let cap = tree::capacity(fp.h, tree::STATUS_H);
                    let max = tree::max_first(hits, cap) as isize;
                    let step = if shift { cap } else { 1 } as isize;
                    let next = (st.fl_first.get() as isize
                        + super::canvas::wheel_nav_dir(dir) * step)
                        .clamp(0, max) as usize;
                    if st.fl_first.replace(next) != next {
                        ctx.mark_dirty();
                    }
                }
                return true;
            }
        }
        false
    }

    /// 悬停 + 两种滚动指示的拖动（指针跑出面板也不会断，m307 / m370）。
    fn on_move(&self, ctx: &mut EventCtx, pos: (f32, f32)) -> bool {
        let st = &self.state;
        if let Some(s) = st.fl_scrub.get() {
            let first = super::canvas::tree_scrub_first(&s, pos.1);
            if st.fl_first.replace(first) != first {
                ctx.mark_dirty();
            }
            return true;
        }
        if let Some(s) = st.tree_scrub.get() {
            let first = super::canvas::tree_scrub_first(&s, pos.1);
            if st.tree_first.replace(first) != first {
                ctx.mark_dirty();
            }
            return true;
        }
        // 悬停只在这一行的归属变了才重绘——一屏几十行，每次 Move 都标脏会很浪费。
        let th = match st.tree_at.get() {
            Some(tp) if Self::inside(tp, pos) => {
                let nodes = st.tree_nodes.borrow();
                let bottom = tree::tree_bottom(st.tree_truncated.get());
                let cap = tree::capacity(tp.h, bottom);
                let first = st.tree_first.get().min(tree::max_first(nodes.len(), cap));
                tree::hit(tp, nodes.len(), first, pos, bottom)
            }
            _ => None,
        };
        if st.tree_hover.replace(th) != th {
            ctx.mark_dirty();
        }
        let fh = match st.fl_at.get() {
            Some(fp) if Self::inside(fp, pos) => {
                let entries = st.fl_entries.borrow();
                let query = st.fl_query.borrow().clone();
                let n = crate::core::file_list::hit_count(&entries, &query);
                let cap = tree::capacity(fp.h, tree::STATUS_H);
                let first = st.fl_first.get().min(tree::max_first(n, cap));
                tree::hit(fp, n, first, pos, tree::STATUS_H)
            }
            _ => None,
        };
        if st.fl_hover.replace(fh) != fh {
            ctx.mark_dirty();
        }
        false
    }

    /// 松手：两种滚动指示一起清。
    fn on_up(&self, ctx: &mut EventCtx) -> bool {
        let was = self.state.tree_scrub.replace(None).is_some();
        let was_fl = self.state.fl_scrub.replace(None).is_some();
        if was || was_fl {
            ctx.release_capture();
            ctx.mark_dirty();
            return true;
        }
        false
    }

    /// 按下：先判滚动指示（点在条上不是"打开那一项"），再按行命中打开。
    ///
    /// 行命中必须与绘制**同一套过滤**（[`crate::core::file_list::matches`]）——
    /// 两处各写一遍就是 m370 那个"点第 3 行打开第 2 行"的老 bug。
    fn on_down(&self, ctx: &mut EventCtx, pos: (f32, f32)) -> bool {
        let st = &self.state;
        if let Some(fp) = st.fl_at.get() {
            if !Self::inside(fp, pos) {
                return false;
            }
            // ① 滚动指示：几何与换算全复用树那套（`scroll_at` / `TreeScrub`）。
            {
                let hits_n = {
                    let e = st.fl_entries.borrow();
                    let q = st.fl_query.borrow();
                    crate::core::file_list::hit_count(&e, &q)
                };
                let cap = tree::capacity(fp.h, tree::STATUS_H);
                let cur_first = st.fl_first.get().min(tree::max_first(hits_n, cap));
                if let Some((track, thumb)) =
                    tree::scroll_at(fp, cur_first, cap, hits_n, tree::STATUS_H, pos)
                {
                    let span = (track.h - thumb.h).max(0) as f32;
                    let max_first = tree::max_first(hits_n, cap);
                    let on_thumb = Self::inside(thumb, pos);
                    let first = if on_thumb {
                        super::canvas::tree_scrub_first(
                            &TreeScrub {
                                grab_at: pos.1,
                                thumb0: (thumb.y - track.y) as f32,
                                span,
                                max_first,
                            },
                            pos.1,
                        )
                    } else {
                        super::canvas::tree_scrub_jump(
                            pos.1,
                            track.y as f32,
                            thumb.h as f32,
                            span,
                            max_first,
                        )
                    };
                    st.fl_first.set(first);
                    let thumb0 = if max_first > 0 && span > 0.0 {
                        (first as f32 / max_first as f32) * span
                    } else {
                        0.0
                    };
                    st.fl_scrub.set(Some(TreeScrub {
                        grab_at: pos.1,
                        thumb0,
                        span,
                        max_first,
                    }));
                    // m384：抓住指针。不抓的话拖动靠"指针还在本控件里"命中，手一滑到
                    //   旁边的分隔条（命中区更宽 + raised）就再也收不到 Move，滚动条会
                    //   自己停住——用户实报"移动到间隔线上就停了"。
                    ctx.capture();
                    ctx.mark_dirty();
                    return true;
                }
            }
            // ② 行命中 → 打开。
            let target = {
                let entries = st.fl_entries.borrow();
                let query = st.fl_query.borrow().clone();
                let hits: Vec<&crate::core::file_list::Entry> = entries
                    .iter()
                    .filter(|e| crate::core::file_list::matches(e, &query))
                    .collect();
                let cap = tree::capacity(fp.h, tree::STATUS_H);
                let first = st.fl_first.get().min(tree::max_first(hits.len(), cap));
                tree::hit(fp, hits.len(), first, pos, tree::STATUS_H)
                    .and_then(|i| hits.get(i).map(|e| (e.kind, e.path.clone(), e.seg.clone())))
            };
            if let Some((kind, path, seg)) = target.filter(|(kind, _, _)| kind.actionable()) {
                if let Some(seg) = seg {
                    // 压缩包层项：seg 为空 = 回上层，非空 = 进子层。
                    let cur = self
                        .viewer
                        .borrow()
                        .gallery_dir()
                        .and_then(crate::core::archive::here);
                    if let Some((source, mut segs)) = cur {
                        if seg.is_empty() {
                            segs.pop();
                        } else {
                            segs.push(seg);
                        }
                        super::canvas::open_layer_in(&self.viewer, &source, &segs);
                    }
                } else {
                    // m379：点目录 / 「返回上层」先记下导航目标——目标若没有图片，
                    // `Viewer::open` 会报 NoImages 清空清单，但面板靠 `fl_browse_dir`
                    // 仍停在该目录、可继续返回。点图片则不记（由 gallery_dir 接管）。
                    if matches!(
                        kind,
                        crate::core::file_list::Kind::Parent | crate::core::file_list::Kind::Dir
                    ) {
                        *st.fl_browse_dir.borrow_mut() = Some(path.clone());
                    }
                    self.viewer.borrow_mut().open(&path);
                }
                ctx.mark_dirty();
            }
            return true;
        }
        // 包层树：点一行 = 进那一层（滚动指示优先，m307）。
        if let Some(tp) = st.tree_at.get() {
            if !Self::inside(tp, pos) {
                return false;
            }
            let bottom = tree::tree_bottom(st.tree_truncated.get());
            let n = st.tree_nodes.borrow().len();
            let cap = tree::capacity(tp.h, bottom);
            let cur_first = st.tree_first.get().min(tree::max_first(n, cap));
            if let Some((track, thumb)) = tree::scroll_at(tp, cur_first, cap, n, bottom, pos) {
                let span = (track.h - thumb.h).max(0) as f32;
                let max_first = tree::max_first(n, cap);
                let first = if Self::inside(thumb, pos) {
                    super::canvas::tree_scrub_first(
                        &TreeScrub {
                            grab_at: pos.1,
                            thumb0: (thumb.y - track.y) as f32,
                            span,
                            max_first,
                        },
                        pos.1,
                    )
                } else {
                    super::canvas::tree_scrub_jump(
                        pos.1,
                        track.y as f32,
                        thumb.h as f32,
                        span,
                        max_first,
                    )
                };
                st.tree_first.set(first);
                let thumb0 = if max_first > 0 && span > 0.0 {
                    (first as f32 / max_first as f32) * span
                } else {
                    0.0
                };
                st.tree_scrub.set(Some(TreeScrub {
                    grab_at: pos.1,
                    thumb0,
                    span,
                    max_first,
                }));
                // 同上：包层树的滚动指示也要抓住指针。
                ctx.capture();
                ctx.mark_dirty();
                return true;
            }
            let (segs, same) = {
                let nodes = st.tree_nodes.borrow();
                let first = st.tree_first.get().min(tree::max_first(nodes.len(), cap));
                match tree::hit(tp, nodes.len(), first, pos, bottom) {
                    Some(i) => {
                        let s = nodes[i].segs.clone();
                        let same = st.tree_segs.borrow().as_deref() == Some(s.as_slice());
                        (Some(s), same)
                    }
                    None => (None, false),
                }
            };
            // 点自己那一层不重开：那是"原地刷新"，只会让画面白闪一下。
            if let (Some(segs), false) = (segs, same) {
                let src = self
                    .viewer
                    .borrow()
                    .gallery_dir()
                    .and_then(crate::core::archive::here)
                    .map(|(s, _)| s);
                if let Some(src) = src {
                    super::canvas::open_layer_in(&self.viewer, &src, &segs);
                    ctx.mark_dirty();
                }
            }
            return true;
        }
        false
    }
}

impl FilePanel {
    /// 普通目录的文件列表（m367）：列图片 + 子层 + 回上层，底部一行状态栏。
    ///
    /// 逻辑与 m382 之前 `ImageCanvas::paint` 里那段**逐字同源**，只是几何来源从
    /// "画布里挖出的一块"变成了"widget 自己的 content"。
    fn paint_file_list(&self, canvas: &mut dyn Canvas, panel: Rect) {
        let state = &self.state;
        let entries = state.fl_entries.borrow();
        let query = state.fl_query.borrow().clone();
        let hits = crate::core::file_list::hit_count(&entries, &query);
        let cap = tree::capacity(panel.h, tree::STATUS_H);
        let max = tree::max_first(hits, cap);
        let mut first = state.fl_first.get().min(max);

        // m370：当前图在**命中表**里是第几行——只换图时才重扫（1 万项的表不每帧扫）。
        // 高亮与自动跟随都靠它：否则列表只是一张静态清单，看不出"我在看哪张"。
        let cur_path = self.viewer.borrow().current_path();
        if *state.fl_cur_for.borrow() != cur_path {
            *state.fl_cur_for.borrow_mut() = cur_path.clone();
            // m377：行号计算与 Alt+K 进入筛选共用同一个 `row_of_path`。
            let row = cur_path
                .as_deref()
                .and_then(|want| crate::core::file_list::row_of_path(&entries, &query, want));
            state.fl_cur_row.set(row);
            // 换图就跟随：目标行不在窗口里时翻过去，落在 1/3 处（上下都留余量）。
            if let Some(row) = row {
                if row < first || row >= first + cap {
                    first = row.saturating_sub(cap / 3).min(max);
                    state.fl_first.set(first);
                }
            }
        }

        // 筛选态高亮归用户游标（他在选）；平时高亮当前正在看的那张。
        let cur = if state.fl_filtering.get() {
            Some(state.fl_cursor.get().min(hits.saturating_sub(1)))
        } else {
            state.fl_cur_row.get()
        };
        tree::paint_file_list(
            canvas,
            panel,
            &entries,
            &query,
            cur,
            first,
            state.fl_hover.get(),
            state.fl_scrub.get().is_some(),
        );
        // 命中几何与绘制同源：指针处理直接用这一份（"画在哪就点在哪"）。
        state.fl_at.set(Some(panel));
        state.tree_at.set(None);
    }

    /// 压缩包层的层级树（m300）：`file_list` 关掉时的回落形态。
    fn paint_tree(&self, canvas: &mut dyn Canvas, panel: Rect) {
        let state = &self.state;
        let nodes = state.tree_nodes.borrow();
        if nodes.is_empty() {
            state.fl_at.set(None);
            state.tree_at.set(None);
            return;
        }
        let cur = state
            .tree_segs
            .borrow()
            .as_ref()
            .and_then(|s| nodes.iter().position(|n| &n.segs == s));
        // 滚动夹一次：换层后节点数变少时，旧首行可能越界（那时整棵树都是空的，
        // 夹到 0 比留一个越界值安全）。
        let bottom = tree::tree_bottom(state.tree_truncated.get());
        let cap = tree::capacity(panel.h, bottom);
        let max = tree::max_first(nodes.len(), cap);
        let first = state.tree_first.get().min(max);
        state.tree_first.set(first);
        tree::paint(
            canvas,
            panel,
            &nodes,
            cur,
            first,
            state.tree_hover.get(),
            bottom,
            state.tree_scrub.get().is_some(),
        );
        state.tree_at.set(Some(panel));
        state.fl_at.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ★ m382 回归：三栏权重和必须 = 整行宽，windui 才不放大、左栏右缘才贴分隔条。
    ///
    /// `content_w` 是整行宽扣掉左栏后的可用宽；左栏权重 = `left_px`；
    /// 右栏可见时：画布 + 右栏权重 = `content_w`；三栏相加 = 整行宽。
    #[test]
    fn pane_weights_sum_to_content_w_no_double_deduct() {
        let total_w = 231i32;
        let left_px = panel_px(total_w - 60, 0.26);
        let content_w = total_w - left_px; // runtime 传入的基准
        let (canvas, right) = pane_weights(content_w, 0.72, true);

        // 画布 + 右栏 = content_w（旧实现这里误减 left_px，会少一个左栏宽）。
        assert!(
            (canvas + right - content_w as f32).abs() < 0.01,
            "画布+右栏权重必须等于 content_w"
        );
        // 三栏权重和 = 整行宽 —— windui 按权重瓜分时不放大的充要条件。
        assert!(
            (left_px as f32 + canvas + right - total_w as f32).abs() < 0.01,
            "三栏权重和必须等于整行宽，否则栏目间露缝"
        );
    }

    /// ★ m382 回归：右栏收起后它不进权重池，画布若仍只拿 ratio 那份，
    ///   剩下的 (1-ratio) 没人分 → windui 把左栏和画布按比例放大 → 栏目间露缝。
    ///   修法：右栏隐藏时画布吃满 content_w。
    #[test]
    fn pane_weights_canvas_takes_all_when_right_hidden() {
        let content_w = 580i32;
        let (canvas, right) = pane_weights(content_w, 0.72, false);
        assert_eq!(right, 0.0, "右栏隐藏时权重为 0");
        assert_eq!(canvas, content_w as f32, "右栏隐藏时画布吃满 content_w");
        // 左栏权重(left_px) + 画布(content_w) = 整行宽，权重池不缺 → 不放大。
    }

    /// 左栏像素与 `tree::width_for` 同一真源：比例 × 可用宽，夹在两个绝对限界之间。
    #[test]
    fn panel_px_follows_share_with_caps() {
        // 1000 宽、26% ⇒ 260（区间内原样）。
        assert_eq!(panel_px(1000, 0.26), 260);
        // 极窄窗：不低于绝对下限 96，也不把画面挤没。
        let narrow = panel_px(200, 0.26);
        assert!(narrow >= 96, "低于下限时要抬到 96，实际 {narrow}");
        assert!(narrow <= 100, "极窄窗还得给画面留位置，实际 {narrow}");
        // 超上限：`TREE_MAX`（320）是硬顶，比 30% 先到。
        assert_eq!(panel_px(1200, 0.90), 320, "硬顶是 TREE_MAX=320");
        // 未到硬顶时按 30% 封。
        assert_eq!(panel_px(800, 0.90), 240, "800×0.3=240 < 320，按比例上限");
        // 宽度未知（首帧）不许 panic。
        assert!(panel_px(0, 0.26) >= 0);
    }

    /// m382（从 `canvas` 迁来）：树上的按下由左栏自己**吞掉**。
    ///
    /// 以前这条钉的是"画布收到树上的点击后不进拖窗/拖图"；现在左栏是独立控件，
    /// 物理上就轮不到画布——但"吞掉"这个返回值仍是它与画布的分界：返回 `false`
    /// 会让事件继续往父层走，锁定时就可能被当成拖窗口。
    #[test]
    fn tree_click_is_swallowed() {
        use crate::core::decode::{Decoder, Done};
        use windui::event::{MouseButton, PointerEvent, PointerKind};
        use windui::geometry::Point;

        let (tx, _rx) = std::sync::mpsc::channel::<Done>();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let v = crate::core::viewer::Viewer::new(Rc::new(Decoder::spawn_with(tx)), cfg.clone());
        let viewer = Rc::new(RefCell::new(v));
        let state = Rc::new(FilePanelState::new());
        *state.tree_nodes.borrow_mut() = (0..4)
            .map(|i| crate::core::archive::TreeNode {
                segs: if i == 0 {
                    Vec::new()
                } else {
                    vec![format!("n{i}")]
                },
                label: format!("n{i}"),
                dir: true,
                depth: i,
                images: i,
            })
            .collect();
        let panel = tree::panel(Rect::new(0, 0, 200, 600), 200.0);
        state.tree_at.set(Some(panel));
        let mut p = FilePanel::new(viewer, cfg, state.clone());
        let r = tree::row_rect(panel, 2);
        let at = Point::new(r.x + 30, r.y + 10);

        let eaten = std::cell::Cell::new(false);
        windui::testing::run_with_ctx(|ctx| {
            eaten.set(p.on_event(
                ctx,
                &Event::Pointer(PointerEvent::single(
                    PointerKind::Down,
                    at,
                    MouseButton::Left,
                )),
            ));
        });
        assert!(eaten.get(), "树上的按下必须被左栏吞掉");
    }

    /// m382（从 `canvas` 迁来）：锁定 / 隐藏时框架调 `reset_interaction`，
    /// 悬停高亮与两种滚动指示都必须清干净——否则解锁后一有 Move 就把首行拽走。
    #[test]
    fn reset_interaction_clears_hover() {
        use crate::core::decode::{Decoder, Done};
        let (tx, _rx) = std::sync::mpsc::channel::<Done>();
        let cfg = Rc::new(RefCell::new(Config::default()));
        let v = crate::core::viewer::Viewer::new(Rc::new(Decoder::spawn_with(tx)), cfg.clone());
        let state = Rc::new(FilePanelState::new());
        state.tree_hover.set(Some(2));
        state.fl_hover.set(Some(3));
        state.fl_scrub.set(Some(TreeScrub {
            grab_at: 10.0,
            thumb0: 0.0,
            span: 100.0,
            max_first: 50,
        }));
        state.tree_scrub.set(Some(TreeScrub {
            grab_at: 10.0,
            thumb0: 0.0,
            span: 100.0,
            max_first: 50,
        }));

        let mut p = FilePanel::new(Rc::new(RefCell::new(v)), cfg, state.clone());
        p.reset_interaction();
        assert_eq!(state.tree_hover.get(), None, "树上悬停没清");
        assert_eq!(state.fl_hover.get(), None, "列表悬停没清");
        assert!(state.fl_scrub.get().is_none(), "列表滚动指示没清");
        assert!(state.tree_scrub.get().is_none(), "树滚动指示没清");
    }
}
