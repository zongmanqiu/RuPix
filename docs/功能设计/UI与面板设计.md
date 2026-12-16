# UI 与面板设计（唯一索引）

> 回答一个问题：**这块 UI 是怎么搭起来的，往左右/底下再加一块面板该照什么规矩。**
> 真源在代码与 windui 框架；本文只给机制、契约、同步矩阵与判据。
> 三条"没写在类型里"的契约（K218）在本文 §5——加面板前必读。

## 1. 职责边界

| 部件 | 职责 | 不是 |
|---|---|---|
| `ui::window` | 顶层装配：一行三栏（左坞 / 画布 / 右坞）+ 每侧一枚抓手 | 不画面板内容 |
| `ui::canvas` (`ImageCanvas`) | 看图本体 + 底部胶片条 + 悬浮 chrome + 全部画布指针事件 | 不画左右栏内容 |
| `ui::files_panel` (`FilePanel`) | 左坞 widget：标题行 + 自绘文件列表/包层树，指针键都在自己里 | 不持有状态（状态在 `FilePanelState`） |
| `ui::info_panel` (`build`) | 右坞 widget：属性 / 插件输出等 | 不负责宽度拖动（交给抓手） |
| `ui::filmstrip` | 底部条：布局与几何纯函数 + 绘制转发 | 不是独立 widget（画布内自绘，见 §2） |
| `PanelSplitHandle` | 左右两栏**共用**的拖动/光标/夹取/收起控件 | 不是 windui `SplitHandle`（多三件事，见 §2） |

## 2. 布局机制：为什么左右都能加、底部是另一套

### 左右两栏（对称坞，通用机制）

`window.rs` 的顶层是一个 `Element::row()`，最多五段：

```
[左坞 col] [左抓手 leaf] [画布 col(fill)] [右抓手 leaf] [右坞 col]
```

- **权重即像素**（`weight_when` 每帧求值）：左坞 `left_px()`、画布/右坞 `pane_weights(content_w, ratio, right_visible)`；
  三栏权重和恰等于整行内容宽 ⇒ 每栏分到的就是自己的权重，**拖左栏右栏宽度不变**（耦合止损点）。
  `pane_weights` 是纯函数（在 `files_panel.rs`），右栏收起时画布吃满 `content_w`——
  少减/多减一次 `left_px` 会在栏目间吐出随窗口变宽的空白（m382 真机回归）。
- **同一枚抓手两种构造**：`PanelSplitHandle::left()`（左）/ `::new()`（右），镜像收起箭头；
  共用 `theme.split.*` 与 `SizeWE` 光标。它比 windui `SplitHandle` 多三件事：
  ① 像素范围 clamp（窄窗不放不下字）；② `skip` 左侧扣减（右栏宽不受左栏开关影响）；
  ③ 可重建（`reset_interaction` 能清 dragging/hover）。
- **可见性/启用**：左右坞与抓手都挂 `visible_when` / `enabled_when`（`c.locked` 时不拖），
  抓手顶部 `hit_pad_edges.top = -STRIP_H` 裁掉标题栏那段，避免抢收起钮/关闭钮的点击。
- **比例真源**：左 `config.file_list_ratio`（默认 0.26，界 0.08–0.30）、
  右 `info.ratio`（默认 0.19，面板占比界 0.15–0.50）；会话期以信号为真值，config 只作落点。
  夹取限界与面板自己的限界**必须同一套**，否则拖到边界时每帧往返、宽度跳（m379）。
- **加第三块"左/右坞"的正确路径**：在 row 里再插一段 `col + 同名 split handle`，
  权重仍走像素当权重、夹取用同一 `SplitOpts` 口径、可见/启用照挂；**不要另写一套拖动与描边**。

### 底部胶片条（画布内自绘，非通用坞）

- `filmstrip` **不是**布局里的独立 widget，而是 `ImageCanvas::paint` 内自绘的一块常驻地：
  `last_work`（留给图片的内容矩形）= 整块 content 矮一个 `STRIP_H`；命中、缩放锚点、chrome 仍用原始 content。
- 几何走纯函数 `filmstrip::layout / Placement / capacity / scroll_bar / grow_to_fit / fits`，
  坐标是**视口绝对坐标**，与 `tree::panel` / `filmstrip::panel` 的命中同源，绘制点不再换算。
- 加"底部再来一块面板"的正确路径：在 `canvas.rs` 的 content 分配里再切一段高度，
  沿用 `FlatEdges::new(top: true, …)`（贴看图区的那条边直角）与共用滚动条画笔——
  **别做成悬浮浮层**（会挡指针、破坏"常驻"语义）。

