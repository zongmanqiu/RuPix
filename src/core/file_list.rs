//! 左侧文件列表的**纯逻辑**（m366 / E13）：条目模型、进层/回层、过滤与可见行。
//!
//! 参照 `core::settings_search` 的分层：数据模型与匹配放 core，IO / 窗口在边界处注入。
//! 这里不碰 `windui` / `windows` / 文件系统，单测无头可跑（分层门禁要求 core 禁引上层）。
//!
//! # 数据从哪来
//!
//! `list_dir` / `list_layer` 接受一个 `entries: Vec<Entry>`——调用方（UI 层）从
//! `std::fs::read_dir` 或 `core::archive` 的层数据填进来。core 只负责**排序 / 分层 /
//! 过滤 / 可见行**这些与 IO 无关的决定，这样"大目录输入不卡"可以由单测锁住：
//! 每次击键只重算这层的可见行，不重扫盘。

use std::cmp::Ordering;
use std::path::PathBuf;

/// 列表项类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 回到上一层（固定首行）。
    Parent,
    /// 子目录（普通目录层）。
    Dir,
    /// 子包（压缩包层）。
    Pack,
    /// 图片文件。
    Image,
}

impl Kind {
    /// 这一项能不能"打开"（进层 / 看图）。Parent 也返回 true（回上层）。
    pub fn actionable(self) -> bool {
        matches!(self, Kind::Parent | Kind::Dir | Kind::Pack | Kind::Image)
    }
}

/// 一条列表项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    /// 显示名（目录名 / 包名 / 文件名）。Parent 固定为 `..`。
    pub label: String,
    /// 落点路径：图片=文件；目录/子包=要进入的那层；Parent=父层。
    /// 压缩包层里图片是落盘目录里的文件，子层的 path 同样指向落盘目录。
    pub path: PathBuf,
    /// 压缩包层的进层段（`archive::enter` 的 seg）。普通目录项恒 `None`；
    /// `Some` 时点击走 `open_layer_in(source, segs + seg)` 而不是 `Viewer::open(path)`。
    pub seg: Option<String>,
}

impl Entry {
    /// 返回上层的一行。`label` 写中文而不写 `..`：m369 用户真机反馈"得有一个返回
    /// 上层的吧"——`..` 是 Unix 惯例，中文界面里认不出来，等于没有入口。
    pub fn parent(path: PathBuf) -> Self {
        Self {
            kind: Kind::Parent,
            label: PARENT_LABEL.to_string(),
            path,
            seg: None,
        }
    }

    pub fn new(kind: Kind, label: impl Into<String>, path: PathBuf) -> Self {
        Self {
            kind,
            label: label.into(),
            path,
            seg: None,
        }
    }

    /// 压缩包层的一项：带进层段（Parent 的 seg 是"回上层"的哨兵，由调用方解释）。
    pub fn archive(
        kind: Kind,
        label: impl Into<String>,
        path: PathBuf,
        seg: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            label: label.into(),
            path,
            seg: Some(seg.into()),
        }
    }
}

/// 排序键：Parent 恒首；其余同类型按自然序（不区分大小写），类型间固定顺序
/// 目录 → 子包 → 图片。这样"图片夹在目录中间"不会因枚举次序变化而抖。
fn sort_key(e: &Entry) -> (u8, String) {
    let rank = match e.kind {
        Kind::Parent => 0,
        Kind::Dir => 1,
        Kind::Pack => 2,
        Kind::Image => 3,
    };
    (rank, e.label.to_lowercase())
}

/// 自然序比较：逐字符比，数字段按数值（"img2" < "img10"）。
/// 与 `core::gallery` 的双指针自然序同口径，但这里对 label 做，输入已经归一化。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (0usize, 0usize);
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    while ai < ab.len() && bi < bb.len() {
        if ab[ai].is_ascii_digit() && bb[bi].is_ascii_digit() {
            let (mut an, mut bn) = (ai, bi);
            while an < ab.len() && ab[an].is_ascii_digit() {
                an += 1;
            }
            while bn < bb.len() && bb[bn].is_ascii_digit() {
                bn += 1;
            }
            let av = a[ai..an].parse::<u64>().unwrap_or(0);
            let bv = b[bi..bn].parse::<u64>().unwrap_or(0);
            match av.cmp(&bv) {
                Ordering::Equal => {
                    ai = an;
                    bi = bn;
                }
                o => return o,
            }
        } else {
            match ab[ai].cmp(&bb[bi]) {
                Ordering::Equal => {
                    ai += 1;
                    bi += 1;
                }
                o => return o,
            }
        }
    }
    ab.len().cmp(&bb.len())
}

