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

use super::gallery::{SortBy, SortSpec};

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
    /// 非图片 / 本程序不认领的后缀（m371：用户真机要求"所有文件都显示"）。
    /// 列表里置灰、不可打开，但保留列名——这样返回上层后那层哪怕只有 .txt，
    /// 面板也不会整块收起（entries 非空），用户仍能看见"返回上层"。
    Other,
}

impl Kind {
    /// 这一项能不能"打开"（进层 / 看图）。Parent 也返回 true（回上层）。
    /// `Other`（不认领的文件）恒 false：看得见、选不得。
    pub fn actionable(self) -> bool {
        matches!(self, Kind::Parent | Kind::Dir | Kind::Pack | Kind::Image)
    }
}

/// 排序素材（m372）：由 UI 层 `read_dir` 时顺手从 `DirEntry::metadata()` 收下，
/// core 不碰文件系统。三个字段口径与 `gallery::Found` 完全一致（时间用 UNIX 纪元纳秒，
/// 读不到记 `None`）——这样左栏与主图按同一维度排时，时间缺失都恒沉底。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub size: u64,
    pub created: Option<u64>,
    pub modified: Option<u64>,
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
    /// 排序素材；默认全空（Parent / 树补的子层没有文件元数据，按名字排）。
    pub meta: Meta,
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
            meta: Meta::default(),
        }
    }

    pub fn new(kind: Kind, label: impl Into<String>, path: PathBuf) -> Self {
        Self {
            kind,
            label: label.into(),
            path,
            seg: None,
            meta: Meta::default(),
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
            meta: Meta::default(),
        }
    }

    /// 带上排序素材（m372）：UI 层 `read_dir` 时把元数据塞进来。
    pub fn with_meta(mut self, meta: Meta) -> Self {
        self.meta = meta;
        self
    }
}

/// 类型分组（m372 口径：分组恒定，不受排序维度/方向影响）：
/// Parent 恒首 → 目录 → 子包 → 图片 → 其他文件（灰项沉底）。
/// 用户与主图共用一个 `sort_by`，但左栏仍按类型分块，不让目录插进图片里。
fn group_rank(kind: Kind) -> u8 {
    match kind {
        Kind::Parent => 0,
        Kind::Dir => 1,
        Kind::Pack => 2,
        Kind::Image => 3,
        Kind::Other => 4,
    }
}

