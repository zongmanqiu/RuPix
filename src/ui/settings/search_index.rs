//! 设置全局搜索的**索引注册表**（m363 / E14）。
//!
//! 静态行一处集中登记（label → 页 / 卡 / 行号），动态行（解码器 / 插件 / 动作名）
//! 由各页构建时经 `register_dynamic` 追加。纯逻辑在 `core::settings_search`，
//! 这里只负责"有哪些行"这一份事实，不碰窗口、不碰配置写入。
//!
//! # 为什么不逐行改控件
//!
//! 12 张卡几百处控件，逐行塞锚点既易漏又易漂移。改为集中一张表：
//! - 新增设置行忘了登记 ⇒ `STATIC_REQUIRED` 的单测当场红（"标签齐全"验收落点）；
//! - 行号只是**排序锚点**（卡片内第几行），不是像素位置，跳转时按它定位到该卡对应行附近。
//!
//! # 动态行
//!
//! 进程级 `OnceLock<Mutex<Vec<Entry>>>`：解码器/插件清单随环境变化，各页构建时登记；
//! 搜索时取快照。不落盘、不写配置——只读契约。

use std::sync::{Mutex, OnceLock};

use crate::core::settings_search::{validate_static, Entry, Source};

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
);

fn s(label: &str, page: usize, card: &'static str, row: usize) -> Entry {
    Entry {
        label: label.to_string(),
        page,
        card,
        row: Some(row),
        source: Source::Static,
    }
}

/// 静态行全表（从各页现有 label 逐条抄，不臆造；行号 = 卡片内次序）。
pub fn static_entries() -> Vec<Entry> {
    vec![
        // 选项 ▸ 界面（Card::OptionsAppearance）
        s("缩略图条", TAB_OPTIONS, "options.appearance", 0),
        s("主题色", TAB_OPTIONS, "options.appearance", 1),
        s("窗口不透明度", TAB_OPTIONS, "options.appearance", 2),
        // 选项 ▸ 窗口（Card::OptionsWindow）
        s("启动窗口", TAB_OPTIONS, "options.window", 0),
        s("窗口尺寸 (宽, 高)", TAB_OPTIONS, "options.window", 1),
        s("无边框", TAB_OPTIONS, "options.window", 2),
        s("窗口置顶", TAB_OPTIONS, "options.window", 3),
        s("最小化到托盘", TAB_OPTIONS, "options.window", 4),
        s("允许多开", TAB_OPTIONS, "options.window", 5),
        s("空格看图", TAB_OPTIONS, "options.window", 6),
        s("长按空格松手收起", TAB_OPTIONS, "options.window", 7),
        // 选项 ▸ 看图（Card::OptionsBrowse）
        s("适应长图", TAB_OPTIONS, "options.browse", 0),
        s("左键拖图", TAB_OPTIONS, "options.browse", 1),
        s("图片预读", TAB_OPTIONS, "options.browse", 2),
        s("动图/文档自动播放", TAB_OPTIONS, "options.browse", 3),
        s("动图/文档播放速度", TAB_OPTIONS, "options.browse", 4),
        s("幻灯片间隔 (秒)", TAB_OPTIONS, "options.browse", 5),
        s("显示操作按钮", TAB_OPTIONS, "options.browse", 6),
        // 选项 ▸ 系统（Card::OptionsSystem）；下载源已迁至「关于 ▸ 版本更新」
        s("文件关联", TAB_OPTIONS, "options.system", 0),
        s("恢复默认设置", TAB_OPTIONS, "options.system", 1),
        s("极简模式", TAB_OPTIONS, "options.system", 1),
        s("棋盘格背景", TAB_OPTIONS, "options.system", 2),
        // 快捷键 ▸ 键盘（Card::KeysKeyboard）—— 动作名由 register_dynamic 追加
        s("空格看图（固定）", TAB_SHORTCUTS, "keys.keyboard", 0),
        // 快捷键 ▸ 鼠标（Card::KeysMouse）
        s("鼠标滚轮", TAB_SHORTCUTS, "keys.mouse", 0),
        s("Ctrl+鼠标滚轮", TAB_SHORTCUTS, "keys.mouse", 1),
        s("Alt+鼠标滚轮", TAB_SHORTCUTS, "keys.mouse", 2),
        s("Shift+鼠标滚轮", TAB_SHORTCUTS, "keys.mouse", 3),
        // 扩展 ▸ 已安装解码器 / 搜索 / 已安装插件（卡内还有各条目）
        s("已安装解码器", TAB_EXTENSIONS, "decoders.installed", 0),
        s(
            "搜索名称或后缀（解码器）",
            TAB_EXTENSIONS,
            "decoders.installed",
            1,
        ),
        s("已安装插件", TAB_EXTENSIONS, "plugins.installed", 0),
        s("运行记录 · 自检", TAB_EXTENSIONS, "plugins.audit", 0),
        // 下载 ▸ 两张新卡。
        s("订阅源", TAB_DOWNLOADS, "download.subscriptions", 1),
        s("全部可下载", TAB_DOWNLOADS, "download.catalog", 2),
        // 下载 ▸ 旧标签作为别名仍可搜，并落到新页与新卡。
        s("可下载解码器", TAB_DOWNLOADS, "download.catalog", 0),
        s(
            "下载源（解码器页）",
            TAB_DOWNLOADS,
            "download.subscriptions",
            0,
        ),
        s("可下载插件", TAB_DOWNLOADS, "download.catalog", 1),
    ]
}

