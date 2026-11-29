//! 文件树面板（m300）：压缩包打开时贴在画面**最左侧**，缩略图条在它右边。
//!
//! 为什么是树而不是右键「本包 ▸」：右键那套要求用户**记住**自己在哪一层、上一层叫什么，
//! 包里套包时来回跳很容易迷路；树把结构摆在那儿，"看见就能点"。
//!
//! 树只列**层**（目录与子包），不列图片：它回答的是"包里有哪些层"，不是"有哪些文件"。
//!
//! ★ 几何与命中是同一份：`row_rect` 说画在哪，`hit` 就说点到了谁。两处各算一遍是这类
//!   面板最常见的错位来源（见 `chrome::to_canvas` 与 `info_rect` 的教训）。

use windui::geometry::Color;
use windui::geometry::{Point, Rect};
use windui::render::{Canvas, Paint};
use windui::spec::Align;
use windui::text::TextStyle;

use super::{fill_panel_open, tokens as tk, FlatEdges};
use crate::core::archive::TreeNode;
use crate::core::file_list::{Entry as FileEntry, Kind as FileKind};

/// 树的目标宽度（逻辑 dp）：够放「两级缩进 + 图标 + 八来个中文字」。
pub const TREE_W: f32 = 184.0;
/// 收窄时的下限：再窄连图标带一个字都放不下，那时宁可让画面受点委屈也不把树删掉
/// ——树是进层的**唯一**入口，隐藏它等于把人锁在当前层。
pub const TREE_MIN: f32 = 112.0;
// 原 `MIN_VIEW_W = 220.0` 已删（m378）：它与 `config::SIDE_VIEW_PX_MIN` 同值同义、
// 且在本文件只被注释引用、代码从未用过 —— 正是 E09「MIN_VIEW_W 未用」那条。
// 画面下限的唯一真源留在 config，`width_for` 直接用它。

const PAD: i32 = 8;
const ROW_H: i32 = 26;
/// 每一级缩进。
const INDENT: i32 = 13;
/// 图标边长与图标后的空隙。
const ICON: f32 = 11.0;
const ICON_GAP: i32 = 6;

/// 树在 `vw` 宽的内容区里该多宽（m373：按用户选的**比例**）。
///
/// `share` 是占内容宽的比例（0.08..=0.30，见 config），夹进绝对区间
/// [`SIDE_PANEL_PX_MIN`, `TREE_MAX`]；画面至少留 [`SIDE_VIEW_PX_MIN`](crate::core::config::SIDE_VIEW_PX_MIN)——
/// 冲突时**让树窄下去**，不让它消失。默认 0.26 时与 m366 的 26% 一致。
pub fn width_for(vw: f32, share: f32) -> f32 {
    use crate::core::config::{SIDE_PANEL_PX_MIN, SIDE_VIEW_PX_MIN};
    let by_pct = (vw * share).round();
    let lo = SIDE_PANEL_PX_MIN as f32;
    let hi = TREE_MAX.min(vw * FILE_LIST_SHARE_MAX);
    let want = by_pct.clamp(lo, hi.max(lo));
    // 画面至少留 SIDE_VIEW_PX_MIN：极窄窗口让树缩下去，不把画面挤没。
    want.min((vw - SIDE_VIEW_PX_MIN as f32).max(lo.min(vw * 0.5)))
}

/// m374：左栏与画布相接的那条细线色 —— 与右栏信息面板的 `SplitHandle` 同源
/// （windui 主题的 `split.handle`，浅色 #E2E8F0 / 深色 #2E3B50）。
/// 旧的 `tk::panel_edge()` 深色 α=0（不画），正是"右栏有白线、左栏没有"的根因。
pub(crate) fn panel_edge_color() -> windui::geometry::Color {
    let th = windui::theme::current();
    th.split.handle(&th.palette)
}

/// 左栏比例上限（30%，与 config 的 `FILE_LIST_RATIO_MAX` 同）。
pub const FILE_LIST_SHARE_MAX: f32 = 0.30;
/// 左栏绝对上限（比 m366 固定的 `TREE_W`=184 宽不少，但仍不挤占画面）。
pub const TREE_MAX: f32 = 320.0;

/// 树面板的矩形（**视口绝对坐标**，与命中同一套）。贴 `content` 的最左边一整条。
pub fn panel(content: Rect, w: f32) -> Rect {
    Rect::new(content.x, content.y, w as i32, content.h)
}

/// 截断提示占的高度：与一行节点同高，画在面板最下面。
const NOTICE_H: i32 = ROW_H;
/// m380：文件面板底部状态栏高度。比一行节点矮——用户真机「状态栏太高」，26dp 只放
/// 一句「共 N 项」太空。18dp 够一行小字（SIZE_BODY 13）且不抢列表空间。
pub const STATUS_H: i32 = 18;
/// 树的底部预留高度：有截断提示占一行，否则 0。调用处用它代替原来的 `notice` 布尔。
pub fn tree_bottom(truncated: bool) -> i32 {
    if truncated {
        NOTICE_H
    } else {
        0
    }
}