/// 建列：给定当前层项，插入 Parent（如果 `parent` 有值）并排序。
pub fn build(entries: Vec<Entry>, parent: Option<PathBuf>) -> Vec<Entry> {
    let mut out = entries;
    if let Some(p) = parent {
        out.push(Entry::parent(p));
    }
    out.sort_by(|a, b| {
        let (ar, al) = sort_key(a);
        let (br, bl) = sort_key(b);
        ar.cmp(&br).then_with(|| natural_cmp(&al, &bl))
    });
    out
}

/// 包含匹配（不区分大小写），空查询 = 全列。
///
/// ★ Parent 恒命中：过滤是筛文件名，不该把"返回上层"这个**导航入口**一起筛掉——
/// 否则筛一次就出不了这层（m369 真机反馈）。它排在最首，不碍读。
pub fn matches(e: &Entry, query: &str) -> bool {
    if query.trim().is_empty() || e.kind == Kind::Parent {
        return true;
    }
    let q = query.trim().to_lowercase();
    e.label.to_lowercase().contains(&q)
}

/// 可见行窗口：从命中表取 `[first, first+cap)`，并把游标夹在窗口内。
/// 这是"大目录输入不卡"的落点——每次只切这一小段，不重扫、不重排整表。
pub fn visible<'a>(entries: &'a [Entry], query: &str, first: usize, cap: usize) -> Vec<&'a Entry> {
    let mut out: Vec<&Entry> = entries.iter().filter(|e| matches(e, query)).collect();
    if cap == 0 {
        return Vec::new();
    }
    let start = first.min(out.len().saturating_sub(1));
    let end = (start + cap).min(out.len());
    out.drain(..start);
    out.truncate(end - start);
    out
}

/// 命中表长度（供游标夹取）；与 `visible` 同源同序。
pub fn hit_count(entries: &[Entry], query: &str) -> usize {
    entries.iter().filter(|e| matches(e, query)).count()
}

/// ↑↓ 游标移动：环绕，空表保持 0。
pub fn move_cursor(cur: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let n = len as isize;
    (((cur as isize + delta) % n + n) % n) as usize
}

/// 无结果提示（浮层与单测共用唯一真源）。
pub const EMPTY_HINT: &str = "没有匹配的文件";

/// "返回上层"那行的显示名（唯一真源：条目构造与单测都读它）。
pub const PARENT_LABEL: &str = "..  返回上层";

