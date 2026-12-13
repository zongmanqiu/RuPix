//! 窗口内容树：无边框窗的根元素。
//!
//! 菠萝看图式极简布局：没有常驻工具栏与状态栏——画布与右侧信息面板按 `info.ratio`
//! 分掉整窗（面板收起时画布才独占）；翻页箭头、工具栏、信息条与顶部标题区
//! **全部由画布绘制**（见 `ui::chrome`）。拖动也一样走画布：指针落在顶部标题区里
//! 按下时，画布直接调 `start_window_drag`（见 `ui::canvas`），标题文字是画出来的，
//! 不是控件。画布上的五颗窗口按钮（置顶 / 锁定 / 最小化 / 最大化 / 关闭）
//! 同样是画布命中区；面板头部只留「信息」+ 收起面板，不承接窗口键。
//!
//! 装配（App 构建、轮询、快捷键）在 `crate::runtime`——本模块只管元素树。

use std::cell::RefCell;
use std::rc::Rc;

use windui::prelude::*;

use super::canvas::PaneGeom;
use super::companion::{CompanionSource, LinkMode, Pane};
use super::files_panel::{self, FilePanel};
use super::info_panel::{self, PanelSplitHandle};
use super::tokens::{self, PanelColors};
use super::{Chrome, Hub, ImageCanvas};
use crate::core::config::Config;
use crate::core::viewer::Viewer;

/// 左栏此刻该不该占宽度：文件列表开着，或包层树有层可列（m300 的回落形态），
/// 且不是无边框形态（那时整块画面就是标题栏，常驻栏不叫无边框）。
fn left_visible(chrome: &Rc<Chrome>, config: &Rc<RefCell<Config>>) -> bool {
    !super::chrome::borderless()
        && (config.borrow().file_list || !chrome.files.state.tree_nodes.borrow().is_empty())
}

/// 左栏宽度（像素）：与 [`files_panel::panel_px`] 同一真源，布局权重与 `info.tick`
/// 的基准宽都用它，不许各算一套。
pub(crate) fn left_px(chrome: &Rc<Chrome>) -> i32 {
    if !chrome.files.visible.get() {
        return 0;
    }
    let w = chrome.info.content_w.get().max(1);
    files_panel::panel_px(w, chrome.files.share.get())
}

/// 左栏坞：标题行 + 自绘内容，与右侧信息面板**同构**（两套主题各建一份，按当前主题切）。
fn left_dock(
    viewer: &Rc<RefCell<Viewer>>,
    chrome: &Rc<Chrome>,
    config: &Rc<RefCell<Config>>,
) -> Element {
    let dark = left_one(viewer, chrome, config, PanelColors::dark())
        .visible_when(move || tokens::theme() == tokens::Theme::Dark);
    let light = left_one(viewer, chrome, config, PanelColors::light())
        .visible_when(move || tokens::theme() == tokens::Theme::Light);
    Element::stack().fill().child(dark).child(light)
}

fn left_one(
    viewer: &Rc<RefCell<Viewer>>,
    chrome: &Rc<Chrome>,
    config: &Rc<RefCell<Config>>,
    colors: PanelColors,
) -> Element {
    // 收起：落到与右键「界面 ▸ 文件列表」同一个持久化开关上——只有真变了才落配置
    // （重复点不该把防抖计时推后），与右栏收起钮的处置逐项对齐。
    let collapse = {
        let config = config.clone();
        move |ctx: &mut windui::core::EventCtx| {
            if config.borrow().file_list {
                config.borrow_mut().file_list = false;
                crate::core::config::mark_dirty();
            }
            ctx.mark_layout_dirty();
            ctx.mark_dirty();
        }
    };
    Element::col()
        .fill()
        // 左栏在左侧 ⇒ 收起方向朝右（ChevronRight），与右栏的朝左互为镜像。
        .child(info_panel::panel_header(
            "文件",
            "收起文件面板",
            '\u{E76C}',
            colors,
            collapse,
        ))
        .child(Element::leaf().weight(1.0).widget(FilePanel::new(
            viewer.clone(),
            config.clone(),
            chrome.files.state.clone(),
        )))
}

