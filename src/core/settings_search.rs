//! 设置全局搜索的**纯逻辑**（m363 / E14）：索引条目、匹配排序、跳转解析。
//!
//! 参考 `crate::core::hotkey` 的分层：binding 的数据模型与匹配放 core，UI 在边界处翻译。
//! 这里同样不碰 windui / windows / 配置写入——整条链只读，搜索结果落点只是 UI 展示态。
//! 因此本模块单测无头可跑（分层门禁要求 core 禁引 windui）。
//!
//! # 三件事
//!
//! 1. `Entry`：一条可搜的设置行。`source` 区分静态清单行与动态登记行，
//!    静态行由 `ui::settings::search_index` 一处定义，动态行（解码器 / 插件 /
//!    快捷键动作名）由各页构建时登记。
//! 2. `search`：包含匹配、不区分大小写；结果按「前缀 > 包含」、再按登记顺序稳定排序。
//! 3. `validate_static`：断言静态表覆盖了所有必须可搜的行——这是"标签齐全"验收的落点；
//!    新增设置行忘了登记时，单测当场红，而不是等用户搜不到才发现。

/// 设置页的页序号（对齐 `ui::settings` 的 `TAB_*` 常量，数值在 UI 层翻译，不在此重复定义）。
pub type Page = usize;

/// 一条可搜的设置行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// 用户看到的行标签（搜索键）。
    pub label: String,
    /// 所在页序号。
    pub page: Page,
    /// 所在卡片的稳定 id（`Card::id()`），跳转时据此展开。
    pub card: &'static str,
    /// 卡片内行序号（从 0 起），用于行级滚动锚点；无锚点时为 `None`。
    pub row: Option<usize>,
    /// 来源：静态清单 / 动态登记。
    pub source: Source,
}

/// 索引条目来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// 静态清单里的一行（编译期可枚举，纳入齐全性校验）。
    Static,
    /// 运行时登记的一行（解码器 / 插件 / 动作名，数量随环境变化）。
    Dynamic,
}

/// 一条搜索命中：条目 + 命中方式（用于排序与展示）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit<'a> {
    pub entry: &'a Entry,
    /// `true` = 标签以查询串开头（前缀命中），排在包含命中之前。
    pub prefix: bool,
}

/// 不区分大小写的包含匹配（ASCII + Unicode 统一走 `to_lowercase`）。
fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn starts_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().starts_with(&needle.to_lowercase())
}

/// 在索引表里搜索。空查询返回空（浮层刚打开不列全表）。
///
/// 排序：先前缀命中、再包含命中；同级保持登记顺序（稳定排序），
/// 这样"窗口"不会因后加入的条目而跳到"窗口不透明度"后面去。
pub fn search<'a>(entries: &'a [Entry], query: &str) -> Vec<Hit<'a>> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Hit<'a>> = entries
        .iter()
        .filter(|e| contains_ci(&e.label, q))
        .map(|e| Hit {
            entry: e,
            prefix: starts_ci(&e.label, q),
        })
        .collect();
    out.sort_by_key(|h| !h.prefix); // false(前缀) 排在 true(包含) 前
    out
}

/// 无结果时浮层给的那句话（唯一真源，UI 与单测共用）。
pub const EMPTY_HINT: &str = "没有匹配的选项";

/// 校验静态表齐全：每个"必须可搜"的标签都得在表里且标注为 Static。
///
/// `required` 由 UI 层从各页现有 label 逐条抄来（不是本模块臆造）。
/// 返回缺失的标签列表；空 = 齐全。重复标签不报错（同名行允许出现在不同页）。
pub fn validate_static(entries: &[Entry], required: &[&str]) -> Vec<String> {
    required
        .iter()
        .filter(|label| {
            !entries
                .iter()
                .any(|e| e.source == Source::Static && e.label == **label)
        })
        .map(|s| (*s).to_string())
        .collect()
}

