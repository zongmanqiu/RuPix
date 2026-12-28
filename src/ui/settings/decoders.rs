//! 解码器清单的纯逻辑：搜索过滤、状态行摘要与派生信号。
//!
//! 「已安装解码器 / 首选解码器」正文分别在 `decoders_tab` / `exts`；
//! 「可下载」正文已迁往「下载」页。

use super::*;
// ★ 写全 `crate::decoders::`：本文件自己就叫 `settings::decoders`，裸写会撞名
//   （见 `settings/mod.rs` 的「命名碰撞」注释）。装没装 / 该不该升级的判定都在宿主层。
use crate::decoders::{InstallState, SourceId};

/// 「可下载」卡的三件信号：搜索词、**派生**过滤视图、**派生**状态行文案。
///
/// 与 `installed_signals` 同款（视图挂在搜索词版本上，打字即时重算，无定时器、无差分）。
/// 状态行也做成派生：搜索时把「匹配 N 个」拼在摘要后面，而那正好是过滤视图的长度。
/// 两份数据拼成一句话，就不会出现"写着 4 个、列表里只有 1 行"那种说不清的偏差。
pub type RemoteSignals = (Signal<String>, Signal<Vec<RemoteEntry>>, Signal<String>);

pub fn remote_signals(all: Signal<Vec<RemoteEntry>>, state: Signal<String>) -> RemoteSignals {
    let filter = signal(String::new());
    let view = filter.map(move |q| apply_remote_filter(&all.get(), q));
    let status = filter.map(move |q| {
        let base = state.get();
        // 只有摘要（"N 个可下载…"，以数字开头）才配接"匹配 N 个"。更新中 / 下载中 /
        // 失败本身就是完整的一句话，再拼半句就成了错话。判据用"是否数字开头"
        // 而不是列举关键词——以后再加状态文案不会静默退化。
        let is_summary = base.chars().next().is_some_and(|c| c.is_ascii_digit());
        if q.trim().is_empty() || !is_summary {
            base
        } else {
            let n = apply_remote_filter(&all.get(), q).len();
            format!("{base} · 匹配 {n} 个")
        }
    });
    (filter, view, status)
}

/// 「可下载」的搜索命中判据（纯函数）：名称 / id / 版本 / 说明 / 认领的后缀。
///
/// ★ **不覆盖**大小与 ABI 号——那是给人核对用的数字，拿它当搜索键只会得到
/// "输入 4 跳出四枚"这种噪音（与「已安装」的 `decoder_matches` 同一口径）。
pub fn remote_matches(e: &RemoteEntry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    e.name.to_lowercase().contains(&q)
        || e.id.to_lowercase().contains(&q)
        || e.version.to_lowercase().contains(&q)
        || e.desc.to_lowercase().contains(&q)
        || e.formats.iter().any(|x| x.contains(&q))
}

/// 全量 → 过滤视图（[`Handles::remote_view`] 的本体）。
pub fn apply_remote_filter(all: &[RemoteEntry], query: &str) -> Vec<RemoteEntry> {
    all.iter()
        .filter(|e| remote_matches(e, query))
        .cloned()
        .collect()
}