/// 滚动指示的视觉厚度 / 最小滑块长 / 命中热区。
/// ★ m374：`BAR_T` 改用 windui 框架滚动条的 `TRACK_W`（7），`BAR_HIT` 已是框架的
/// `HIT_W`（16）——文件面板的滚动条与信息面板 / 设置页那套**同宽同色**，
/// 不再是自绘的一套浮层样式。
const BAR_T: f32 = windui::core::scrollbar::TRACK_W;
const BAR_MIN: f32 = 24.0;
const BAR_HIT: f32 = windui::core::scrollbar::HIT_W as f32;
/// 树没列全时给的一句。短到最窄的树也装得下（112 - 16 = 96dp）。
const NOTICE_TEXT: &str = "还有层没列出";

/// 一屏能放几行（至少 1）。`bottom` = 底部预留的像素高度（树的提示行 / 文件面板的状态栏）。
pub fn capacity(ph: i32, bottom: i32) -> usize {
    let usable = ph - 2 * PAD - bottom;
    ((usable / ROW_H).max(1)) as usize
}

/// 底部预留区（状态栏 / 提示行）的矩形（**视口绝对坐标**，与 `row_rect` / `hit` 同一套）。
pub fn bottom_rect(panel: Rect, bottom: i32) -> Rect {
    Rect::new(
        panel.x + PAD,
        panel.y + panel.h - PAD - bottom,
        (panel.w - 2 * PAD).max(1),
        bottom,
    )
}

/// 截断提示的矩形（树专用，固定一行高）。
pub fn notice_rect(panel: Rect) -> Rect {
    bottom_rect(panel, NOTICE_H)
}

/// 节点占用的那块矩形（扣掉上下内边距与底部提示行）。滚动条只走这一块，
/// 所以它永远不会压住「还有层没列出」那一行。
pub fn rows_area(panel: Rect, bottom: i32) -> Rect {
    let h = panel.h - 2 * PAD - bottom;
    Rect::new(
        panel.x + PAD,
        panel.y + PAD,
        (panel.w - 2 * PAD).max(1),
        h.max(1),
    )
}

/// 纵向滚动指示：一屏放得下就**没有**（既没有条也没有热区）。
///
/// 返回 `(轨道, 滑块)`，**视口绝对坐标**。贴右缘**内侧** 2dp：树右缘是「相接边」
/// （m302 把它做成直角），条画在面板内部，不压那条边。
pub fn scroll_bar(
    panel: Rect,
    first: usize,
    cap: usize,
    n: usize,
    bottom: i32,
) -> Option<(Rect, Rect)> {
    let cap = cap.max(1);
    if n <= cap || panel.w <= 0 || panel.h <= 0 {
        return None;
    }
    let area = rows_area(panel, bottom);
    let (track_h, thumb_h) = bar_lens(area, cap, n);
    let max_first = (n - cap) as f32;
    let traveled = (first.min(n - cap)) as f32 / max_first;
    let slide = ((track_h - thumb_h) as f32 * traveled) as i32;
    // m380：滚动条离右缘用 windui 框架的 `MARGIN`（3dp），不再用行区左留白的 `PAD`（8dp）。
    //   旧版条离边 8px，和右栏 / 设置页那套贴边滚动条（3px）对不齐，用户一眼看出"不是一家"。
    let x = panel.x + panel.w - windui::core::scrollbar::MARGIN as i32 - BAR_T as i32;
    Some((
        Rect::new(x, area.y, BAR_T as i32, track_h),
        Rect::new(x, area.y + slide, BAR_T as i32, thumb_h),
    ))
}

/// 轨道长与滑块长。`scroll_bar` 与点轨道跳转共用这一份 ⇒ 两处算出来的行程一样，
/// 「点一下再拖」不会先跳一截。
fn bar_lens(area: Rect, cap: usize, n: usize) -> (i32, i32) {
    let track_h = area.h.max(1);
    let thumb_h = ((track_h as f32 * cap as f32 / n as f32) as i32)
        .max(BAR_MIN as i32)
        .min(track_h);
    (track_h, thumb_h)
}

/// 滚动指示的**命中**：热区比视觉条厚，居中铺开（6dp 的条没人拖得住）。
/// 判据与 [`scroll_bar`] 同源：`None` = 一屏放得下 = 既没有指示也没有热区。
pub fn scroll_at(
    panel: Rect,
    first: usize,
    cap: usize,
    n: usize,
    bottom: i32,
    pos: (f32, f32),
) -> Option<(Rect, Rect)> {
    let (track, thumb) = scroll_bar(panel, first, cap, n, bottom)?;
    let pad = ((BAR_HIT - BAR_T) / 2.0) as i32;
    let hot = Rect::new(track.x - pad, track.y, BAR_HIT as i32, track.h);
    let inside = pos.0 >= hot.x as f32
        && pos.0 < (hot.x + hot.w) as f32
        && pos.1 >= hot.y as f32
        && pos.1 < (hot.y + hot.h) as f32;
    inside.then_some((track, thumb))
}

/// 第 `i` 行（可见序号，已扣掉滚动偏移）的矩形。
///
/// 整行可点，所以缩进只影响**画**，不影响命中——缩进放在 `paint` 里加。
pub fn row_rect(panel: Rect, i: usize) -> Rect {
    Rect::new(
        panel.x + PAD,
        panel.y + PAD + i as i32 * ROW_H,
        (panel.w - 2 * PAD).max(1),
        ROW_H,
    )
}