pub(crate) fn build_root(
    viewer: &Rc<RefCell<Viewer>>,
    chrome: &Rc<Chrome>,
    config: &Rc<RefCell<Config>>,
    hub: &Hub,
) -> Element {
    // 拖放要判“落在主图还是辅图”：画布每帧把两块 pane 几何写进这里，
    // 根节点的拖放回调用系统光标（拖放结束时光标就在落点）去比。
    let pane_geom = PaneGeom::new();
    let drop_geom = pane_geom.clone();
    Element::stack()
        .fill()
        // ★ m269：**根节点不铺底色**。窗口底色由 `App::bg`（宿主每帧清底）负责，
        //   两份写的是同一个 `empty_bg()`，本来冗余；而无边框形态要把那份转成全透明
        //   （windui 补丁 028），根节点再铺一层不透明底会把透明清底整个盖掉——
        //   实测症状是"图片透明区仍是一片 (15,15,15) 实心色"。画布自己的底色照旧（
        //   `ui::canvas` ①底），所以普通形态看不出任何差别。
        // 整窗接收拖放：把文件从资源管理器拖进来即打开。
        .on_drop_files({
            let v = viewer.clone();
            let config = config.clone();
            let chrome = chrome.clone();
            move |ctx, paths| {
                if let Some(p) = paths.first() {
                    let on_companion = chrome.companion.get()
                        && windui::platform::native_window_handle()
                            .and_then(crate::platform::cursor::client_pos_logical)
                            .is_some_and(|(x, y)| drop_geom.hits_companion(x as i32, y as i32));
                    if on_companion {
                        // 拖到右栏 = 当作“自选辅图”：钉住这一张，不再跟主图换。
                        chrome.companion_source.set(CompanionSource::OwnSequence);
                        *chrome.companion_picked.borrow_mut() = Some(p.clone());
                        chrome.companion_link.set(LinkMode::Pinned);
                        chrome.active_pane.set(Pane::Companion);
                    } else {
                        super::raw_dialog::open_path(&v, &config, p);
                        chrome.active_pane.set(Pane::Primary);
                    }
                    ctx.mark_dirty();
                }
            }
        })
        // 左栏文件面板 + 画布 + 右栏信息面板：两栏对称，中间各夹一枚同类型的抓手。
        //
        // 权重一律用**像素当权重**（`weight_when` 每帧求值）：三栏的权重之和恰好等于
        // 整窗内容宽，于是每栏分到的像素就等于它自己的权重——左栏宽度精确、右栏也不
        // 因为左栏开关而改档。这是"拖左栏时右栏跟着变"那种耦合的止损点。
        .child(
            Element::row()
                .fill()
                .cross(Align::Stretch)
                // ── 左栏（m382）：标题行 + 自绘文件列表，收起钮落 `config.file_list` ──
                .child(
                    Element::col()
                        .weight_when({
                            let c = chrome.clone();
                            move || left_px(&c) as f32
                        })
                        .visible_when({
                            let c = chrome.clone();
                            let cfg = config.clone();
                            move || left_visible(&c, &cfg)
                        })
                        .enabled_when({
                            let c = chrome.clone();
                            move || !c.locked.get()
                        })
                        .child(left_dock(viewer, chrome, config)),
                )
                .child(
                    Element::leaf()
                        .widget(PanelSplitHandle::left(chrome.clone(), config.clone()))
                        .width(super::info_panel::HANDLE_W)
                        .height_match()
                        // 顶部标题栏那段同样裁掉：否则会抢左栏标题行收起钮的点击。
                        .hit_pad_edges(Insets {
                            left: super::info_panel::HANDLE_HIT_PAD,
                            top: -super::chrome::STRIP_H,
                            right: super::info_panel::HANDLE_HIT_PAD,
                            bottom: 0,
                        })
                        .raised()
                        .visible_when({
                            let c = chrome.clone();
                            move || c.files.visible.get()
                        })
                        .enabled_when({
                            let c = chrome.clone();
                            move || !c.locked.get()
                        }),
                )
                .child(
                    Element::col()
                        .fill()
                        .weight_when({
                            let c = chrome.clone();
                            move || {
                                let (canvas, _) = files_panel::pane_weights(
                                    c.info.content_w.get(),
                                    c.info.ratio.get(),
                                    c.info.panel_visible(),
                                );
                                canvas
                            }
                        })
                        .widget(
                            ImageCanvas::new(
                                viewer.clone(),
                                chrome.clone(),
                                config.clone(),
                                hub.clone(),
                            )
                            .with_pane_geom(pane_geom),
                        )
                        .autofocus(),
                )
                .child(
                    Element::leaf()
                        .widget(PanelSplitHandle::new(chrome.clone()))
                        .width(super::info_panel::HANDLE_W)
                        .height_match()
                        // 视觉 1px，左右各 8px 可抓；顶部标题栏那段裁掉，
                        // 否则会抢走画布最右那颗关闭钮的点击。
                        .hit_pad_edges(Insets {
                            left: super::info_panel::HANDLE_HIT_PAD,
                            top: -super::chrome::STRIP_H,
                            right: super::info_panel::HANDLE_HIT_PAD,
                            bottom: 0,
                        })
                        .raised()
                        .visible_when({
                            let c = chrome.clone();
                            move || c.info.panel_visible()
                        })
                        .enabled_when({
                            let c = chrome.clone();
                            move || !c.locked.get()
                        }),
                )
                .child(
                    super::info_panel::build(viewer, chrome, config)
                        .weight_when({
                            let c = chrome.clone();
                            move || {
                                let (_, right) = files_panel::pane_weights(
                                    c.info.content_w.get(),
                                    c.info.ratio.get(),
                                    c.info.panel_visible(),
                                );
                                right
                            }
                        })
                        .visible_when({
                            let c = chrome.clone();
                            move || c.info.panel_visible()
                        })
                        .enabled_when({
                            let c = chrome.clone();
                            move || !c.locked.get()
                        }),
                ),
        )
}