/// 解析跳转落点：命中项 → (页, 卡 id, 行锚点)。
///
/// 拆成纯函数是为了让"跳转映射"可单测，同时 UI 层只做信号赋值，
/// 不在这里碰 `Config` / `Handles`——只读契约的边界就画在这条函数上。
pub fn jump_target(hit: &Hit<'_>) -> (Page, &'static str, Option<usize>) {
    (hit.entry.page, hit.entry.card, hit.entry.row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str, page: Page, card: &'static str, row: Option<usize>) -> Entry {
        Entry {
            label: label.to_string(),
            page,
            card,
            row,
            source: Source::Static,
        }
    }

    fn sample() -> Vec<Entry> {
        vec![
            entry("窗口不透明度", 0, "options.window", Some(3)),
            entry("窗口置顶", 0, "options.window", Some(5)),
            entry("适应长图", 0, "options.browse", Some(0)),
            entry("鼠标滚轮", 1, "keys.mouse", Some(1)),
            entry("Ctrl+鼠标滚轮", 1, "keys.mouse", Some(2)),
            entry("Alt+鼠标滚轮", 1, "keys.mouse", Some(3)),
        ]
    }

    #[test]
    fn search_is_case_insensitive_and_prefix_first() {
        let es = sample();
        let hits = search(&es, "ctrl+鼠标");
        assert_eq!(hits.len(), 1, "大小写与中文混合要命中");
        assert!(hits[0].prefix);
        assert_eq!(jump_target(&hits[0]), (1, "keys.mouse", Some(2)));

        // 前缀命中排在包含命中之前："窗口" 命中 "窗口置顶" 与 "窗口不透明度"，两者都是前缀；
        // 加一条 "新建窗口" 验证包含命中排在后面。
        let mut es2 = es;
        es2.push(entry("新建窗口", 1, "keys.keyboard", Some(9)));
        let hits = search(&es2, "窗口");
        assert_eq!(hits.len(), 3);
        assert!(hits[0].prefix && hits[1].prefix, "前两条是前缀");
        assert!(!hits[2].prefix, "包含命中排在最后");
        assert_eq!(hits[2].entry.label, "新建窗口");
    }

    #[test]
    fn empty_query_returns_nothing_and_unknown_is_empty() {
        let es = sample();
        assert!(search(&es, "").is_empty(), "刚打开不列全表");
        assert!(search(&es, "   ").is_empty());
        assert!(search(&es, "不存在的选项").is_empty());
        assert_eq!(EMPTY_HINT, "没有匹配的选项");
    }

    #[test]
    fn dynamic_rows_are_searchable() {
        let mut es = sample();
        es.push(Entry {
            label: "Gitee 解码器源".into(),
            page: 2,
            card: "decoders.download",
            row: Some(0),
            source: Source::Dynamic,
        });
        let hits = search(&es, "gitee");
        assert_eq!(hits.len(), 1, "动态登记的行必须可搜");
        assert_eq!(hits[0].entry.source, Source::Dynamic);
        assert_eq!(jump_target(&hits[0]), (2, "decoders.download", Some(0)));
    }

    #[test]
    fn validate_static_catches_a_forgotten_row() {
        let es = sample();
        let required = [
            "窗口不透明度",
            "窗口置顶",
            "适应长图",
            "鼠标滚轮",
            "Ctrl+鼠标滚轮",
        ];
        assert!(validate_static(&es, &required).is_empty(), "全登记时齐全");

        let missing = validate_static(&es, &["窗口不透明度", "动图/文档自动播放"]);
        assert_eq!(missing, vec!["动图/文档自动播放".to_string()]);

        // 动态行不能顶替静态登记：即使标签同名，缺少 Static 来源仍算漏登记。
        let mut es2 = es;
        es2.push(Entry {
            label: "动图/文档自动播放".into(),
            page: 0,
            card: "options.browse",
            row: None,
            source: Source::Dynamic,
        });
        assert_eq!(
            validate_static(&es2, &["动图/文档自动播放"]).len(),
            1,
            "动态行不算静态齐全"
        );
    }

    #[test]
    fn stable_order_within_same_rank() {
        let es = sample();
        let hits = search(&es, "鼠标");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].entry.label, "鼠标滚轮", "同级保持登记顺序");
        assert_eq!(hits[1].entry.label, "Ctrl+鼠标滚轮");
        assert_eq!(hits[2].entry.label, "Alt+鼠标滚轮");
    }
}
