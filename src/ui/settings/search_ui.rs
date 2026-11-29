//! 设置全局搜索的**浮层 UI**（m363 / E14）。
//!
//! 纯逻辑在 `core::settings_search`，索引在 `super::search_index`；这里只做三件事：
//! 1. `SearchUi`：进程级信号组（打开 / 查询 / 游标 / 聚焦触发 / 高亮卡），
//!    与快捷键捕获态同款**建在窗口外**——content 闭包跑在 `SignalScope` 里，
//!    在那里首次创建的信号关窗即回收，单例里留死句柄（见 `settings_window` 的 bootstrap 注释）。
//! 2. `build_popup_content`：浮层内容（输入框 + 命中列表 + ↑↓/Enter/Esc），
//!    由 mod.rs 用 `.popup()` 挂在设置窗最外层节点上。
//! 3. `jump`：命中落点 → 切页 / 展开卡 / 滚动 / 瞬时高亮；**只写 UI 信号，不碰 Config**。

use std::cell::RefCell;

use windui::core::EventCtx;
use windui::event::{Key, KeyEvent};
use windui::prelude::*;

use crate::core::settings_search::{search, Entry, EMPTY_HINT};

use super::{search_index, Card, Handles};

thread_local! {
    /// 进程级单例：信号必须跨开窗同一只（`.single("settings")` 已开时 content 不重建）。
    /// 模式照抄 `shortcuts_ui`：首用即建、终身复用、不 panic（hygiene §八.1）。
    static SEARCH_UI: RefCell<Option<SearchUi>> = const { RefCell::new(None) };
}

/// 浮层用到的信号组（全部在窗口外建，随设置窗生命周期复用）。
#[derive(Clone, Copy)]
pub struct SearchUi {
    pub open: Signal<bool>,
    pub query: Signal<String>,
    pub cursor: Signal<usize>,
    /// 聚焦触发器：计数一变，输入框抢焦点并全选。
    pub focus_trig: Signal<u64>,
    /// 瞬时高亮的卡 id（空 = 不高亮）；不落盘。
    pub highlight: Signal<String>,
}

/// 取单例（首用即建）。
pub fn search_ui() -> SearchUi {
    SEARCH_UI.with(|cell| {
        let mut b = cell.borrow_mut();
        if b.is_none() {
            *b = Some(SearchUi {
                open: signal(false),
                query: signal(String::new()),
                cursor: signal(0),
                focus_trig: signal(0),
                highlight: signal(String::new()),
            });
        }
        match b.as_ref() {
            Some(u) => *u,
            None => SearchUi {
                open: signal(false),
                query: signal(String::new()),
                cursor: signal(0),
                focus_trig: signal(0),
                highlight: signal(String::new()),
            },
        }
    })
}

impl SearchUi {
    /// 打开：清空查询与游标，计数 +1 触发聚焦全选。
    pub fn show(&self) {
        self.query.set(String::new());
        self.cursor.set(0);
        self.open.set(true);
        self.focus_trig.update(|n| *n += 1);
    }

    pub fn close(&self) {
        self.open.set(false);
    }

    /// 命中标签表：纯派生信号，每次 query 变化自动重算（无副作用、不缓存快照）。
    fn labels(&self) -> Signal<Vec<String>> {
        self.query.map(|q| {
            let entries = search_index::all_entries();
            search(&entries, q)
                .into_iter()
                .map(|h| h.entry.label.clone())
                .collect()
        })
    }

    /// 当前游标对应的命中项（现算，与 labels() 同源同序）。
    fn entry_at(&self, idx: usize) -> Option<Entry> {
        let entries = search_index::all_entries();
        let hits = search(&entries, &self.query.get());
        hits.get(idx).map(|h| h.entry.clone())
    }
}

/// 跳转：命中 → 切页 / 展开卡 / 滚动 / 高亮。只动 UI 信号与卡片展开态，不写 Config。
pub fn jump(h: &Handles, ui: &SearchUi, entry: &Entry, ctx: &mut EventCtx) {
    let (page, card, row) = (entry.page, entry.card, entry.row);
    // 1) 切页。两页的进场刷新由各自 tick 兜底（h.enter_decoders / plugin.reload）。
    h.tab.set(page);
    // 2) 强制展开目标卡（折叠着就看不见行）。
    if let Some(c) = card_from_id(card) {
        h.card(c).set(true);
    }
    // 3) 瞬时高亮（不落盘；下一轮搜索会换）。
    ui.highlight.set(card.to_string());
    // 4) 行锚点：卡片内行序号 × 典型行高，粗定位到目标行附近。
    //    精确到像素要拿节点 id，windui 的 set_scroll 只对滚动容器生效；按估算值，
    //    不冒充逐像素定位（m363 计划 §五登记了这一档）。
    if let Some(r) = row {
        ctx.set_scroll((r as i32 * ROW_ESTIMATE).max(0));
    }
    ui.close();
    ctx.mark_dirty();
}