/// 首行下标的上限：树比一屏长时才需要滚。
pub fn max_first(n: usize, cap: usize) -> usize {
    n.saturating_sub(cap.max(1))
}

/// 点到了哪一行（返回节点下标）。点在面板外、或者落在最后半行留白上 ⇒ `None`。
pub fn hit(panel: Rect, n: usize, first: usize, pos: (f32, f32), bottom: i32) -> Option<usize> {
    let p = Point {
        x: pos.0 as i32,
        y: pos.1 as i32,
    };
    if !panel.contains(p) {
        return None;
    }
    // 行只画在 `row_rect`（左右各留 PAD），命中也要按同一条边界：点在面板左右
    // 那 8px 空白条上不该进层（2026-11-24 审计 M56）。
    let row = row_rect(panel, 0);
    if p.x < row.x || p.x >= row.x + row.w {
        return None;
    }
    let dy = p.y - panel.y - PAD;
    if dy < 0 {
        return None;
    }
    // ★ m306：提示那一行不是节点，点它不许进层；顺带把「点到一屏之外」也挡掉
    //   （原来只查 idx < n，尾部留白上的点击会命中一个根本没画出来的节点）。
    if bottom > 0 && bottom_rect(panel, bottom).contains(p) {
        return None;
    }
    let idx = first + (dy / ROW_H) as usize;
    let cap = capacity(panel.h, bottom);
    (idx < n && idx < first + cap).then_some(idx)
}

/// 画整棵树。`cur` 是当前层在 `nodes` 里的下标（`None` = 找不到，不高亮）。
pub fn paint(
    canvas: &mut dyn Canvas,
    panel: Rect,
    nodes: &[TreeNode],
    cur: Option<usize>,
    first: usize,
    hover: Option<usize>,
    bottom: i32,
) {
    if nodes.is_empty() || panel.w <= 0 || panel.h <= 0 {
        return;
    }
    // ★ m302：树是**第三块地**，既不是看图区底色也不是缩略图条底色。上一版取了
    //   看图区的 `empty_bg`，真机截图里树与画面同为 #F6F6F8，整块面板等于没画。
    // ★ 右缘与缩略图条 / 看图区相接 ⇒ 直角；贴窗口外缘的角也一并抹平
    //   （`square_window=true`），避免圆角外面漏出窗口底色。
    fill_panel_open(
        canvas,
        panel,
        10.0,
        // ★ m383：右缘直角但**不描边**——那条线由旁边的 `PanelSplitHandle` 独占。
        //   面板再画一条（`x+w-1`）就与把手那条（`x+w`）成了相邻两像素，视觉 2dp；
        //   而且标题行会盖住内侧那条的上半段，看着"上半细、下半粗"。
        FlatEdges::new(false, true, false).quiet_right(),
        true,
        &Paint::fill(tk::tree_bg()),
        &Paint::fill(panel_edge_color()),
    );

    let cap = capacity(panel.h, bottom);
    let ts = TextStyle::new(super::tokens::SIZE_BODY);
    let text = tk::overlay_text();

    for (i, node) in nodes.iter().enumerate().skip(first).take(cap) {
        let r = row_rect(panel, i - first);
        let is_cur = cur == Some(i);
        if is_cur {
            // ★ m309：当前层靠**两个**信号标识——不透明底 + 左缘竖条。
            //   旧写法用 `slot_cur`（6% 黑叠加，本来是给缩略图格压图用的），
            //   压在实心的 `tree_bg` 上只差 14 级灰，真机上等于没标。
            canvas.fill_round_rect(
                r.x as f32,
                r.y as f32,
                r.w as f32,
                r.h as f32,
                4.0,
                &Paint::fill(tk::tree_cur()),
            );
            // 竖条贴**面板内缘**，与缩进无关：depth 再深也不会跟图标挤在一起。
            // 它同时是区分手段——hover 只有淡底、没有竖条，两者靠形状分开，
            // 不靠灰度差（6 级灰的差别人眼本来就分不出来）。
            canvas.fill_round_rect(
                panel.x as f32 + 3.0,
                r.y as f32 + 3.0,
                3.0,
                (ROW_H - 6) as f32,
                1.5,
                &Paint::fill(text),
            );
        } else if hover == Some(i) {
            canvas.fill_round_rect(
                r.x as f32,
                r.y as f32,
                r.w as f32,
                r.h as f32,
                4.0,
                &Paint::fill(tk::slot_hover()),
            );
        }

        // 缩进 + 图标。根节点（depth 0）缩进为 0，所以包名贴着面板左缘。
        let ix = (r.x + node.depth as i32 * INDENT) as f32;
        let iy = r.y as f32 + (ROW_H as f32 - ICON) / 2.0;
        if node.dir {
            icon_dir(canvas, ix, iy, tk::overlay_text_muted());
        } else {
            icon_pack(canvas, ix, iy, tk::overlay_text_active());
        }

        // 尾部的图数：只在**有图**时画。空层画个 "0" 只是噪音，而且空层本来就该靠
        // 色彩（次要色）区分——进得去、但里面没图。
        let mut right_pad = PAD;
        let count = node.images.to_string();
        let count_w = if node.images > 0 {
            let ts_small = TextStyle::new(super::tokens::SIZE_BODY);
            let m = canvas.measure_text(&count, &ts_small);
            let w = m.w;
            canvas.draw_text(
                &count,
                Rect::new(r.right() - PAD - w, r.y + 4, w, ROW_H - 8),
                tk::overlay_text_muted(),
                Align::Center,
                &ts_small,
            );
            right_pad += w + 6;
            w
        } else {
            0
        };
        let _ = count_w;

        let tx = ix + ICON + ICON_GAP as f32;
        let avail = (r.right() - right_pad) as f32 - tx;
        if avail <= 4.0 {
            continue;
        }
        let label = clip(&node.label, avail, super::tokens::SIZE_BODY);
        let color = if node.images > 0 || node.depth == 0 {
            text
        } else {
            tk::overlay_text_muted()
        };
        canvas.draw_text(
            &label,
            Rect::new(tx as i32, r.y, avail.max(1.0) as i32, ROW_H),
            color,
            Align::Start,
            &ts,
        );
    }
    // ★ m306：树被层级预算截断时，被截掉的那几支「看起来就是没有子层」。
    //   只在 `notice` 为真时多这一行；普通包一个字都不多，节点数量也不变。
    if bottom > 0 {
        paint_notice(canvas, panel, bottom);
    }
    // ★ m307：树比一屏长才有滚动指示。轨道只覆盖 `rows_area`，不压提示行。
    if let Some((track, thumb)) = scroll_bar(panel, first, cap, nodes.len(), bottom) {
        paint_scroll(canvas, track, thumb);
    }
}

