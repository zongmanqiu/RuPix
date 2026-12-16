# usvg 0.50.0 补丁登记（PATCHES.md — usvg 卷）

> usvg 0.50.0（crates.io **逐字节原版**）本地化在 `.3rd/usvg-0.50.0`，由 `main/Cargo.toml`
> 的 `[patch.crates-io]` 接进依赖树。与 windui 卷同一条政策：对它的任何修改必须在本
> 登记簿留章节、编号只增，并在被改文件用 `★ RuPix 补丁 Uxx` 标注；归档（本目录）与
> 工作副本逐字节一致由 `docs_consistency::j13` 硬拦（本卷当前无 `src/` ⇒ j13 自动跳过，
> 一旦打补丁建 `src/` 归档即纳入比对）。升级 resvg/usvg 时整份重放评估。
>
> ★ m406（轮 3 A5）立卷背景：**旧 0.48.1 卷退役**。m350（windui 0.35.0 / resvg 0.50）
> 起依赖树要求 usvg 0.50，旧补丁副本 0.48.1 版本不匹配，被 cargo 静默判为
> `[patch.unused]`——补丁 U02 一个字节都没在生效（SVG 中文文字解码回归 20–500 倍），
> 而门禁 j13 仍在比对一个死机制的副本、`2_scan` 输出里的
> `warning: patch usvg ... was not used in the crate graph` 被当噪音放过。
> 防复发闸：`docs_consistency::j21`——lock 出现 `[patch.unused]` 即红（m406 新增）。

---

## 判废记录（编号不复用）

### U02（face 数据线程级缓存）——随 0.48.1 卷退役，判"上游已内建"（2026-12-17，m406）

- 原状：0.48.1 时代 `fontdb::Source::File` 的 `with_data` 每次调用都整读字体文件，
  usvg 文字路径无任何缓存层，CJK SVG 每份 400–1600 ms；U02 补丁以 thread_local
  `(数据, face_index)` 缓存（CAP 32）根治，实测 767→31 ms / 545→4 ms（详见
  0.48.1 卷历史登记，`.bf/2026-12-17-1020 m406开工/main/patches/usvg-0.48.1/`）。
- **判废依据**：usvg 0.50.0 上游新增 `src/text/cache.rs` 的 `FontCache`——
  `loaded: HashMap<ID, Option<LoadedFont>>` 按 face ID 缓存，`LoadedFont::new`
  只在首次访问时走一次 `fontdb.with_face_data`（cache.rs L142–152，注释明写
  "Share the font data if it is already in memory, otherwise copy it"），
  另有 resolved / instances / outlines / colr / svg / raster 多层缓存。
  **U02 的目标已被上游完整覆盖且超出**（补丁登记门禁段："上游改了则本补丁
  整段撤掉"）。等线 20 MB 字体 80+ 次整读的场景在 0.50 下不再存在。
- 处置：`.3rd/usvg-0.48.1` 与 `patches/usvg-0.48.1` 整卷退役（本工作区
  `.bf/2026-12-17-1020 m406开工` 留全量备份）；本卷以**上游逐字节原版**立卷，
  无本地修改。

## 升级门禁（重放评估时必答）

1. 新版本依赖树是否仍消费本地副本？（`Cargo.lock` 无 `[patch.unused]`——j21 守）
2. 上游 cache.rs 是否已覆盖候选补丁的目标？覆盖则判废登记，不重放。
3. 两份许可（LICENSE-APACHE / LICENSE-MIT）随副本携带。