/// 从一次目录枚举的结果里分类出当前层的项（纯函数，IO 在调用方）。
///
/// `classified(label) -> Option<Kind>` 由 UI 层用 `formats::declared_exts()` /
/// `archive::is_archive` 判定；返回 `None` 的项（无后缀 / 不认领）不进列表——
/// 与 `gallery::listing` 同口径：目录清单只列认得的图片，不被 `.txt` 之类淹没。
///
/// 参数 `is_dir` 来自 `read_dir` 已经递到手的 `DirEntry::file_type()`，不为分类再 stat 一遍。
pub fn classify_layer<F>(raw: Vec<(String, PathBuf, bool)>, classified: F) -> Vec<Entry>
where
    F: Fn(&str) -> Option<Kind>,
{
    let mut out = Vec::with_capacity(raw.len());
    for (label, path, is_dir) in raw {
        let kind = if is_dir {
            Kind::Dir
        } else {
            match classified(&label) {
                Some(Kind::Pack) => Kind::Pack,
                Some(Kind::Image) => Kind::Image,
                // 子目录后缀的压缩包在这里当作 Pack（read_dir 把它当文件）。
                _ => continue,
            }
        };
        out.push(Entry::new(kind, label, path));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn e(kind: Kind, label: &str) -> Entry {
        Entry::new(kind, label, PathBuf::from(label))
    }

    fn sample() -> Vec<Entry> {
        build(
            vec![
                e(Kind::Image, "img10.png"),
                e(Kind::Dir, "sub"),
                e(Kind::Image, "img2.png"),
                e(Kind::Pack, "album.zip"),
                e(Kind::Image, "a.JPG"),
            ],
            Some(PathBuf::from("..")),
        )
    }

    #[test]
    fn parent_first_then_dirs_packs_images() {
        let es = sample();
        let kinds: Vec<Kind> = es.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                Kind::Parent,
                Kind::Dir,
                Kind::Pack,
                Kind::Image,
                Kind::Image,
                Kind::Image,
            ]
        );
        assert_eq!(es[0].label, PARENT_LABEL);
    }

    #[test]
    fn natural_order_within_same_kind() {
        let es = sample();
        let images: Vec<&str> = es
            .iter()
            .filter(|e| e.kind == Kind::Image)
            .map(|e| e.label.as_str())
            .collect();
        assert_eq!(images, vec!["a.JPG", "img2.png", "img10.png"]);
    }

    #[test]
    fn filter_is_case_insensitive_and_contains() {
        let es = sample();
        // 每条都算上恒命中的 Parent（见下一条测试），所以比"纯命中数"多 1。
        assert_eq!(hit_count(&es, "IMG"), 3, "img2/img10 + 恒命中的返回上层");
        assert_eq!(hit_count(&es, "sub"), 2);
        assert_eq!(hit_count(&es, ""), es.len(), "空查询全列");
        assert_eq!(hit_count(&es, "zzz"), 1, "只筛剩返回上层，不是空表");
    }

    /// m369 真机回归：过滤词不该把"返回上层"这个导航入口筛掉——否则筛一次就出不了这层。
    #[test]
    fn filter_never_drops_parent_row() {
        let es = sample();
        let v = visible(&es, "img1", 0, 20);
        assert_eq!(v.len(), 2, "img10 + 返回上层");
        assert_eq!(v[0].kind, Kind::Parent, "恒在第一行");
        assert_eq!(v[1].label, "img10.png");
    }

    #[test]
    fn visible_window_only_rebuilds_a_slice() {
        let es: Vec<Entry> = (0..1000)
            .map(|i| e(Kind::Image, &format!("img{i:04}.png")))
            .collect();
        let v = visible(&es, "", 10, 20);
        assert_eq!(v.len(), 20);
        assert_eq!(v[0].label, "img0010.png");
        assert_eq!(v[19].label, "img0029.png");

        // 越界 first 夹到末页，不 panic、不空。
        let v = visible(&es, "", 9999, 20);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].label, "img0999.png");
    }

    #[test]
    fn cursor_wraps_and_empty_stays_zero() {
        assert_eq!(move_cursor(0, 1, 3), 1);
        assert_eq!(move_cursor(2, 1, 3), 0, "末尾往下回绕");
        assert_eq!(move_cursor(0, -1, 3), 2, "开头往上回绕");
        assert_eq!(move_cursor(5, 1, 0), 0, "空表不越界");
    }

    #[test]
    fn classify_layer_splits_dirs_packs_images_and_drops_unclaimed() {
        use std::path::PathBuf;
        let raw = vec![
            ("sub".to_string(), PathBuf::from("sub"), true),
            ("album.zip".to_string(), PathBuf::from("album.zip"), false),
            ("pic.png".to_string(), PathBuf::from("pic.png"), false),
            ("notes.txt".to_string(), PathBuf::from("notes.txt"), false),
        ];
        let classify = |label: &str| {
            if label.ends_with(".zip") {
                Some(Kind::Pack)
            } else if label.ends_with(".png") {
                Some(Kind::Image)
            } else {
                None
            }
        };
        let got = build(classify_layer(raw, classify), Some(PathBuf::from("..")));
        let kinds: Vec<Kind> = got.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![Kind::Parent, Kind::Dir, Kind::Pack, Kind::Image,],
            "notes.txt 不认领 ⇒ 不进列表"
        );
        assert_eq!(got.len(), 4);
    }

    #[test]
    fn archive_entries_carry_seg_for_layer_navigation() {
        let source = PathBuf::from("album.zip");
        let sub = Entry::archive(Kind::Dir, "chapter/", source.clone(), "chapter");
        assert_eq!(sub.seg.as_deref(), Some("chapter"));
        assert_eq!(sub.kind, Kind::Dir);

        // 回上层用空 seg 作哨兵，与"进子层"区分（调用方 pop 末段）。
        let mut up = Entry::parent(source.clone());
        up.seg = Some(String::new());
        assert_eq!(up.seg.as_deref(), Some(""));
        assert!(up.seg.as_deref().unwrap().is_empty());

        // 普通目录项不带 seg。
        let plain = Entry::new(Kind::Image, "a.png", PathBuf::from("a.png"));
        assert!(plain.seg.is_none());
    }

    #[test]
    fn parent_is_actionable_and_points_up() {
        let es = sample();
        assert!(es[0].kind.actionable());
        assert_eq!(es[0].path, PathBuf::from(".."));
        assert_eq!(EMPTY_HINT, "没有匹配的文件");
    }
}