## 3. 绘制契约（所有面板共用）

| 契约 | 真源 | 要点 |
|---|---|---|
| 单侧圆角 | `ui/mod.rs::fill_panel_open` + `FlatEdges` + `open_rect` | 圆角只出现在贴窗口外轮廓的角；与另一面板/看图区相接的边直角。做法是把圆角矩形朝相接边外扩再裁回，**一次填充**（两次 alpha 合成会叠出深色带） |
| 边线唯一 | `FlatEdges::right_edge` / `quiet_right()` + `edge_lines` | "直角"与"描边"是两个正交位；相接边只由 `PanelSplitHandle` 画一条，面板不要再画（否则 2dp 双线） |
| 滚动条 | `ui/mod.rs::paint_scrollbar` | 左栏文件列表 / 包层树 / 底部条**唯一画笔**，尺寸颜色只认 `theme.scrollbar`；右侧信息面板与设置页走 `Element::scroll` 同主题 |
| 坐标同源 | `Rect` 一律视口绝对坐标 | 绘制与命中用同一推导（`filmstrip::Placement.view` 与 `canvas::content` 是同一 content 的两种推导） |
| 焦点 | `Widget::preserves_focus()` 返回 `true` | 接收指针的附属面板必须声明，否则点它一下会清掉画布焦点、掐死全局快捷键（界面看不出来） |

## 4. 改动同步矩阵

| 改动 | 必同步对象 |
|---|---|
| 加/改一个坞（左/右/底） | `window.rs` 装配 + `pane_weights` 或 content 切高 + 对应 `FlatEdges` + `PanelSplitHandle` 限界 + `core/config.rs` 比例/开关常量 + 快捷键焦点（preserves_focus）+ 无头布局用例 + 本文件 §2 |
| 改比例限界 | `config.rs` 常量 + `info_panel` panel share + split handle 的 `SplitOpts.min/max`（同一套）+ clamp 单测 |
| 改圆角/描边 | `ui/mod.rs::{FlatEdges,edge_lines,fill_panel_open}` + 各面板传参（`quiet_right()` 等）+ m301/m380/m383 三处回归现象自检 |
| 改滚动条 | `paint_scrollbar` 一处（三处自绘共用）+ theme token + 右侧 `Element::scroll` 同主题校验 |
| 改底部条高度 | `filmstrip::STRIP_H` + `last_work` 切高 + 命中几何 + `resize` 时机 |

## 5. 机器判据

| 判据 | 命令 / 测试 |
|---|---|
| 布局与滚动 | `cargo test --release --lib ui -- --test-threads=1`（含 `decoders_page_cards_survive_layout_and_scroll` 等无头树验高度） |
| 权重纯函数 | `files_panel.rs` 的 `panel_px_follows_share_with_caps` 等单测 |
| 焦点契约 | `grep -A2 "fn preserves_focus" src/ui/files_panel.rs` ⇒ `true` |
| 跟手 capture | `grep -c "ctx.capture()" src/ui/files_panel.rs` = 可拖交互数（现 2） |
| 边线唯一 | `grep -c "right_edge" src/ui/mod.rs`：返回列表同时含"直角"与"描边"两分支 |
| 字面色值/字体 | `python build/hygiene_scan.py`（ui 层色值只认 tokens、字体只认 tokens） |

## 6. K218 三条契约（加面板前必读，均带 file:line 实证）

1. **边的归属唯一**：`FlatEdges.right` 曾同时表示"直角"与"描边"——拆成 `right_edge` + `quiet_right()`。
   加任何面板先回答"这条边的线归谁画"。
2. **接收指针的附属面板必须 `preserves_focus() == true`**：否则点它一下清掉画布焦点、全局快捷键静默失灵（无日志）。
3. **按下后还要跟手的交互一律 `ctx.capture()`**：不抓指针，滑进相邻控件就断；`on_up` 里 `release_capture()`。

> 完整现场见 `docs/踩坑记录/踩坑记录-7.md` K218；三条共同形状：**框架把概念压成一个，没人写在类型上**。

## 7. AI 审查约束

1. **加面板先答三问**：线归谁画、焦点谁持、拖动抓不抓——答不出就别动布局。
2. **左右用 row+权重+同款 handle，底部用画布自绘**——两套机制别混用，别把底部条做成悬浮 `Element`。
3. **像素当权重别改成比例**：三栏权重和=整行宽是"拖左不动右"的根；改比例会在栏目间漏空白。
4. **一次填充**：半透明背板别画两遍（接缝叠色），圆角靠外扩裁剪一次成。
5. **坐标视口绝对**：绘制与命中同源，禁在绘制点二次换算。
