//! 「扩展」页：已安装本地能力与策略、只读运行记录·自检。
//!
//! 下载入口统一迁至「下载」页；本页只回答「本机装了什么、按什么规则用、最近发生过什么」。

use super::*;

/// 「扩展」页：已安装解码器 / 首选解码器 / 已安装插件 / 运行记录·自检。
///
/// ★ 运行记录·自检是只读卡：只调用账本公开查询入口，`reload_audit` 不写盘、不联网、
/// 不改授权状态；64 KiB 有界尾部读取与 `audit_summary` 摘要仍在 `diagnostics_body`。
pub fn extensions_page(config: &Rc<RefCell<Config>>, h: &Handles) -> Element {
    let ui = h.plugin;
    Element::scroll()
        .fill()
        // 左右留白挂滚动节点自己身上：垂直滚动条画在滚动节点的 abs.right() 上。
        .padding_xy(16, PAGE_TOP_MARGIN)
        .child(
            Element::col()
                .fill()
                .spacing(GAP)
                .child(section_card(
                    "已安装解码器",
                    h.card_installed,
                    decoders_tab::installed_body(h, config.clone()),
                ))
                .child(section_card(
                    "首选解码器",
                    h.card_preferred,
                    exts::preferred_body(h),
                ))
                .child(section_card(
                    "已安装插件",
                    h.card_ext_installed,
                    extensions_tab::installed_body(config, ui),
                ))
                .child(
                    Element::col()
                        .width_match()
                        .child(
                            Element::row()
                                .child(
                                    Element::label("运行记录 · 自检")
                                        .font_size(SIZE_BODY)
                                        .fg(to_color(TEXT)),
                                )
                                .child(Element::flex_spacer())
                                .child(btn("刷新").on_click({
                                    move |ctx: &mut EventCtx| {
                                        ui.reload_audit();
                                        ctx.mark_dirty();
                                    }
                                }))
                                .cross(Align::Center)
                                .height(CARD_HEADER_H)
                                .padding_xy(16, 0)
                                .bg(to_color(CARD_HEADER_BG))
                                .corner(CARD_CORNER),
                        )
                        .child(diagnostics_body(ui).padding_edges(Insets {
                            left: 0,
                            top: GAP,
                            right: 0,
                            bottom: 0,
                        })),
                ),
        )
}