const ROW_ESTIMATE: i32 = 36;

fn card_from_id(id: &str) -> Option<Card> {
    Card::ALL.into_iter().find(|c| c.id() == id)
}

/// 构建浮层内容（由 mod.rs 挂到设置窗最外层节点的 popup 上）。
pub fn build_popup_content(ui: SearchUi, h: Handles) -> Element {
    let ui_in = ui;
    let h_in = h;
    let labels = ui.labels();

    let input = Element::text_input(ui.query, "搜索设置项…")
        .focus_select_all_when(ui.focus_trig)
        // Enter 提交当前游标项（on_submit 带 EventCtx，跳转在这里做）。
        .on_submit(move |ctx| {
            let idx = ui_in.cursor.get().min(labels.get().len().saturating_sub(1));
            if let Some(entry) = ui_in.entry_at(idx) {
                jump(&h_in, &ui_in, &entry, ctx);
            }
        })
        // ↑↓ 移动游标、Esc 关闭（on_nav_key 是输入框未处理导航键的出口，带 EventCtx）。
        .on_nav_key(move |ctx, ev| {
            if !ev.pressed {
                return true;
            }
            let cur = ui.cursor.get();
            let n = ui.labels().get().len();
            match ev.key {
                Key::Up => {
                    if n > 0 {
                        ui.cursor.set(if cur == 0 { n - 1 } else { cur - 1 });
                    }
                    true
                }
                Key::Down => {
                    if n > 0 {
                        ui.cursor.set((cur + 1) % n);
                    }
                    true
                }
                Key::Escape => {
                    ui.close();
                    ctx.mark_dirty();
                    true
                }
                _ => false,
            }
        });

    let ui_list = ui;
    let h_list = h;
    let results = Element::list_signal(
        labels,
        |label: &String| label.clone(),
        move |label: String| {
            let ui_click = ui_list;
            let h_click = h_list;
            let clicked = label.clone();
            Element::label(label).width_match().on_click(move |ctx| {
                // 标签可能重名，取当前命中集里第一个匹配项。
                let i = ui_click
                    .labels()
                    .get()
                    .iter()
                    .position(|l| *l == clicked)
                    .unwrap_or(0);
                if let Some(entry) = ui_click.entry_at(i) {
                    jump(&h_click, &ui_click, &entry, ctx);
                }
            })
        },
    );

    // 无结果提示：query 非空且命中表空时显示（派生信号，自动跟随）。
    let hint_query = ui.query;
    let hint_labels = ui.labels();
    let hint = hint_query.map(move |q: &String| {
        if q.trim().is_empty() || !hint_labels.get().is_empty() {
            String::new()
        } else {
            EMPTY_HINT.to_string()
        }
    });

    Element::col()
        .width(420)
        .padding(10)
        .bg_role(Role::Surface)
        .child(input)
        .child(Element::label_signal(hint))
        .child(results.max_height(320))
        .dismiss_swallows_click(true)
}