/// m374：滚动条绘制——与 windui 框架的 `scrollbar` 同口径（同色、同宽）。
/// `track()` 默认 `None`（不画轨道，只露滑块），与信息面板 / 设置页那套一致；
/// 旧的 `strip_track/strip_thumb` 是另一套浮层样式，才显得"文件面板的滚动条不同"。
fn paint_scroll(canvas: &mut dyn Canvas, track: Rect, thumb: Rect) {
    if let Some(track_color) = windui::core::scrollbar::track() {
        canvas.fill_round_rect(
            track.x as f32,
            track.y as f32,
            track.w as f32,
            track.h as f32,
            1.0,
            &Paint::fill(track_color),
        );
    }
    canvas.fill_round_rect(
        thumb.x as f32,
        thumb.y as f32,
        thumb.w as f32,
        thumb.h as f32,
        1.0,
        &Paint::fill(windui::core::scrollbar::thumb(false)),
    );
}

/// 树底部的一行提示。用次要色，看着是注脚而不是又一个可点的层。
fn paint_notice(canvas: &mut dyn Canvas, panel: Rect, bottom: i32) {
    let r = bottom_rect(panel, bottom);
    canvas.draw_text(
        &clip(NOTICE_TEXT, r.w as f32, super::tokens::SIZE_BODY),
        r,
        tk::overlay_text_muted(),
        Align::Start,
        &TextStyle::new(super::tokens::SIZE_BODY),
    );
}

/// 文件夹图标：一个方块 + 顶部左边一小截"标签"。
fn icon_dir(canvas: &mut dyn Canvas, x: f32, y: f32, c: Color) {
    canvas.fill_rect(x, y + 3.0, ICON, ICON - 3.0, &Paint::fill(c));
    canvas.fill_rect(x, y, ICON * 0.45, 3.0, &Paint::fill(c));
}

/// 子包图标：圆角方块 + 中间一条横线（"扎起来的箱子"）。
fn icon_pack(canvas: &mut dyn Canvas, x: f32, y: f32, c: Color) {
    canvas.fill_round_rect(x, y, ICON, ICON, 2.0, &Paint::fill(c));
    canvas.fill_rect(
        x,
        y + ICON / 2.0 - 0.5,
        ICON,
        1.0,
        &Paint::fill(tk::tree_bg()),
    );
}

/// 按估算宽度截断，末尾补省略号。
///
/// 不用 `measure_text` 逐行量：一屏二三十行、每行一次全量测量，纯属白烧。
/// 估算按「ASCII 约 0.55 个字号、其余约 1 个字号」——宁可早一点截断，也不要让
/// 文字压到右上角的图数上。
fn clip(text: &str, max_w: f32, size: f32) -> String {
    if max_w <= size * 0.6 {
        return String::new();
    }
    let mut w = 0.0f32;
    let mut out = String::new();
    for c in text.chars() {
        let cw = if c.is_ascii() { size * 0.55 } else { size };
        // 留一个省略号的余量。
        if w + cw > max_w - size * 0.8 {
            out.push('…');
            return out;
        }
        w += cw;
        out.push(c);
    }
    out
}

