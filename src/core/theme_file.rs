//! 用户配色主题文件（`<exe>/theme/*.ini`）的**纯数据解析**，离屏可测。
//!
//! 一套主题 = 一个 `.ini`。两种写法混用，由写文件的人自己决定共用粒度：
//!
//! ```text
//! accent  = #4C8BF5        ; ① 先定义命名颜色（别名）
//! title   = accent         ; ② UI 参数引用别名 —— 多项引用同一个 = 共用
//! slot    = #FFFFFF22      ; ③ 或直接写字面值 —— 这一项独立
//! ```
//!
//! 规则（刻意做小，错误可预测）：
//! - `key = value`，`#` 或 `;` 开头的行是注释；键名 trim、大小写敏感。
//! - `value` 以 `#` 开头 → 颜色字面值（`Color::from_hex_str` 在 ui 层解析，这里只留字符串）。
//! - 否则 → 别名：查**本文件前面已定义**的键（前向引用不认，天然挡掉循环）。
//! - 未定义的别名 / 非法字面值 → 该参数记 `None`，由调用方回落内置默认并记日志。
//! - 缺省的参数 → `None`，同样回落默认。用户可以只写几项，渐进定制。
//!
//! 这里**不碰 windui**（core 层禁引）：颜色一律 `[u8; 4]` 非预乘 RGBA，
//! 转 `Color` 是 ui 层的事（见 `ui::tokens::apply_theme_file`）。
//! 设计参考 `.ex/优秀项目/pecia/theme/README.txt` 的语义键 + 扫描目录思路。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 单个颜色值：非预乘 RGBA8。
pub type Rgba = [u8; 4];

/// 解析一份主题文件正文，返回"键 → RGBA"的表。
///
/// 只认 ASCII 数字/字母/`#`/`-`/`_`，非法字节的行直接跳过（不 panic）。
/// 字面值支持 `#RGB` / `#RRGGBB` / `#RRGGBBAA`（与 windui 的 `from_hex_str` 同口径）。
pub fn parse(text: &str) -> HashMap<String, Rgba> {
    // 先按出现顺序收集 (key, raw value)。别名只认前面已定义的键，所以顺序即依赖顺序。
    let mut out: HashMap<String, Rgba> = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        // 行尾注释：`key = value ; 说明` 或 `key = value # 说明`（# 已在值里，故只认 ; 与 " #"）。
        let k = k.trim();
        let v = v.split_once(';').map(|(a, _)| a).unwrap_or(v).trim();
        let v = v.split_once(" #").map(|(a, _)| a).unwrap_or(v).trim();
        if k.is_empty() || v.is_empty() || !is_ascii_key(k) {
            continue;
        }
        let resolved = if v.starts_with('#') {
            parse_hex(v)
        } else {
            // 别名：查已定义的表。前向引用 / 未定义 → None。
            out.get(v).copied()
        };
        // m406（轮 3 C4）：无效值必须留痕——曾全程静默回落默认，"主题改了不生效"
        // 无从排查（本文件头注释承诺"记日志"，实现却从未兑现）。
        if resolved.is_none() {
            log::warn!(
                "[theme] 参数 `{k}` 的值 `{v}` 不是合法颜色字面值，或引用了未定义/前向的别名——已回落内置默认"
            );
        }
        if let Some(rgba) = resolved {
            out.insert(k.to_string(), rgba);
        }
    }
    out
}

/// 键名只允许 ASCII 字母数字与 `_` `-`（挡住奇怪字符，也让错误信息可读）。
fn is_ascii_key(k: &str) -> bool {
    !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// 解析 `#RGB` / `#RRGGBB` / `#RRGGBBAA`，失败 None。与 windui `Color::from_hex_str` 同口径。
fn parse_hex(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    if !h.is_ascii() {
        return None;
    }
    let pair = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => {
            let d = |c: char| c.to_digit(16).map(|v| (v * 17) as u8);
            let mut it = h.chars();
            Some([d(it.next()?)?, d(it.next()?)?, d(it.next()?)?, 255])
        }
        6 => Some([pair(0)?, pair(2)?, pair(4)?, 255]),
        8 => Some([pair(0)?, pair(2)?, pair(4)?, pair(6)?]),
        _ => None,
    }
}

/// 读 `base = dark|light`（决定深浅图标/文字那组 `visible_when`）。
/// 缺省或非法 → `None`（调用方按主题名兜底）。
pub fn parse_base(text: &str) -> Option<bool> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != "base" {
            continue;
        }
        // 与 parse() 同一套行尾注释口径：';' 与 ' #'（D7 的姊妹遗漏——README
        // 明写两种尾注都支持，但这里旧写法只剥 ';'，用户按文档写 `base = light # 浅色`
        // 就拿不到浅色档，框架控件（滚动条/分隔条/复选框）翻错档）。
        let v = v.split_once(';').map(|(a, _)| a).unwrap_or(v).trim();
        let v = v.split_once(" #").map(|(a, _)| a).unwrap_or(v).trim();
        return match v {
            "light" => Some(true),
            "dark" => Some(false),
            _ => None,
        };
    }
    None
}