/// 窗口级 on_shortcut 用：Ctrl+K 打开浮层。返回 true = 已消费。
/// Esc / Enter 在输入框的 on_nav_key / on_submit 里处理（那里有 EventCtx）。
pub fn open_shortcut(ui: &SearchUi, ev: &KeyEvent) -> bool {
    // ★ 用户 2026-11-29 真机反馈"Ctrl+K 没反应"。根因在平台层：Win32 的字母键走
    //   `WM_KEYDOWN` → `map_vk(VK_K)` → **`Key::Other(0x4B)`**，只有 `WM_CHAR`
    //   （纯文本输入）才给 `Key::Char`。而 Ctrl+字母通常不产生 `WM_CHAR`，
    //   所以只匹配 `Key::Char('k')` 永远命中不了。
    //   两种表示都认：`Char('k')`（某些平台/输入法路径）+ `Other(0x4B)`（VK_K 本尊）。
    let is_k = matches!(ev.key, Key::Char('k') | Key::Char('K')) || ev.key == Key::Other(0x4B);
    if !ui.open.get() && ev.pressed && ev.ctrl && !ev.alt && !ev.meta && is_k {
        ui.show();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_k_opens_and_resets_state() {
        let ui = search_ui();
        ui.open.set(false);
        ui.query.set("旧词".into());
        ui.cursor.set(5);
        let ev = KeyEvent {
            key: Key::Char('k'),
            pressed: true,
            ctrl: true,
            alt: false,
            shift: false,
            meta: false,
        };
        assert!(open_shortcut(&ui, &ev), "Ctrl+K 必须被消费");
        assert!(ui.open.get(), "浮层打开");
        assert_eq!(ui.query.get(), "", "查询清空");
        assert_eq!(ui.cursor.get(), 0, "游标归零");

        // 浮层已开时再按 Ctrl+K 不重复打开（也不重置用户已输入的词）。
        ui.query.set("已输入".into());
        assert!(!open_shortcut(&ui, &ev), "开着时不再消费 Ctrl+K");
        assert_eq!(ui.query.get(), "已输入", "不重置正在输入的词");
        ui.close();
    }

    /// 用户真机反馈"Ctrl+K 没反应"的回归钉：Win32 字母键走 `Key::Other(VK_K)`，
    /// 只认 `Char('k')` 时永远打不开。
    #[test]
    fn ctrl_k_accepts_both_char_and_vk_forms() {
        let ui = search_ui();
        let vk = KeyEvent {
            key: Key::Other(0x4B), // VK_K
            pressed: true,
            ctrl: true,
            alt: false,
            shift: false,
            meta: false,
        };
        ui.close();
        assert!(
            open_shortcut(&ui, &vk),
            "VK_K 形式必须能开（真机走的就是这条）"
        );
        assert!(ui.open.get());
        ui.close();

        let ch = KeyEvent {
            key: Key::Char('k'),
            pressed: true,
            ctrl: true,
            alt: false,
            shift: false,
            meta: false,
        };
        assert!(
            open_shortcut(&ui, &ch),
            "Char 形式也要认（其它平台/输入法路径）"
        );
        ui.close();
    }

    #[test]
    fn wrong_modifiers_do_not_open() {
        let ui = search_ui();
        ui.close();
        let base = |ctrl, alt, shift, meta, pressed| KeyEvent {
            key: Key::Char('k'),
            pressed,
            ctrl,
            alt,
            shift,
            meta,
        };
        assert!(
            !open_shortcut(&ui, &base(false, false, false, false, true)),
            "裸 k 不打开"
        );
        assert!(
            !open_shortcut(&ui, &base(true, true, false, false, true)),
            "Ctrl+Alt+K 不打开"
        );
        assert!(
            !open_shortcut(&ui, &base(true, false, false, true, true)),
            "Ctrl+Win+K 不打开"
        );
        assert!(
            !open_shortcut(&ui, &base(true, false, false, false, false)),
            "keyup 不打开"
        );
        assert!(!ui.open.get());
    }

    #[test]
    fn labels_follow_query_and_entry_at_matches() {
        let ui = search_ui();
        ui.query.set("窗口置顶".into());
        let labels = ui.labels();
        assert_eq!(labels.get(), vec!["窗口置顶".to_string()]);
        let e = ui.entry_at(0).expect("命中一项");
        assert_eq!(e.card, "options.window");
        assert_eq!(e.page, 0);

        ui.query.set("绝不可能存在的设置zzzz".into());
        assert!(ui.labels().get().is_empty());
        assert!(ui.entry_at(0).is_none());
        ui.close();
    }

    #[test]
    fn popup_content_builds_without_panicking() {
        let ui = search_ui();
        ui.query.set("滚轮".into());
        // 浮层内容用 list_signal 渲染命中表；这里只断言构建不 panic、且行数与命中一致。
        let _el = build_popup_content(ui, super::tests::dummy_handles());
        assert_eq!(
            ui.labels().get().len(),
            4,
            "鼠标滚轮 + Ctrl/Alt/Shift 三行命中四行"
        );
    }

    /// 测试用的一套句柄：取值与真实配置无关，只用来把浮层内容建出来。
    /// 复用 settings 的 test_handles（同模块可见），避免再维护第二份。
    fn dummy_handles() -> Handles {
        crate::ui::settings::tests::test_handles()
    }
}