/// 文件列表的一行图形：目录 / 子包 / 图片 / 回上层，各用一个可分辨的小图标。
/// 与树的图标同一套尺寸（ICON / ICON_GAP），并排站着不像是两套东西。
fn icon_file(canvas: &mut dyn Canvas, kind: FileKind, x: f32, y: f32, c: Color) {
    match kind {
        FileKind::Dir => icon_dir(canvas, x, y, c),
        FileKind::Pack => icon_pack(canvas, x, y, c),
        FileKind::Parent => {
            // 回上层：一个左箭头。
            canvas.fill_rect(
                x + ICON * 0.4,
                y + ICON / 2.0 - 1.0,
                ICON * 0.6,
                2.0,
                &Paint::fill(c),
            );
            canvas.fill_rect(x, y + ICON / 2.0 - 3.0, 6.0, 6.0, &Paint::fill(c));
        }
        FileKind::Image => {
            // 图片：方框里一个小点（"画面"）。
            canvas.fill_rect(x, y, ICON, ICON, &Paint::fill(c));
            canvas.fill_rect(
                x + ICON / 2.0 - 1.0,
                y + ICON / 2.0 - 1.0,
                2.0,
                2.0,
                &Paint::fill(tk::tree_bg()),
            );
        }
        FileKind::Other => {
            // 不认领的文件（m371）：一个空心的小方框 —— 与图片的实心方框区分，
            // 一眼看出"这不归它管"。颜色由调用方传 muted，整行置灰。
            canvas.stroke_round_rect(
                x + 1.0,
                y + 1.0,
                ICON - 2.0,
                ICON - 2.0,
                1.0,
                1.0,
                &Paint::fill(c),
            );
        }
    }
}

/// 画普通目录的文件列表（m366 / E13-P1）。
///
/// 与 `paint`（层树）共用面板几何 / 行矩形 / 滚动条 / 截断提示，
/// 只是数据换成 `core::file_list::Entry`。两者互斥出现，不叠加。
pub fn paint_file_list(
    canvas: &mut dyn Canvas,
    panel: Rect,
    entries: &[FileEntry],
    query: &str,
    cur: Option<usize>,
    first: usize,
    hover: Option<usize>,
) {
    if panel.w <= 0 || panel.h <= 0 {
        return;
    }
    // m374：面板底色先画——空表 / 无命中也要有一块面板在，不能整块消失。
    // 接触边走 panel_edge_color()（与右侧 SplitHandle 同源），两侧细线一致。
    fill_panel_open(
        canvas,
        panel,
        10.0,
        // ★ m383：右缘直角但**不描边**——那条线由旁边的 `PanelSplitHandle` 独占。
        //   面板再画一条（`x+w-1`）就与把手那条（`x+w`）成了相邻两像素，视觉 2dp；
        //   而且标题行会盖住内侧那条的上半段，看着"上半细、下半粗"。
        FlatEdges::new(false, true, false).quiet_right(),
        true,
        &Paint::fill(tk::tree_bg()),
        &Paint::fill(panel_edge_color()),
    );

    // 命中表：★ m371 统一走 `file_list::matches`——与 canvas 侧的点击 / ↑↓ / 高亮
    // 完全同源。原先这里手写了一套 filter（Parent 不恒命中），正是 m370 行号错位
    // 那类"同一判断两处实现"的隐患；加了灰行后更不能留两份。
    let hits: Vec<&FileEntry> = entries
        .iter()
        .filter(|e| crate::core::file_list::matches(e, query))
        .collect();
    // m379：底部**恒留一行**当状态栏（与树的注脚区同一块 `notice_rect`）。旧写法
    //   容量不预留底部、有过滤词时却把文字画在底部，会压住最后一行；根数还少算一屏。
    //   现在容量 / 滚动条 / 命中三处都按 `notice=true` 走，行区与状态栏互不重叠。
    let cap = capacity(panel.h, STATUS_H);
    // 「对象数」不含「返回上层」那行 —— 用户要的是这一层有多少项，不是含导航行。
    let objects = hits.iter().filter(|e| e.kind != FileKind::Parent).count();
    if hits.is_empty() {
        paint_file_status(canvas, panel, 0, query);
        return;
    }
    let max_first = max_first(hits.len(), cap);
    let first = first.min(max_first);

    let ts = TextStyle::new(super::tokens::SIZE_BODY);
    let text = tk::overlay_text();
    for (i, entry) in hits.iter().enumerate().skip(first).take(cap) {
        let r = row_rect(panel, i - first);
        if cur == Some(i) {
            canvas.fill_round_rect(
                r.x as f32,
                r.y as f32,
                r.w as f32,
                r.h as f32,
                4.0,
                &Paint::fill(tk::tree_cur()),
            );
            canvas.fill_round_rect(
                panel.x as f32 + 3.0,
                r.y as f32 + 3.0,
                3.0,
                (ROW_H - 6) as f32,
                1.5,
                &Paint::fill(text),
            );
        } else if hover == Some(i) {
            canvas.fill_round_rect(
                r.x as f32,
                r.y as f32,
                r.w as f32,
                r.h as f32,
                4.0,
                &Paint::fill(tk::slot_hover()),
            );
        }
        let ix = r.x as f32;
        let iy = r.y as f32 + (ROW_H as f32 - ICON) / 2.0;
        let c = if entry.kind == FileKind::Parent || entry.kind == FileKind::Other {
            // 不可解码的文件与"返回上层"同用次要色——整行置灰，与可选行一眼可分。
            tk::overlay_text_muted()
        } else {
            // m380：正文改用**常规文字色**（与右侧信息面板 `colors.text` 同值 208 灰白）。
            //   旧版用 `overlay_text_active()`（深色档是亮绿 126,201,126）——文件名满屏
            //   泛绿，和右栏的灰白是"两套色"。用户真机："都是面板，别搞这么不同"。
            tk::overlay_text()
        };
        icon_file(canvas, entry.kind, ix, iy, c);
        let tx = ix + ICON + ICON_GAP as f32;
        let avail = (r.right() - PAD) as f32 - tx;
        if avail <= 4.0 {
            continue;
        }
        let label = clip(&entry.label, avail, super::tokens::SIZE_BODY);
        canvas.draw_text(
            &label,
            Rect::new(tx as i32, r.y, avail.max(1.0) as i32, ROW_H),
            text,
            Align::Start,
            &ts,
        );
    }
    if let Some((track, thumb)) = scroll_bar(panel, first, cap, hits.len(), STATUS_H) {
        paint_scroll(canvas, track, thumb);
    }
    // m379：底部状态栏固定显示对象数；有筛选词时追加，用户既知道总数也seeing自己筛了什么。
    paint_file_status(canvas, panel, objects, query);
}