/// 组内的比较器（m372）：完全照搬 `gallery::sort_found` 的口径——
/// 时间读不到恒沉底（不因倒序翻上来）；并列用名字自然序；倒序整条反转。
/// 只比较同组内的两项（调用方已保证 group_rank 相等）。
fn cmp_in_group(a: &Entry, b: &Entry, sort: SortSpec) -> Ordering {
    let a_missing = matches!(sort.by, SortBy::Created | SortBy::Modified)
        && meta_time(a.meta, sort.by).is_none();
    let b_missing = matches!(sort.by, SortBy::Created | SortBy::Modified)
        && meta_time(b.meta, sort.by).is_none();
    if a_missing != b_missing {
        return if a_missing {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    let primary = match sort.by {
        SortBy::Name => Ordering::Equal,
        SortBy::Size => a.meta.size.cmp(&b.meta.size),
        SortBy::Created | SortBy::Modified => {
            meta_time(a.meta, sort.by).cmp(&meta_time(b.meta, sort.by))
        }
    };
    let ord = primary.then_with(|| natural_cmp(&a.label, &b.label));
    if sort.desc {
        ord.reverse()
    } else {
        ord
    }
}

/// 取某个时间维度的元数据。
fn meta_time(meta: Meta, by: SortBy) -> Option<u64> {
    match by {
        SortBy::Created => meta.created,
        SortBy::Modified => meta.modified,
        _ => None,
    }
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

/// 建列（默认口径 = 文件名升序）：测试与无配置的调用点用它。
pub fn build(entries: Vec<Entry>, parent: Option<PathBuf>) -> Vec<Entry> {
    build_with_sort(entries, parent, SortSpec::DEFAULT)
}

/// 建列（m372）：插入 Parent 并按口径排序——**分组恒定**（Parent 恒首 / 目录 /
/// 子包 / 图片 / 灰项），组内按 `sort` 的维度与方向排。这样用户选「修改日期 ▸ 倒序」
/// 时左栏与主图同序，但目录不会插进图片堆里。
pub fn build_with_sort(entries: Vec<Entry>, parent: Option<PathBuf>, sort: SortSpec) -> Vec<Entry> {
    let mut out = entries;
    if let Some(p) = parent {
        out.push(Entry::parent(p));
    }
    out.sort_by(|a, b| {
        let ga = group_rank(a.kind);
        let gb = group_rank(b.kind);
        ga.cmp(&gb).then_with(|| cmp_in_group(a, b, sort))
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

/// 某张图在**命中表**里是第几行（m377）。与 `visible` / `hit_count` 同源同序。
///
/// 只认 `Kind::Image` 且路径相等——与"当前图高亮"同一口径。找不到返回 `None`。
/// 绘制（高亮行号）与 Alt+K 进入筛选（游标落点）共用这一份，避免两处各写一遍过滤。
pub fn row_of_path(entries: &[Entry], query: &str, path: &std::path::Path) -> Option<usize> {
    entries
        .iter()
        .filter(|e| matches(e, query))
        .position(|e| e.kind == Kind::Image && e.path.as_path() == path)
}

/// ↑↓ 游标移动：环绕，空表保持 0。
pub fn move_cursor(cur: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let n = len as isize;
    (((cur as isize + delta) % n + n) % n) as usize
}

/// 带"跳过不可选项"的 ↑↓ 游标移动（m371）。
///
/// 与 `visible` / `hit_count` 同源同序：先走一格，再沿同方向跳过所有
/// `!actionable()` 的灰行，最多绕命中表一圈。Parent 恒命中且 actionable，
/// 所以只要表非空必能落到可选行；极端情况（全灰且无 Parent）退回夹取后的格。
pub fn move_cursor_selectable(entries: &[Entry], query: &str, cur: usize, delta: isize) -> usize {
    let hits: Vec<&Entry> = entries.iter().filter(|e| matches(e, query)).collect();
    let n = hits.len();
    if n == 0 {
        return 0;
    }
    let nz = n as isize;
    let step = if delta < 0 { -1isize } else { 1 };
    let mut i = ((cur as isize + delta) % nz + nz) % nz;
    for _ in 0..n {
        if hits[i as usize].kind.actionable() {
            return i as usize;
        }
        i = (i + step) % nz;
    }
    i as usize
}

/// 无结果提示（浮层与单测共用唯一真源）。
pub const EMPTY_HINT: &str = "没有匹配的文件";

/// "返回上层"那行的显示名（唯一真源：条目构造与单测都读它）。
pub const PARENT_LABEL: &str = "..  返回上层";

/// 从一次目录枚举的结果里分类出当前层的项（纯函数，IO 在调用方）。
///
/// `classified(label) -> Option<Kind>` 由 UI 层用 `formats::declared_exts()` /
/// `archive::is_archive` 判定；返回 `None` 的项（无后缀 / 不认领）记成 `Kind::Other`
/// —— **m371 用户真机要求"所有文件都显示"**：置灰、不可打开，但仍占一行。
/// 这样那层哪怕只有 `.txt`，`entries` 也非空、面板不会整块收起，"返回上层"还看得见。
///
/// 注意：这改变了 m366 的旧口径（原先不认领的直接丢弃，与 `gallery::listing`
/// 同口径）。看图清单只列认得的图片没变；**左侧文件列表**如今是全量目录视图。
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
                // 其余一律 Other：置灰不可选，但保留列名（m371）。
                _ => Kind::Other,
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
    fn classify_layer_keeps_unclaimed_as_other_at_the_bottom() {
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
            vec![
                Kind::Parent,
                Kind::Dir,
                Kind::Pack,
                Kind::Image,
                Kind::Other,
            ],
            "m371：notes.txt 不认领 ⇒ Other 沉底但保留，不丢弃"
        );
        assert_eq!(got.len(), 5);
        assert!(!got.last().unwrap().kind.actionable(), "Other 不可打开");
    }

    /// m371 真机：只有非图片文件的层，classify 后也不是空表 ⇒ 面板不收。
    #[test]
    fn unclaimed_only_layer_is_not_empty() {
        let raw = vec![
            ("notes.txt".to_string(), PathBuf::from("notes.txt"), false),
            ("readme.md".to_string(), PathBuf::from("readme.md"), false),
        ];
        let got = classify_layer(raw, |_| None);
        assert_eq!(got.len(), 2, "全是非图片也占行，面板有内容可显示");
        assert!(got.iter().all(|e| e.kind == Kind::Other));
    }

    /// m371：↑↓ 跳过灰色不可选项，只停在可选行上。
    #[test]
    fn cursor_skips_non_actionable_entries() {
        let es = build(
            vec![
                e(Kind::Image, "a.png"),
                e(Kind::Other, "notes.txt"),
                e(Kind::Other, "todo.md"),
                e(Kind::Image, "b.png"),
            ],
            Some(PathBuf::from("..")),
        );
        // 排序后：Parent(0), a.png(1), b.png(2), notes.txt(3), todo.md(4)
        assert_eq!(es[3].kind, Kind::Other);
        // 从 a.png 往下：跨过两个灰行到 b.png（index 2）。
        assert_eq!(move_cursor_selectable(&es, "", 1, 1), 2);
        // 从 Parent 往下：a.png（index 1）。
        assert_eq!(move_cursor_selectable(&es, "", 0, 1), 1);
        // 从 b.png 往上：回到 a.png（跳过两灰行）。
        assert_eq!(move_cursor_selectable(&es, "", 2, -1), 1);
        // 从末尾灰行往下：环绕回 Parent（index 0）。
        assert_eq!(move_cursor_selectable(&es, "", 4, 1), 0);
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

    // ── m372：排序口径 ───────────────────────────────────────────────

    fn im(label: &str, size: u64, created: Option<u64>, modified: Option<u64>) -> Entry {
        e(Kind::Image, label).with_meta(Meta {
            size,
            created,
            modified,
        })
    }

    fn labels(es: &[Entry]) -> Vec<&str> {
        es.iter().map(|e| e.label.as_str()).collect()
    }

    #[test]
    fn sort_by_size_within_group_and_parent_stays_first() {
        let es = build_with_sort(
            vec![
                im("big.png", 300, None, None),
                im("small.png", 100, None, None),
                Entry::new(Kind::Dir, "zdir", PathBuf::from("zdir")),
            ],
            Some(PathBuf::from("..")),
            SortSpec::new(SortBy::Size, false),
        );
        // 分组：Parent / 目录 / 图片（按 size 升序）
        assert_eq!(labels(&es)[0], PARENT_LABEL);
        assert_eq!(labels(&es)[1], "zdir");
        assert_eq!(labels(&es)[2..], ["small.png", "big.png"]);
    }

    #[test]
    fn sort_desc_reverses_whole_order_including_ties() {
        let es = build_with_sort(
            vec![
                im("b.png", 100, None, None),
                im("a.png", 100, None, None),
                im("c.png", 200, None, None),
            ],
            None,
            SortSpec::new(SortBy::Size, true),
        );
        // 倒序：size 降序（200,100），并列的名字键也翻（b 在 a 前）。
        assert_eq!(labels(&es), ["c.png", "b.png", "a.png"]);
    }

    #[test]
    fn sort_by_modified_missing_time_always_last_even_desc() {
        let es = build_with_sort(
            vec![
                im("unknown.png", 1, None, None),
                im("new.png", 1, None, Some(200)),
                im("old.png", 1, None, Some(100)),
            ],
            None,
            SortSpec::new(SortBy::Modified, false),
        );
        assert_eq!(labels(&es), ["old.png", "new.png", "unknown.png"]);
        // ★ 倒序时"时间缺失"仍沉底，不跟其它项一起翻到最前（gallery M33 同口径）。
        let es_desc = build_with_sort(
            vec![
                im("unknown.png", 1, None, None),
                im("new.png", 1, None, Some(200)),
                im("old.png", 1, None, Some(100)),
            ],
            None,
            SortSpec::new(SortBy::Modified, true),
        );
        assert_eq!(labels(&es_desc), ["new.png", "old.png", "unknown.png"]);
    }

    #[test]
    fn sort_groups_never_mix_even_when_sizes_cross() {
        // m372 拍板口径：类型分组恒定，目录/图片不混排，即使 size 一个大一个小。
        let es = build_with_sort(
            vec![
                im("tiny_img.png", 1, None, None),
                Entry::new(Kind::Dir, "huge_dir", PathBuf::from("huge_dir")).with_meta(Meta {
                    size: 9999,
                    created: None,
                    modified: None,
                }),
            ],
            None,
            SortSpec::new(SortBy::Size, true),
        );
        assert_eq!(
            labels(&es),
            ["huge_dir", "tiny_img.png"],
            "目录恒在图片组前"
        );
    }

    /// m377：行号计算与高亮/筛选同源——只认 Image 且路径相等，空查询给全表行号。
    #[test]
    fn row_of_path_matches_paint_filter() {
        use std::path::Path;
        let es = sample();
        // 全表顺序：Parent, sub(dir), album.zip(pack), a.JPG, img2.png, img10.png
        let i2 = row_of_path(&es, "", Path::new("img2.png")).expect("img2 在全表里");
        assert_eq!(
            es.iter().filter(|e| matches(e, "")).nth(i2).unwrap().label,
            "img2.png"
        );
        // 找不到（不在表里）：None。
        assert_eq!(row_of_path(&es, "", Path::new("nope.png")), None);
        // 带查询时按拍过滤后的顺序算："img10" 只剩 Parent + img10 命中。
        assert_eq!(row_of_path(&es, "img10", Path::new("img10.png")), Some(1));
        // 目录不是 Image：即使路径对也不认（高亮只跟图）。
        assert_eq!(row_of_path(&es, "", Path::new("sub")), None);
    }
}