/// 「可下载」卡状态行的那句话（纯函数，好钉：它是**同一份数据的另一种说法**）。
///
/// 只有两形（2026-10-29 用户裁定）：
/// `N 个可下载`（恒出现，`0 个可下载` 也一样——"现在没得装"本身就写在数里）、
/// `N 个可下载 · M 个可升级`（M 为 0 就不出现）。
///
/// ★ 2026-10-29 撤掉「跳过 N 项信息不全」：残缺项仍然不显示，但计数只进日志
///   （用户口径：状态行只要数字，别的都不要）。
/// ★ 单位跟「已安装」统一成**个**（那张卡写 `N 个解码器`）。曾经这里写"枚"，
///   两张卡并排一读就是两套单位。
/// ★ 曾经在可下载与可升级都为 0 时补一句「无需下载」/「暂无已发布版本」——用户口径是
///   **多余**：那行数字已经说明白了，再替读者总结一遍只是噪音。
pub fn remote_summary(
    entries: &[RemoteEntry],
    installed: &[DecoderEntry],
    src: SourceId,
) -> String {
    let (mut ready, mut upgradable) = (0usize, 0usize);
    for e in entries {
        // 只看"当前来源真能下"的那些：某一枚只在 Gitee 发了、用户此刻在 GitHub，
        // 那它就不在"可下载"的计数里（按钮也会是灰的）。
        if !e.downloadable_for(src) || !e.abi_ok() {
            continue;
        }
        match crate::decoders::install_state(e, installed) {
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

#[cfg(test)]
pub mod tests {
    use super::*;

    /// 「可下载」的搜索判据：名称 / id / 版本 / 说明 / 后缀都能搜，**大小与 ABI 不参与**。
    #[test]
    fn remote_search_matches_name_version_desc_and_exts() {
        let e = |id: &str, name: &str, ver: &str, exts: &[&str], desc: &str| RemoteEntry {
            id: id.to_string(),
            name: name.to_string(),
            version: ver.to_string(),
            abi: 5,
            size: 1234,
            released: "2026-10-26".to_string(),
            author: String::new(),
            license: String::new(),
            desc: desc.to_string(),
            formats: exts.iter().map(|s| s.to_string()).collect(),
            urls: {
                let mut m = std::collections::HashMap::new();
                m.insert("gitee".to_string(), "https://example.com/x.dll".to_string());
                m
            },
        };
        let all = vec![
            e(
                "common",
                "Common Raster Set",
                "0.1.0",
                &["jpg", "png"],
                "常见位图合集",
            ),
            e(
                "raw",
                "Camera RAW",
                "0.4.0",
                &["cr2", "nef"],
                "相机原始数据",
            ),
        ];

        assert_eq!(apply_remote_filter(&all, "").len(), 2, "空串 = 全量");
        assert_eq!(apply_remote_filter(&all, "   ").len(), 2);
        // 后缀：这是搜索框存在的主要理由（"谁能解 nef"）。
        let hit = apply_remote_filter(&all, "nef");
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].id, "raw");
        assert_eq!(apply_remote_filter(&all, "JPG").len(), 1, "大小写不敏感");
        // 名称 / id / 版本 / 说明。
        assert_eq!(apply_remote_filter(&all, "camera").len(), 1, "名称");
        assert_eq!(apply_remote_filter(&all, "common").len(), 1, "id");
        assert_eq!(apply_remote_filter(&all, "0.4.0").len(), 1, "版本");
        assert_eq!(apply_remote_filter(&all, "位图").len(), 1, "说明");
        // 大小不当搜索键（与「已安装」同一口径）。
        // ABI 同理不参与——这里不再单钉一条，因为版本号里本来就有数字（`0.4.0`），
        // 搜 "4" 必然命中它，"命中 ABI 还是命中版本"根本分不清，正好说明数字不该当判据。
        assert_eq!(apply_remote_filter(&all, "1234").len(), 0, "大小不参与");
    }

    /// 状态行：摘要 + 搜索匹配数；失败/下载中的整句话**不许被拼上"匹配 0 个"**。
    ///
    /// 这条钉的是「展示文案与列表同源」：写着 `匹配 1 个` 时列表里就得恰好一行。
    #[test]
    fn remote_status_appends_match_count_but_keeps_error_text() {
        let all: Signal<Vec<RemoteEntry>> = signal(vec![
            RemoteEntry {
                id: "common".into(),
                name: "Common".into(),
                version: "0.1.0".into(),
                abi: 5,
                size: 1,
                released: String::new(),
                author: String::new(),
                license: String::new(),
                desc: String::new(),
                formats: vec!["jpg".into()],
                urls: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("gitee".to_string(), "u".into());
                    m
                },
            },
            RemoteEntry {
                id: "raw".into(),
                name: "RAW".into(),
                version: "0.4.0".into(),
                abi: 5,
                size: 1,
                released: String::new(),
                author: String::new(),
                license: String::new(),
                desc: String::new(),
                formats: vec!["cr2".into()],
                urls: {
                    let mut m = std::collections::HashMap::new();
                    m.insert("gitee".to_string(), String::new());
                    m
                },
            },
        ]);
        let state: Signal<String> = signal("1 个可下载".to_string());
        let (filter, view, status) = remote_signals(all, state);
        assert_eq!(view.get().len(), 2);
        assert_eq!(status.get(), "1 个可下载", "不搜时原样显示摘要");

        filter.set("cr2".to_string());
        assert_eq!(view.get().len(), 1, "搜 cr2 命中 RAW 那一枚");
        assert_eq!(status.get(), "1 个可下载 · 匹配 1 个");

        // 失败文案是完整一句话：拼上"匹配 N 个"就变成了半句错话。
        state.set("更新失败".to_string());
        filter.set(filter.get()); // 同值写 bump（`Handles::set_remote_state` 的同一套做法）
        assert_eq!(status.get(), "更新失败");
    }

    /// 状态行的两本账：**可下载 / 可升级**各自独立，且与列表同源。
    ///
    /// 钉的是 2026-10-26 那条新口径：清单版本更高 = 「可升级」，它不能被算成"可下载"
    /// （本机已经有了），更不能被算成"已安装"（那一枚点一下就能变新）。
    /// 2026-10-29 起「跳过 N 项」不再上状态行（只进日志），本测同时钉住这一点。
    #[test]
    fn remote_summary_separates_installable_from_upgradable() {
        let e = |id: &str, ver: &str, url: &str, abi: u32, size: u64| RemoteEntry {
            id: id.to_string(),
            name: id.to_string(),
            version: ver.to_string(),
            abi,
            size,
            released: String::new(),
            author: String::new(),
            license: String::new(),
            desc: String::new(),
            formats: vec!["qoi".into()],
            urls: {
                let mut m = std::collections::HashMap::new();
                m.insert("gitee".to_string(), url.to_string());
                m
            },
        };
        let local = |id: &str, ver: &str, size: u64| DecoderEntry {
            id: id.to_string(),
            display_name: id.to_string(),
            description: String::new(),
            extensions: vec!["qoi".into()],
            file: format!("{id}_{ver}.dll"),
            path: std::path::PathBuf::from(format!("decoders/{id}_{ver}.dll")),
            size,
            mtime: None,
            health: crate::decoders::Health::Ok,
            enabled: true,
            has_raw: false,
            has_vector: false,
            vector_exts: Vec::new(),
            vector_region: false,
            abi: Some(5),
            metadata: Vec::new(),
        };

        // 一枚新装、一枚该升级、一枚已是最新、一枚未发布、一枚 ABI 收不了。
        let entries = vec![
            e("fresh", "0.1.0", "u", 5, 10),
            e("up", "0.2.0", "u", 5, 10),
            e("done", "0.1.0", "u", 5, 10),
            e("draft", "0.1.0", "", 5, 10),
            e("future", "0.1.0", "u", 99, 10),
        ];
        let installed = vec![
            local("up", "0.1.0", 10),
            local("done", "0.1.0", 10),
            local("future", "0.1.0", 10),
        ];
        assert_eq!(
            remote_summary(&entries, &installed, SourceId::Gitee),
            "1 个可下载 · 1 个可升级"
        );

        // 全都装好了 → 只有数字，不替读者总结（用户口径：「无需下载」这种判词是多余的）。
        let all_done = vec![e("done", "0.1.0", "u", 5, 10)];
        assert_eq!(
            remote_summary(&all_done, &[local("done", "0.1.0", 10)], SourceId::Gitee),
            "0 个可下载"
        );
        // 清单里一枚能装的都没有（全未发布）→ 同样是 0，没有第二种说法。
        let draft = vec![e("draft", "0.1.0", "", 5, 10)];
        assert_eq!(remote_summary(&draft, &[], SourceId::Gitee), "0 个可下载");
        // 清单里一枚都没有时也一样。
        assert_eq!(remote_summary(&[], &[], SourceId::Gitee), "0 个可下载");
    }
}