/// "必须可搜"的静态标签全集。新增设置行时往这里加一条，单测会逼你把
/// `static_entries()` 同步补齐——这就是"标签齐全"不漂移的机器落点。
pub const STATIC_REQUIRED: &[&str] = &[
    "缩略图条",
    "主题色",
    "窗口不透明度",
    "启动窗口",
    "窗口尺寸 (宽, 高)",
    "无边框",
    "窗口置顶",
    "最小化到托盘",
    "允许多开",
    "空格看图",
    "长按空格松手收起",
    "适应长图",
    "左键拖图",
    "图片预读",
    "动图/文档自动播放",
    "动图/文档播放速度",
    "幻灯片间隔 (秒)",
    "显示操作按钮",
    "文件关联",
    "恢复默认设置",
    "极简模式",
    "棋盘格背景",
    "空格看图（固定）",
    "鼠标滚轮",
    "Ctrl+鼠标滚轮",
    "Alt+鼠标滚轮",
    "Shift+鼠标滚轮",
    "已安装解码器",
    "搜索名称或后缀（解码器）",
    "可下载解码器",
    "下载源（解码器页）",
    "已安装插件",
    "订阅源",
    "全部可下载",
    "可下载插件",
];

/// 动态行仓库：进程级、只读快照语义（搜索时 clone，不持有借用）。
fn dynamic() -> &'static Mutex<Vec<Entry>> {
    static D: OnceLock<Mutex<Vec<Entry>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(Vec::new()))
}

/// 登记一条动态行（解码器名 / 插件名 / 快捷键动作名）。
///
/// 重复登记同名同页同卡不重复入表（各页每次 build 都会调，去掉抖动）。
pub fn register_dynamic(label: impl Into<String>, page: usize, card: &'static str, row: usize) {
    let label = label.into();
    let mut d = dynamic().lock().unwrap_or_else(|e| e.into_inner());
    if !d
        .iter()
        .any(|e| e.label == label && e.page == page && e.card == card && e.row == Some(row))
    {
        d.push(Entry {
            label,
            page,
            card,
            row: Some(row),
            source: Source::Dynamic,
        });
    }
}

/// 启动自检：静态表是否覆盖了所有必须可搜的行。缺登记只记日志、不 panic
/// （设置页不能因为一条漏登记的设置行而打不开）；单测里另有硬断言兜底。
pub fn check_static_coverage() {
    let missing = validate_static(&static_entries(), STATIC_REQUIRED);
    if !missing.is_empty() {
        log::warn!("设置全局搜索：静态索引漏登记 {missing:?}");
    }
}

/// 当前可搜全表 = 静态 + 动态快照。
pub fn all_entries() -> Vec<Entry> {
    let mut out = static_entries();
    let d = dynamic().lock().unwrap_or_else(|e| e.into_inner());
    out.extend(d.iter().cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings_search::{search, validate_static};

    #[test]
    fn static_table_covers_every_required_row() {
        let missing = validate_static(&static_entries(), STATIC_REQUIRED);
        assert!(missing.is_empty(), "漏登记的设置行：{missing:?}");
    }

    const KNOWN_CARDS: &[&str] = &[
        "options.appearance",
        "options.window",
        "options.browse",
        "options.system",
        "keys.keyboard",
        "keys.mouse",
        "keys.plugins",
        "decoders.installed",
        "decoders.preferred",
        "plugins.installed",
        "plugins.audit",
        "download.subscriptions",
        "download.catalog",
    ];

    #[test]
    fn every_static_row_has_a_known_page_and_card() {
        for e in static_entries() {
            assert!(e.page <= TAB_ABOUT, "{} 页号越界", e.label);
            assert!(KNOWN_CARDS.contains(&e.card), "{} 卡 id 未知", e.label);
            assert!(e.row.is_some(), "{} 没行锚点", e.label);
        }
    }

    #[test]
    fn legacy_download_aliases_land_on_downloads_page() {
        let entries = static_entries();
        for alias in ["可下载解码器", "下载源（解码器页）", "可下载插件"] {
            let hits = search(&entries, alias);
            assert_eq!(hits.len(), 1, "旧标签「{alias}」应仍可搜");
            assert_eq!(
                hits[0].entry.page, TAB_DOWNLOADS,
                "旧标签「{alias}」应跳下载页"
            );
            assert!(KNOWN_CARDS.contains(&hits[0].entry.card));
        }
    }

    #[test]
    fn search_finds_a_real_setting_row() {
        let entries = static_entries();
        let hits = search(&entries, "窗口置顶");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entry.card, "options.window");
        assert_eq!(hits[0].entry.page, TAB_OPTIONS);
    }
}