/// m379：文件面板底部状态栏（画在 `notice_rect`，与树的「还有层没列出」同一块注脚区）。
///
/// 文案：无筛选「共 N 项」；有筛选「N 项匹配 · 筛「词」」。`objects` 不含「返回上层」。
fn paint_file_status(canvas: &mut dyn Canvas, panel: Rect, objects: usize, query: &str) {
    let r = bottom_rect(panel, STATUS_H);
    if r.w <= 0 {
        return;
    }
    // ★ m383：给状态栏铺**与标题行同一档底色**（`tk::pill_bg()`，也是 `PanelColors::header`
    //   的来源）。之前只有一行灰字压在面板底色上，列表滚到底时与最后一项糊在一起，
    //   用户实报"看不出来"——它得是一块看得见的条，而不是飘在列表尾巴上的注释。
    canvas.fill_rect(
        r.x as f32,
        r.y as f32,
        r.w as f32,
        r.h as f32,
        &Paint::fill(tk::pill_bg()),
    );
    let ts = TextStyle::new(super::tokens::SIZE_BODY);
    let label = if query.trim().is_empty() {
        format!("共 {objects} 项")
    } else {
        format!("{objects} 项匹配 · 筛「{}」", query.trim())
    };
    // 左内边距 10：与标题行 `padding_xy(10, 0)` 同一条基线，两栏文字左边齐。
    let text = Rect::new(r.x + 10, r.y, (r.w - 10).max(1), r.h);
    canvas.draw_text(
        &clip(&label, text.w as f32, super::tokens::SIZE_BODY),
        text,
        tk::overlay_text_muted(),
        Align::Start,
        &ts,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(segs: &[&str], dir: bool) -> TreeNode {
        TreeNode {
            segs: segs.iter().map(|s| s.to_string()).collect(),
            label: segs.last().unwrap_or(&"pkg").to_string(),
            dir,
            depth: segs.len(),
            images: 1,
        }
    }

    #[test]
    fn width_shrinks_before_it_disappears() {
        // m373：默认 0.26 占比。宽窗口按绝对上限 TREE_MAX 收口。
        assert_eq!(width_for(1400.0, 0.26), TREE_MAX);
        // 常规 800：26% = 208（不再写死 184），仍在 96..320 内。
        assert_eq!(width_for(800.0, 0.26), 208.0);
        // 收窄：按 26% 走（500 × 0.26 = 130），不低于绝对下限。
        assert_eq!(width_for(500.0, 0.26), 130.0);
        assert_eq!(width_for(440.0, 0.26), (440.0_f32 * 0.26_f32).round());
        // 极窄：画面至少留 SIDE_VIEW_PX_MIN，树缩下去但不消失。
        assert!(width_for(200.0, 0.26) <= 100.0);
        assert!(width_for(120.0, 0.26) < 120.0);
    }

    #[test]
    fn width_follows_user_share_with_caps() {
        use crate::core::config::{SIDE_PANEL_PX_MIN, SIDE_VIEW_PX_MIN as VIEW_MIN};
        // 用户把比例拖到 30% 上限：1000 宽 → 300px。
        assert_eq!(width_for(1000.0, 0.30), 300.0);
        // 越界比例被夹：0.90 仍不超过 30% × 1000。
        assert_eq!(width_for(1000.0, 0.90), 300.0);
        // 极小比例被绝对下限兜住（96px），不会算出十几像素。
        assert_eq!(width_for(1000.0, 0.001), SIDE_PANEL_PX_MIN as f32);
        // 画面优先：600 宽、30% = 180，但画面至少留 VIEW_MIN → 树 ≤ 600−VIEW_MIN。
        assert!(width_for(600.0, 0.30) <= (600.0 - VIEW_MIN as f32));
    }

    #[test]
    fn rows_and_hits_are_the_same_geometry() {
        let content = Rect::new(0, 0, 800, 600);
        let p = panel(content, TREE_W);
        let nodes: Vec<TreeNode> = (0..10).map(|i| node(&[&format!("n{i}")], true)).collect();
        let cap = capacity(p.h, 0);
        assert_eq!(cap, ((600 - 16) / 26) as usize);
        // 每一行的正中都该命中它自己（行数比节点多时，多出来的行无主）。
        for i in 0..cap.min(nodes.len()) {
            let r = row_rect(p, i);
            let mid = ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32);
            assert_eq!(hit(p, nodes.len(), 0, mid, 0), Some(i));
        }
        // 滚起来之后，同一位置对应下一批节点。
        let r = row_rect(p, 0);
        let mid = ((r.x + 2) as f32, (r.y + 2) as f32);
        assert_eq!(hit(p, nodes.len(), 3, mid, 0), Some(3));
    }

    #[test]
    fn hit_rejects_outside_and_tail_padding() {
        let p = panel(Rect::new(0, 0, 800, 600), TREE_W);
        let nodes = [node(&["a"], true)];
        // 面板右边外。
        assert_eq!(hit(p, nodes.len(), 0, (TREE_W + 5.0, 20.0), 0), None);
        // 顶部留白。
        assert_eq!(hit(p, nodes.len(), 0, (10.0, 2.0), 0), None);
        // 最后一行之后的空白。
        assert_eq!(hit(p, nodes.len(), 0, (10.0, 500.0), 0), None);
        // 下标越过节点数。
        assert_eq!(hit(p, nodes.len(), 5, (10.0, 20.0), 0), None);
    }

    #[test]
    fn max_first_never_underflows() {
        assert_eq!(max_first(3, 30), 0);
        assert_eq!(max_first(40, 30), 10);
        // 容量为 0 时按 1 算，避免除零式下溢。
        assert_eq!(max_first(3, 0), 2);
    }

    #[test]
    fn clip_keeps_short_names_and_trims_long_ones() {
        assert_eq!(clip("abc", 200.0, 12.0), "abc");
        let long = "一个非常非常非常长的压缩包名字.zip";
        let got = clip(long, 90.0, 12.0);
        assert!(got.ends_with('…'));
        assert!(got.chars().count() < long.chars().count());
        // 一点空间都没有时给空串，调用方据此跳过绘制。
        assert_eq!(clip("abc", 2.0, 12.0), "");
    }

    /// m302 两条判据：树必须用自己的第三档底色、右缘相接处直角。颜色令牌与裁剪
    /// 路径没有运行时可读的把手 ⇒ 用源码钉子守接线（同 `canvas::production_src`）。
    #[test]
    fn tree_panel_has_its_own_background_and_a_flat_right_edge() {
        let all = include_str!("tree.rs");
        let prod = &all[..all.find("\n#[cfg(test)]").unwrap_or(all.len())];
        assert!(prod.contains("fill_panel_open("), "树背板没走相接边直角");
        assert!(
            prod.contains("FlatEdges::new(false, true, false).quiet_right()"),
            "贴左的树该让右缘平直，且那条线交给分隔条独占（不许自己再描一条）"
        );
        assert!(
            prod.contains("&Paint::fill(tk::tree_bg())"),
            "树背板必须用自己的那一档"
        );
        // m311：浅色端填充色分不到 5 个 ΔE，右缘那条 1dp 线是唯一的硬边界。
        // m374：这条线改走 panel_edge_color()（与右栏 SplitHandle 同源），
        // 不再用 tk::panel_edge()——后者深色 α=0，正是"右栏有白线左栏没有"的根因。
        assert!(
            prod.contains("&Paint::fill(panel_edge_color())"),
            "树背板没画相接边那条分隔线：浅色下它和缩略图条只差 4 个 ΔE，会糊在一起"
        );
        // 负向臂：退回看图区或缩略图条的底色，都会让两块地糊成一整片。
        assert!(
            !prod.contains("tk::empty_bg()") && !prod.contains("tk::panel_bg()"),
            "树不许复用看图区或缩略图条底色"
        );
    }
    /// m306：提示必须让出整整一行，且这一行不许被点中。
    #[test]
    fn truncation_notice_takes_one_row_and_is_not_clickable() {
        let p = panel(Rect::new(0, 0, 800, 600), TREE_W);
        let plain = capacity(p.h, 0);
        assert_eq!(capacity(p.h, NOTICE_H), plain - 1, "提示正好占一行");
        let r = notice_rect(p);
        let last = row_rect(p, plain - 2);
        assert!(r.y >= last.y + last.h, "提示不许压住最后一个节点");
        let mid = ((r.x + r.w / 2) as f32, (r.y + r.h / 2) as f32);
        assert_eq!(
            hit(p, 100, 0, mid, NOTICE_H),
            None,
            "点提示行不许选中任何层"
        );
        // 负向臂：同一位置、没提示时必须命中一个节点——否则上面那个 None
        // 可能只是「点在了留白上」，这条就测不到提示。
        assert!(hit(p, 100, 0, mid, 0).is_some());
    }

    /// m306 负向臂：普通包（notice=false）的容量与命中一个字都不许变。
    #[test]
    fn notice_off_keeps_the_original_geometry() {
        let p = panel(Rect::new(0, 0, 800, 600), TREE_W);
        assert_eq!(capacity(p.h, 0), ((600 - 16) / 26) as usize);
        let r = row_rect(p, 0);
        let mid = ((r.x + 2) as f32, (r.y + 2) as f32);
        assert_eq!(hit(p, 10, 0, mid, 0), Some(0));
        assert_eq!(NOTICE_TEXT, "还有层没列出");
    }

    /// 源码钉子：提示的绘制必须走 `paint` 里那一个分支，不许挂到别处每帧画。
    #[test]
    fn notice_is_drawn_from_the_same_paint_path() {
        let all = include_str!("tree.rs");
        let prod = &all[..all.find("\n#[cfg(test)]").unwrap_or(all.len())];
        assert!(prod.contains("if bottom > 0 {"), "paint 里没有提示分支");
        assert!(
            prod.contains("paint_notice(canvas, panel, bottom)"),
            "提示没走同一份几何"
        );
    }
    /// m307：一屏放得下就没有条；放不下才有，且滑块到末屏必须贴齐轨道底。
    #[test]
    fn scroll_bar_appears_only_when_the_tree_cannot_fit() {
        let p = panel(Rect::new(0, 0, 800, 600), TREE_W);
        let cap = capacity(p.h, 0);
        assert!(scroll_bar(p, 0, cap, cap, 0).is_none(), "正好一屏不该有条");
        let (track, thumb) = scroll_bar(p, 0, cap, 40, 0).expect("放不下就该有条");
        // m380：条离右缘改用框架 MARGIN(3dp)，不再用行留白 PAD(8dp)，与其它面板一致。
        assert_eq!(
            track.x + track.w,
            p.x + p.w - windui::core::scrollbar::MARGIN as i32,
            "条贴右缘内侧，不压相接边"
        );
        assert!(thumb.h >= 24, "滑块不许细到抓不住");
        // 末屏贴齐：差 1 像素都是「滚到底却还差一点」那种一眼能看出来的错。
        let last = max_first(40, cap);
        let (t2, th2) = scroll_bar(p, last, cap, 40, 0).unwrap();
        assert_eq!(th2.y + th2.h, t2.y + t2.h, "末屏滑块没贴到底");
        assert!(th2.y > thumb.y, "滚到底滑块该往下走");
    }

    /// m307：轨道只走节点区，**不许压住**「还有层没列出」那一行。
    #[test]
    fn scroll_bar_never_covers_the_notice_row() {
        let p = panel(Rect::new(0, 0, 800, 600), TREE_W);
        let cap = capacity(p.h, NOTICE_H);
        let (track, _) = scroll_bar(p, 0, cap, 60, NOTICE_H).expect("放不下就该有条");
        let n = notice_rect(p);
        assert!(
            track.y + track.h <= n.y,
            "轨道伸进了提示行：轨底 {} vs 提示顶 {}",
            track.y + track.h,
            n.y
        );
    }

    /// m307：热区比视觉条厚且居中铺开；条外一指就不算命中。
    #[test]
    fn scroll_at_uses_a_thicker_hot_zone() {
        let p = panel(Rect::new(0, 0, 800, 600), TREE_W);
        let cap = capacity(p.h, 0);
        let (track, _) = scroll_bar(p, 0, cap, 40, 0).unwrap();
        let mid_y = track.y as f32 + 30.0;
        assert!(scroll_at(p, 0, cap, 40, 0, (track.x as f32 + 3.0, mid_y)).is_some());
        // 视觉条左右各多出 5dp（16 vs 6）⇒ 条外 3dp 仍算命中。
        assert!(scroll_at(p, 0, cap, 40, 0, (track.x as f32 - 3.0, mid_y)).is_some());
        // 再远就不算。
        assert!(scroll_at(p, 0, cap, 40, 0, (track.x as f32 - 12.0, mid_y)).is_none());
        // 负向臂：一屏放得下时既没有条也没有热区。
        assert!(scroll_at(p, 0, cap, cap, 0, (track.x as f32 + 3.0, mid_y)).is_none());
    }

    /// m309：当前层要「不透明底 + 左缘竖条」两个信号。
    ///
    /// 颜色令牌与绘制路径没有运行时可读的把手 ⇒ 用源码钉子守接线（同 `canvas`）。
    /// ★ 钉的是**不许退回 `slot_cur`**：那是给缩略图格压图用的 6% 叠加，压在实心
    ///   树底上只差 14 级灰，用户看不到自己在哪一层。
    #[test]
    fn current_layer_row_uses_a_solid_fill_and_a_side_bar() {
        let all = include_str!("tree.rs");
        let prod = &all[..all.find("\n#[cfg(test)]").unwrap_or(all.len())];
        assert!(prod.contains("tk::tree_cur()"), "当前层没用专用底令牌");
        // 竖条贴面板内缘：`panel.x + 3.0` 出现即证明画了一条与缩进无关的标记线。
        assert!(
            prod.contains("panel.x as f32 + 3.0"),
            "当前层少了左缘竖条：只剩底色时与 hover 分不开"
        );
        assert!(
            !prod.contains("Paint::fill(tk::slot_cur())"),
            "当前层又退回缩略图格的 6% 叠加了——压在实心树底上等于没标"
        );
    }

    #[test]
    fn edge_color_matches_split_handle() {
        // m374：左栏接触边必须与右栏 SplitHandle 同一色（否则"一边有白线一边没有"）。
        let th = windui::theme::current();
        assert_eq!(panel_edge_color(), th.split.handle(&th.palette));
    }
}