/// 扫描目录下的所有 `.ini`，返回按文件名排序的 `(stem, path)`。
/// 目录不存在 / 读不到 → 空表（不报错：第一启动可能还没建 theme 目录）。
pub fn discover(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("ini") {
            continue;
        }
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            out.push((stem.to_string(), p));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_and_literal_and_forward_ref() {
        let t = parse(
            "accent = #4C8BF5\n\
             title = accent\n\
             direct = #FFFFFF22\n\
             short = #abc\n\
             later = undefined_alias\n\
             forward = later_defined\n\
             later_defined = #010203\n",
        );
        assert_eq!(t.get("accent"), Some(&[76, 139, 245, 255]));
        assert_eq!(
            t.get("title"),
            Some(&[76, 139, 245, 255]),
            "别名应解析成同色"
        );
        assert_eq!(t.get("direct"), Some(&[255, 255, 255, 34]));
        assert_eq!(t.get("short"), Some(&[170, 187, 204, 255]));
        assert!(!t.contains_key("later"), "未定义别名不该进表");
        assert!(!t.contains_key("forward"), "前向引用不该进表");
    }

    #[test]
    fn cycle_is_impossible_under_define_before_use() {
        let t = parse("a = b\nb = a\n");
        assert!(t.is_empty(), "循环引用在第一条就解析不出来");
    }

    #[test]
    fn comments_and_tail_notes_ignored() {
        let t = parse(
            "; 全行注释\n\
             # 也是注释\n\
             a = #010203 ; 行尾说明\n\
             b = a # 尾注\n\
             bad key = #ffffff\n\
             no_equals_line\n",
        );
        assert_eq!(t.get("a"), Some(&[1, 2, 3, 255]));
        assert_eq!(t.get("b"), Some(&[1, 2, 3, 255]));
        assert!(!t.contains_key("bad key"), "带空格的键名不合法");
    }

    /// 随包两份内置主题必须解析出完整的 30 个 UI 参数，且值都合法。
    /// 这是防"改了 tokens 字段名却忘了改 ini"的钉子：少一项或写错别名都会红。
    #[test]
    fn shipped_themes_cover_all_ui_params() {
        const PARAMS: &[&str] = &[
            "empty_bg",
            "checker_a",
            "checker_b",
            "tree_bg",
            "tree_cur",
            "hint_text",
            "hint_invite",
            "error_text",
            "pill_bg",
            "pill_sep",
            "btn_hover",
            "btn_press",
            "arrow_hover",
            "arrow_press",
            "panel_bg",
            "panel_edge",
            "slot_bg",
            "slot_hover",
            "slot_cur",
            "shadow",
            "text",
            "text_muted",
            "text_active",
            "stroke_dark",
            "stroke_light",
            "nav_fill",
            "sliding_bg",
            "btn_danger_hover",
            "badge_text",
            "badge_halo",
        ];
        for (name, src) in [
            ("dark", include_str!("../../theme/dark.ini")),
            ("light", include_str!("../../theme/light.ini")),
        ] {
            let got = parse(src);
            for p in PARAMS {
                assert!(got.contains_key(*p), "{name}.ini 缺参数 {p}");
            }
        }
        assert_eq!(
            parse_base(include_str!("../../theme/light.ini")),
            Some(true)
        );
    }

    /// m410：parse_base 的行尾注释口径必须与 parse() 一致（D7 姊妹 bug）。
    /// README 明写「; 说明」和「 # 说明」两种尾注都支持；旧实现只剥 ';'，
    /// 用户按文档写 `base = light # 浅色` 时拿到 `light # 浅色` ⇒ None ⇒ 深浅档翻错。
    #[test]
    fn parse_base_accepts_both_tail_note_styles() {
        assert_eq!(parse_base("base = light"), Some(true));
        assert_eq!(parse_base("base = dark"), Some(false));
        // ';' 尾注（旧实现已支持，防回归）
        assert_eq!(
            parse_base("base = light ; 浅色档（示例）"),
            Some(true),
            "';' 尾注必须照旧生效"
        );
        // ' #' 尾注（m410 修的缺口：README 教的写法）
        assert_eq!(
            parse_base("base = light # 用浅色"),
            Some(true),
            "' #' 尾注必须与 parse() 同口径，否则按文档写的主题深浅档翻错"
        );
        assert_eq!(
            parse_base("base = dark # 深色"),
            Some(false),
            "' #' 尾注对 dark 同样生效"
        );
        // 紧贴的 '#' 是颜色字面量起始，不是注释——不许误剥（与 parse() 一致）。
        assert_eq!(
            parse_base("base = light#note"),
            None,
            "紧贴无空格的 '#' 不是注释分隔符，整值非法 ⇒ None"
        );
        // 缺省 / 非法值照旧 None（回落按文件名判定）
        assert_eq!(parse_base("text = #ffffff"), None);
        assert_eq!(parse_base(""), None);
    }

    #[test]
    fn discover_sorts_and_only_ini() {
        let root = std::env::temp_dir().join(format!("rupix-theme-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mint.ini"), "").unwrap();
        std::fs::write(root.join("dark.ini"), "").unwrap();
        std::fs::write(root.join("readme.txt"), "").unwrap();
        std::fs::create_dir_all(root.join("sub.ini")).unwrap(); // 目录不是文件
        let got = discover(&root);
        let stems: Vec<_> = got.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(stems, ["dark", "mint"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
