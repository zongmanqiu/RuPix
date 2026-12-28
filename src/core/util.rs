//! 与看图逻辑无关的通用小工具。
//!
//! # 为什么这些函数必须住在 core
//!
//! 它们的消费方跨了不止一层（例如字节数格式化同时被 `core::viewer` 的状态栏和
//! 信息面板的属性卡使用）。分层是 core(0) → platform(1) → decoders(2) → ui(3)，
//! core 不能反向依赖上层，所以**唯一实现只能落在最底层**，由上层各自取用。
//!
//! 各层自己抄一份必然出现口径漂移：历史上 `fmt_bytes` 曾在 core 与 decoders 各有一份，
//! 一份 KB 取整、一份保留一位小数，且只有一份有 GB 档——同一个文件的大小在属性卡
//! 和信息条里显示成两个不同的数字。这类"看着都是对的、合起来就打架"的重复，
//! 靠 review 很难发现，只能靠"只有一份实现"来根除。

/// 人类可读的字节数（B / KB / MB / GB，1024 进位）。
///
/// 小于 1 KB 显示整数（`512 B`），其余一律一位小数（`1.5 KB` / `2.0 GB`）——
/// 展示位宽固定，状态栏不会因进位而左右跳动。
pub fn fmt_bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    if n < 1024 {
        return format!("{n} B");
    }
    let f = n as f64;
    // 先按一位小数取整再选单位：否则 1024*1024-1 会走进 KB 分支，显示成
    // 「1024.0 KB」而不是「1.0 MB」（单位边界前一个字节的进位）。
    let round1 = |v: f64| (v * 10.0).round() / 10.0;
    let kb = round1(f / K);
    let mb = round1(f / (K * K));
    let gb = round1(f / (K * K * K));
    let (v, unit) = if kb < 1024.0 {
        (kb, "KB")
    } else if mb < 1024.0 {
        (mb, "MB")
    } else {
        (gb, "GB")
    };
    format!("{v:.1} {unit}")
}

/// 扩展包大小统一按 MB 两位小数显示（下载前订阅 JSON 与已安装信息窗共用同一口径）。
pub fn fmt_mb(n: u64) -> String {
    format!("{:.2} MB", n as f64 / 1_048_576.0)
}

/// 比较两串版本号（点分段、逐段比数字）。
///
/// # 为什么要自己比，而不是比字符串
///
/// 版本号是要**排序**的东西：`"0.10.0" < "0.9.0"` 在字符串序里成立，在版本序里正好相反。
/// 文件名里的版本（`parse_dll_version`）与清单里的版本（作者手写的 `version`）来源不同、
/// 写法也可能不同（`1.0` / `1.0.0`），只有逐段数值比较才判得对。
///
/// # 规则
///
/// - 按 `.` 切段，逐段取**数字前缀**比大小，缺的段当 `0`（`1.0` == `1.0.0`）；
/// - 数字后面的尾巴按「有无」比：**没有尾巴的更大**（`1.0.0` > `1.0.0-beta`），
///   两段都有尾巴则按字符串比；
/// - 数字解析不了（超 `u64`、空段、非数字开头）当 0——版本号是给人看的短串，
///   不为它引入错误类型；比不出来的后果最多是"没认出该升级"，不会写坏文件。
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    fn parts(v: &str) -> Vec<(u64, String)> {
        v.trim()
            .trim_start_matches(['v', 'V'])
            .split('.')
            .map(|seg| {
                let n = seg.chars().take_while(char::is_ascii_digit).count();
                let num = seg[..n].parse().unwrap_or(0);
                (num, seg[n..].to_string())
            })
            .collect()
    }

    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let (na, sa) = pa.get(i).cloned().unwrap_or((0, String::new()));
        let (nb, sb) = pb.get(i).cloned().unwrap_or((0, String::new()));
        match na.cmp(&nb) {
            Ordering::Equal => {}
            other => return other,
        }
        let tail = match (sa.is_empty(), sb.is_empty()) {
            (true, true) => Ordering::Equal,
            // 发布版 > 它的预发布（`1.0.0` > `1.0.0-beta`）。
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => sa.cmp(&sb),
        };
        if tail != Ordering::Equal {
            return tail;
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_mb_uses_two_decimals_for_all_package_sizes() {
        assert_eq!(fmt_mb(2323968), "2.22 MB");
        assert_eq!(fmt_mb(207916), "0.20 MB");
        assert_eq!(fmt_mb(4096), "0.00 MB");
        assert_eq!(fmt_mb(0), "0.00 MB");
    }

    /// 单位边界的取整必须正确：状态栏与属性卡直接把它显示给用户，
    /// 而两处共用这一个实现（分层的硬约束，见模块头）。
    #[test]
    fn fmt_bytes_rounds_at_unit_boundaries() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1023), "1023 B");
        assert_eq!(fmt_bytes(1024), "1.0 KB");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(fmt_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(
            fmt_bytes(1024 * 1024 - 1),
            "1.0 MB",
            "单位边界前一个字节要进位，不能显示成 1024.0 KB"
        );
        assert_eq!(fmt_bytes(1024 * 1024 * 1024), "1.0 GB");
        assert_eq!(fmt_bytes(2500 * 1024 * 1024), "2.4 GB");
    }

    /// GB 档必须真实存在：没有它，≥1GB 的文件会显示成 "2048.0 MB" 这类怪值。
    #[test]
    fn fmt_bytes_has_a_gb_step() {
        let s = fmt_bytes(3 * 1024 * 1024 * 1024);
        assert!(s.ends_with("GB"), "实际: {s}");
    }

    /// 版本比较：**逐段比数字**，不是比字符串。解码器与插件两侧升级判定共用此唯一实现。
    #[test]
    fn version_cmp_compares_numbers_not_text() {
        use std::cmp::Ordering;

        assert_eq!(version_cmp("0.1.0", "0.1.0"), Ordering::Equal);
        assert_eq!(version_cmp("0.9.0", "0.10.0"), Ordering::Less);
        assert_eq!(version_cmp("0.10.0", "0.9.0"), Ordering::Greater);
        assert_eq!(version_cmp("1.0.0", "1.0.1"), Ordering::Less);
        assert_eq!(version_cmp("2.0.0", "0.9.9"), Ordering::Greater);
        assert_eq!(version_cmp("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(version_cmp("1", "1.0.0"), Ordering::Equal);
        assert_eq!(version_cmp("1.0.0", "1.0.0-beta"), Ordering::Greater);
        assert_eq!(version_cmp("1.0.0-beta", "1.0.0"), Ordering::Less);
        assert_eq!(version_cmp("v0.2.0", "0.1.0"), Ordering::Greater);
        assert_eq!(version_cmp("x.y", "0"), Ordering::Less);
    }
}
