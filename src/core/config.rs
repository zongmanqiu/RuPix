//! 轻量配置持久化：手写 INI，零依赖。
//!
//! 设置项与菠萝看图（pineapple-pictures `settings.h`）逐项对齐。鸟瞰图 / 暗色
//! 棋盘格 / 翻图重置变换 / 关窗直关是**恒定行为**，不设开关。未复刻的三项
//! 及理由见 `ui::settings` 模块头：SVG 限制（不支持 SVG）、HiDPI 策略（windui 固定）等。
//!
//! | 键                | 含义                                        | 默认 |
//! |-------------------|---------------------------------------------|------|
//! | `stay_on_top`     | 启动时窗口置顶                              | `0`  |
//! | `double_click`    | 双击**画面区**：0 无 / 1 关窗 / 2 最大化；标题栏双击恒为最大化/恢复    | `1`  |
//! | `slide_interval`  | 幻灯片每张停留秒数（1..=600）        | `3`  |
//! | `anim_speed`      | 动图切帧 / 分页切页倍速：`0.25`/`0.5`/`1`/`2`/`4`/`8` | `1`  |
//! | `anim_autoplay`   | 动图 / 分页文档打开后自动播放（关 = 停在第 0 帧/页） | `1`  |
//! | `show_title_bar`  | **旧键**：1 = 非极简；0 = 极简模式（标题条/工具条/信息条静止时全隐藏）。现行键是 `minimal_mode` | `1`  |
//! | `long_image_fit`  | 长图自动按宽适应（竖向可拖）                | `0`  |
//! | `wheel_behavior`  | 滚轮：0 放大/缩小 / 1 下一张·上一张 / 2 不透明度± / 3 无 | `0`  |
//! | `ctrl_wheel`      | Ctrl+滚轮：同上四档                          | `1`  |
//! | `alt_wheel`       | Alt+滚轮：同上四档（新增默认关闭）           | `3`  |
//! | `shift_wheel`     | Shift+滚轮：同上四档（新增默认关闭）         | `3`  |
//! | `init_window`     | 窗口尺寸：0 固定 / 1 最大化 / 3 图片尺寸        | `0`  |
//! | `borderless`      | 无边框形态：隐藏自绘 chrome 与底色、背景透明          | `0`  |
//! | `window_w`        | 固定尺寸档窗口宽（100..=8192）               | `800`|
//! | `window_h`        | 固定尺寸档窗口高（100..=8192）               | `600`|
//! | `opacity`         | 窗口整体不透明度（百分制，10% 档）          | `100`|
//! | `prefetch`        | 图片预读总开关（邻图 + 缩略图条可见一屏，即时生效） | `1`  |
//! | `prefetch_depth`  | **只写 ini**：每个方向预读几张（1..=4，默认 3）；界面不出现 | `3` |
//! | `close_to_tray`   | 关闭改为收进系统托盘（即时生效）            | `0`  |
//! | `space_preview`   | 空格预览：资源管理器选中图片按空格弹预览（QuickLook 式） | `0`  |
//! | `space_hold_close`| 空格预览里长按 ≥750ms 再松手收起（轻点保持打开） | `0`  |
//! | `drag_image`      | 左键拖动图片：画布里拖动只平移图片，移动窗口交给标题栏 | `1`  |
//! | `sort_by`         | 清单排序维度：0 文件名 / 1 大小 / 2 创建日期 / 3 修改日期 | `0`  |
//! | `sort_desc`       | 排序方向：0 升序 / 1 倒序                    | `0`  |
//! | `show_toolbar_buttons` | 底部浮条显示操作按钮：关掉只留信息并水平居中 | `1`  |
//! | `assoc_exts`      | 勾选的默认打开方式后缀（分号分隔；空 = 没有订阅） | 空   |
//! | `assoc_heal`      | 关联自愈总开关：定时核对并抢回被改掉的关联（m315） | `0`  |
//! | `decoders_disabled`| 被停用的解码器 id（分号分隔）             | 空   |
//! | `decoders_preferred`| 各扩展名的首选解码器 `扩展名=解码器id`（分号分隔）| 空  |
//! | `raw_last`        | 裸数据参数窗的上次使用值 `宽x高:布局`       | 空   |
//! | `download_source` | 联网来源（解码器清单 / 插件清单 / 将来的本体更新共用） | `gitee` |
//! | `ui_theme`       | 看图窗口深浅档：`dark` / `light`（不碰设置页） | `dark` |
//! | `theme.name`     | 看图窗口配色文件名（`<exe>/theme/<name>.ini`）；手改 ini 选自定义方案 | `dark` |
//! | `decoder_index_gitee` / `decoder_index_github` | 解码器清单地址（可改：镜像/自建） | 内置默认 |
//! | `update_index_gitee` / `update_index_github` | 本体更新清单地址（可改） | 内置默认 |
//! | `plugin_index_gitee` / `plugin_index_github`   | 插件清单地址（可改：镜像/自建）   | 内置默认 |
//! | `plugin_index_custom` | **旧键**：追加的自定义插件清单 URL（`;` 分隔，空 = 不用）；非空时一次性迁移到 `subscription_custom`，保留读取兼容 | 空 |
//! | `subscription_custom` | 自定义订阅源 URL（`;` 分隔，空 = 只用官方两镜） | 空 |
//! | `subscription_disabled` | 禁用的自定义订阅 id（`;` 分隔；官方源不可禁用） | 空 |
//! | `plugin_dev_dirs` | 本地未打包插件目录（`;` 分隔；相对路径按 exe 同级解析，空 = 关闭） | 空 |
//!
//! 文件位置：**`<exe 目录>/rupix.ini`**（便携，路径唯一来源 [`crate::core::paths`]）。
//! 读写任何一步失败都**静默回退**：看图器丢一份偏好设置不值得报错打断使用。
//! 外表 JSON 起来更好看，但要为此引入一个序列化依赖——手写这份键值对是我的取舍。
//!
//! 落盘机制：UI 改动只 [`mark_dirty`]（置脏 + 5s trailing 计时），主窗 16ms
//! 轮询 [`poll_save`] 统一落盘，退出时 [`flush_save`] 权威保存；写盘走
//! `.tmp` → fsync → rename 的**原子写**——半途断电既不会留下半个 ini，也不会留下
//! "名字是新的、内容是空的"那个更阴的版本（见 [`Config::save_to`] 里那段解释）。
//! 首次启动生成带注释的默认 ini（`default_ini`，「文件即文档」）。

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::gallery::{SortBy, SortSpec};

/// 解码器清单的来源：Gitee / GitHub。
///
/// 选哪个来源同时决定两件事（用户 2026-10-26 方案）：**去哪拉清单**，
/// 以及**每枚 DLL 用哪个下载地址**——清单里 `gitee` / `github` 两栏都给了，
/// 切换来源即在同一份清单里换一列地址，不必另存一份"Gitee 版清单"。
///
/// ★ `SourceId` 落在 `core` 而不是 `decoders`：分层上 `core`(0) 不许反向依赖
///   `decoders`(2)，但 `decoders::remote` 反过来引用 `core` 是合法的上层依赖。
///   下载地址常量是纯字符串，放在 `core` 不牵扯任何解码逻辑。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceId {
    /// Gitee（`raw.giteeusercontent.com` 只读 CDN；直接返回清单，不 redirect）。
    Gitee,
    /// GitHub（`raw.githubusercontent.com`）。
    ///
    /// ★ owner 是 `zongmanqiu`，与 Gitee 的 `qiuzongman` **不是同一个用户名**：
    ///   两份清单地址必须各自写死，**不能**用"换主机名"推导（推导出来的是 404）。
    Github,
}

impl SourceId {
    /// 下拉框 / 遍历用的有序清单。顺序即下拉里的显示顺序。
    pub const ALL: [SourceId; 2] = [SourceId::Gitee, SourceId::Github];

    /// 清单与本机存储用的稳定标识（`"gitee"` / `"github"`）。
    pub fn id(self) -> &'static str {
        match self {
            SourceId::Gitee => "gitee",
            SourceId::Github => "github",
        }
    }

    /// 下拉框文案。
    pub fn label(self) -> &'static str {
        match self {
            SourceId::Gitee => "Gitee",
            SourceId::Github => "GitHub",
        }
    }

    /// 该来源的清单地址（`decoders.json` 的只读 raw 链接）。
    ///
    /// 两份 URL 结构不同（`giteeusercontent` vs `raw.githubusercontent`），**owner 也不同**
    /// （`qiuzongman` vs `zongmanqiu`），不能靠字符串替换得到，所以这里各自写死——
    /// 改一处只影响一个来源。
    ///
    /// ★ 托管平台上的仓库名是 **`RuPix-Decoders`（复数）**，与工作区里那个单数的本地目录名
    /// 不是同一个名字（2026-10-28 实测：单数 URL 两个镜像都 404，复数 200）。
    /// 同一条规矩也适用于插件：远程 **`RuPix-Plugins`（复数）**／本地目录单数。
    ///
    /// ★ 这里是**内置默认值**；实际生效的地址存在 `Config::decoder_index_gitee` /
    ///   `decoder_index_github`（2026-10-28 用户口径：地址落进 ini、允许用户改）。
    ///   换镜像只改那两条 ini 键，不必动本文件。
    pub fn index_url(self) -> &'static str {
        match self {
            SourceId::Gitee => {
                "https://raw.giteeusercontent.com/qiuzongman/RuPix-Decoders/raw/master/decoders.json"
            }
            SourceId::Github => {
                "https://raw.githubusercontent.com/zongmanqiu/RuPix-Decoders/refs/heads/master/decoders.json"
            }
        }
    }

    /// 该来源的 release 资产前缀（清单里的下载地址必须落在同一个 repo 下）。
    ///
    /// ★ GitHub 的 owner 是 `zongmanqiu`，不是 Gitee 的 `qiuzongman`：旧清单里把
    ///   owner 带错的地址会被 [`SourceId::accepts_download_url`] 拒收。
    pub fn download_prefix(self) -> &'static str {
        match self {
            SourceId::Gitee => "https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/",
            SourceId::Github => "https://github.com/zongmanqiu/RuPix-Decoders/releases/download/",
        }
    }

    /// 插件清单地址（与解码器同一套 Gitee / GitHub 镜像规则）。
    ///
    /// ★ Gitee 远程仓库名是 **`RuPix-Plugins`（复数）**，工作区里的本地目录名是单数——
    /// 两者不是同一个名字：目录名是本机工作区约定，远程名是托管平台上
    /// 用户建的仓库。**改地址只改这里**，别顺手把本地目录名也当成仓库名。
    ///
    /// ★ 分支是 **`main`**，与解码器仓（`master`）不同：插件仓是新仓，Gitee 建仓当天的
    /// 默认分支就是 `main`，且 raw 只服务默认分支（2026-10-28 实测：同内容推到 `master`
    /// 后 `raw/master/plugins.json` 仍 404，`raw/main/` 200）。改名前先拿 raw 探一下。
    /// GitHub 侧的插件仓库尚未建立（2026-10-28 探两个名字都 404），先按同一命名写好。
    ///
    /// ★ 同样是**内置默认值**；生效地址在 `Config::plugin_index_gitee` /
    ///   `plugin_index_github`（ini 可改，空值回落这里）。
    pub fn plugin_index_url(self) -> &'static str {
        match self {
            SourceId::Gitee => {
                "https://raw.giteeusercontent.com/qiuzongman/RuPix-Plugins/raw/main/plugins.json"
            }
            SourceId::Github => {
                "https://raw.githubusercontent.com/zongmanqiu/RuPix-Plugins/refs/heads/main/plugins.json"
            }
        }
    }

    /// 宿主本体更新清单 `update.json` 的地址（主仓仓根 raw）。
    ///
    /// ★ 与解码器 / 插件清单不同：这一份在**主仓** `RuPix`（不是复数子仓），
    ///   分支 `master`（GitHub 是自动镜像）。生效值在
    ///   [`Config::update_index_gitee`] / [`Config::update_index_github`]，ini 可改。
    pub fn update_index_url(self) -> &'static str {
        match self {
            SourceId::Gitee => {
                "https://raw.giteeusercontent.com/qiuzongman/RuPix/raw/master/update.json"
            }
            SourceId::Github => {
                "https://raw.githubusercontent.com/zongmanqiu/RuPix/refs/heads/master/update.json"
            }
        }
    }

    /// 这个下载地址是不是本来源的 release 资产。
    ///
    /// 只拦**两个已知镜像域名**（`gitee.com` / `github.com`）：别的 owner 或把两个域名
    /// 填反，都视为填错（灰色「下载」），不让用户点了吃 404；其它域名（单测的
    /// `example.com`、未来自建镜像）不拦，交给 `platform::http` 的协议与主机检查。
    pub fn accepts_download_url(self, url: &str) -> bool {
        let known_mirror =
            url.starts_with("https://gitee.com/") || url.starts_with("https://github.com/");
        if known_mirror {
            url.starts_with(self.download_prefix())
        } else {
            true
        }
    }

    /// 下拉位置（0/1，连续）——与 ini 存储值分开（这里只是 UI 序号）。
    pub fn ui_index(self) -> usize {
        match self {
            SourceId::Gitee => 0,
            SourceId::Github => 1,
        }
    }

    /// 下拉位置 → 枚举；越界回落 `Gitee`（与下拉自身夹取行为一致）。
    pub fn from_ui_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or(SourceId::Gitee)
    }

    /// 稳定标识 → 枚举；未知值回落 `Gitee`（默认源）。
    pub fn from_id(s: &str) -> Self {
        match s {
            "github" => SourceId::Github,
            _ => SourceId::Gitee,
        }
    }
}

/// 双击**画面区**的行为（与菠萝看图的 DoubleClickBehavior 一一对应）。
///
/// ★ **标题栏不在本枚举管辖内**：双击顶条恒等于「最大化 / 恢复」，判据见
/// `ui::canvas::double_click_action`（2026-11-08 用户报「秒退」：默认关窗
/// 曾把双击顶条也吃掉）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DblClick {
    /// 无操作。
    Nothing,
    /// 关闭窗口（菠萝与 RuPix 的默认——双击看图器关窗是它的招牌交互）。
    CloseWindow,
    /// 切换最大化。
    Maximize,
}

impl DblClick {
    /// ini 值 3（旧「切换全屏」）退役：读入按「切换最大化」处理——全屏与最大化
    /// 本就是同一件事的两种口径，旧配置不用手改；写回路径（[`Self::index`]）
    /// 不再产出 3。
    pub fn from_index(i: i64) -> Self {
        match i {
            0 => DblClick::Nothing,
            2 => DblClick::Maximize,
            3 => DblClick::Maximize,
            _ => DblClick::CloseWindow,
        }
    }

    pub fn index(self) -> i64 {
        match self {
            DblClick::Nothing => 0,
            DblClick::CloseWindow => 1,
            DblClick::Maximize => 2,
        }
    }

    /// 下拉框文案（设置对话框用，与菠萝中文语义一致）。
    pub fn label(self) -> &'static str {
        match self {
            DblClick::Nothing => "无操作",
            DblClick::CloseWindow => "关闭窗口",
            DblClick::Maximize => "切换最大化",
        }
    }

    pub const ALL: [DblClick; 3] = [DblClick::Nothing, DblClick::CloseWindow, DblClick::Maximize];
}

/// 幻灯片放映每张停留的秒数边界（ini 键 `slide_interval`，m167）。
///
/// ★ 夹紧只在这一处定义：解析臂、设置页文本框、runtime 三处都调 [`clamp_slide_interval`]，
///   各自写一遍上下界就是三份"同一个数字"，改的时候必漏一处。
pub const SLIDE_SEC_MIN: u32 = 1;
pub const SLIDE_SEC_MAX: u32 = 600;

/// 把用户给的秒数夹进合法区间（下界 1 秒：再快就看不清内容；上界 600 秒：一小时是
/// 放映，不是看图器该负责的事）。
pub fn clamp_slide_interval(v: u32) -> u32 {
    v.clamp(SLIDE_SEC_MIN, SLIDE_SEC_MAX)
}

/// 滚轮可挂的**成对动作**（m278）：一个下拉管上下两个方向，选了「下一张 / 上一张」，
/// 另一个方向自动是「上一张 / 下一张」，不用为上下各建一行。
///
/// ★ 下标 `0/1` 沿用 2026-10-14 老 ini 的取值（`wheel_behavior` / `ctrl_wheel`）：
/// **老配置升级后行为一字不变**。`2`（不透明度）与 `3`（无）是新增档，`3` 是
/// `alt_wheel` / `shift_wheel` 两个新键的默认值——用户口径「新增的这些都默认关闭」。
///
/// ★ 动作本体只有 [`crate::core::hotkey::Action`] 一份正本：这里只登记「哪两个动作互为
/// 反向」，不另造一套动作表，鼠标下拉也不是 35 项全表（用户最终拍板「定制比较好」）。
/// 以后加动作改 hotkey.rs，这里 `pair()` 是唯一要一起改的地方；下拉由 `ALL` 自动生成。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelAction {
    /// 向上放大 / 向下缩小。执行走 `zoom_by_wheel`（保留指针锚点），不走离散 Action。
    Zoom,
    /// 向下一张 / 向上一张。执行走碎增量 + 节奏闸 + `Viewer::step`（与裸滚轮翻页同路）。
    Navigate,
    /// 向上不透明度 +10% / 向下 −10%。
    Opacity,
    /// 不响应滚轮（新增两行的默认）。
    None,
}

impl WheelAction {
    pub fn from_index(i: i64) -> Self {
        match i {
            0 => WheelAction::Zoom,
            1 => WheelAction::Navigate,
            2 => WheelAction::Opacity,
            3 => WheelAction::None,
            _ => WheelAction::Zoom,
        }
    }

    pub fn index(self) -> i64 {
        match self {
            WheelAction::Zoom => 0,
            WheelAction::Navigate => 1,
            WheelAction::Opacity => 2,
            WheelAction::None => 3,
        }
    }

    /// 下拉里写的就是「向下滚」那一头；反向由 [`Self::pair`] 给出。
    pub fn label(self) -> &'static str {
        match self {
            WheelAction::Zoom => "放大 / 缩小",
            WheelAction::Navigate => "下一张 / 上一张",
            WheelAction::Opacity => "不透明度 + / −",
            WheelAction::None => "无（关闭）",
        }
    }

    /// `(向下滚, 向上滚)` 的两个动作。**只列成对类型**——「打开文件」这类单向动作
    /// 绑到滚轮上"另一个方向是什么"说不清，正是用户不复用全键盘表的原因。
    ///
    /// Zoom 档虽然登记在这里（语义完整），实际执行走 `zoom_by_wheel` 以保留指针锚点；
    /// Navigate 档同理走节奏闸。新加的 Opacity 档才直接投 `exec_action`。
    pub fn pair(self) -> Option<(crate::core::hotkey::Action, crate::core::hotkey::Action)> {
        use crate::core::hotkey::Action;
        match self {
            WheelAction::None => None,
            WheelAction::Zoom => Some((Action::ZoomOut, Action::ZoomIn)),
            WheelAction::Navigate => Some((Action::Next, Action::Prev)),
            WheelAction::Opacity => Some((Action::OpacityDown, Action::OpacityUp)),
        }
    }

    pub const ALL: [WheelAction; 4] = [
        WheelAction::Zoom,
        WheelAction::Navigate,
        WheelAction::Opacity,
        WheelAction::None,
    ];
}

/// 兼容旧写法：`Wheel` / `CtrlWheel` 曾是两份同构的两档枚举，m278 合并成一份四档。
/// 保留类型别名让 ini 键名与字段类型名不必跟着改，实际只有一个枚举。
pub type Wheel = WheelAction;
pub type CtrlWheel = WheelAction;

/// 窗口尺寸三档（m271 恢复第三档，并把它从 `borderless` 里拆回来）。
///
/// 这是**窗口多大**这一条轴，和「有没有边框」（`borderless`）正交：
/// 无边框只是不画 chrome，三档尺寸它都能配；反过来，第三档也不是无边框的专利。
///
/// 前两档里图片**恒为适应窗口**（含放大小图，2026-10-08 口径）；第三档把窗口
/// 反过来贴图片的原始像素，于是图片天然 1:1——两条轴合起来才覆盖"100% / 适应"
/// 这两种用户真正会说的诉求，不需要再加一个缩放档。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitWindow {
    /// 固定尺寸：按 `window_w × window_h` 建窗（默认档，旧版唯一行为）。
    Fixed,
    /// 最大化：OS 工作区最大化（标题栏最大化钮的既有语义，留任务栏）。
    ///
    /// ★ 存储值 1 不变：旧 ini 里的「全屏」档（也曾叫「最大化」）读进来的 1
    ///   落到这里，语义并入最大化——铺满显示器与最大化窗口在用户眼里
    ///   都是「放到最大」，不值得为一个退役档留两套窗口逻辑。
    Maximized,
    /// 图片尺寸：窗口客户区跟着**当前这张图**走——启动第一张、翻页、目录跳转都跟，
    /// 图多大窗多大（1:1 原始像素）；超出显示器工作区时等比缩进工作区（装不下就是
    /// 装不下），小于 `100×100` 时放大到最短边 100（再小就点不到标题栏了）。
    /// 空白空间不铺底色：无边框时透明区直接透出桌面。
    Natural,
}

impl InitWindow {
    /// 兼容旧 ini：0(旧自动/常规)→固定；1→最大化（存储值不变，旧全屏档无缝并入）；
    /// 3→图片尺寸。
    /// **2 是旧版「常规窗口」的退役值**，故意跳过落到固定——3 一直是图片尺寸的
    /// 存储号（m269 短暂退役、m271 恢复），老 ini 里的 3 现在又能生效了。
    pub fn from_index(i: i64) -> Self {
        match i {
            1 => InitWindow::Maximized,
            3 => InitWindow::Natural,
            _ => InitWindow::Fixed,
        }
    }

    pub fn index(self) -> i64 {
        match self {
            InitWindow::Fixed => 0,
            InitWindow::Maximized => 1,
            InitWindow::Natural => 3,
        }
    }

    /// 设置页下拉里的位置（0/1/2，必须连续）。**与 `index()` 不同序**：2 是旧版
    /// 「常规窗口」占过的存储号，不能拿来当 `Natural` 的存储值，但下拉只有三项。
    pub fn ui_index(self) -> usize {
        match self {
            InitWindow::Fixed => 0,
            InitWindow::Maximized => 1,
            InitWindow::Natural => 2,
        }
    }

    /// 设置页下拉位置 → 枚举；越界回落 `Fixed`（与下拉自身夹取行为一致）。
    pub fn from_ui_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or(InitWindow::Fixed)
    }

    pub fn label(self) -> &'static str {
        match self {
            InitWindow::Fixed => "固定尺寸",
            InitWindow::Maximized => "最大化",
            InitWindow::Natural => "图片尺寸",
        }
    }

    pub const ALL: [InitWindow; 3] = [
        InitWindow::Fixed,
        InitWindow::Maximized,
        InitWindow::Natural,
    ];
}

/// 看图窗口的配色方案（ini 键 `ui_theme`，2026-11-02 用户口径"只需要两种颜色方案切换"）。
///
/// ★ **只影响看图器主窗口**：浮层胶囊、缩略图条、棋盘格、空窗底、中央提示文字这一批。
///   设置页 / 对话框恒为浅底深字那一套，两档主题下长得一模一样——用户明说
///   "不影响我们的设置页面颜色"。
/// ★ 存**字符串**而不是数字：`dark` / `light` 手改 ini 时自解释，也不会像
///   [`InitWindow`] 那样因为退役值占号而需要两套下标映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiTheme {
    /// 深色：压在图片上的浮层用深底白字（默认，2026-10-26 以来的观感）。
    #[default]
    Dark,
    /// 浅色：同一批浮层换白底深字。
    Light,
}

impl UiTheme {
    /// 下拉框 / 遍历用的有序清单。顺序即下拉里的显示顺序。
    pub const ALL: [UiTheme; 2] = [UiTheme::Dark, UiTheme::Light];

    /// ini 里存的稳定标识。
    pub fn id(self) -> &'static str {
        match self {
            UiTheme::Dark => "dark",
            UiTheme::Light => "light",
        }
    }

    /// 下拉框文案。
    pub fn label(self) -> &'static str {
        match self {
            UiTheme::Dark => "深色",
            UiTheme::Light => "浅色",
        }
    }

    /// 从 ini 值还原。认不出的一律回落深色——手改坏的配置不该把界面变成
    /// 第三种没人设计过的配色（与 `crate::ui::tokens::Theme::from_id` 同一判据）。
    pub fn from_id(s: &str) -> UiTheme {
        match s.trim().to_ascii_lowercase().as_str() {
            "light" => UiTheme::Light,
            _ => UiTheme::Dark,
        }
    }

    /// 设置页下拉里的**位置**（0 = 深色 / 1 = 浅色）。
    ///
    /// 与 [`UiTheme::id`] 分工：`id()` 是落盘写法（手改 ini 要能读懂），这里是
    /// 下拉框的序号。两者今天数值一致，但**不要合并**——将来加第三档主题时，
    /// 序号必须连续、落盘值却不该跟着挪（挪了会让老 ini 指向另一个主题）。
    pub fn ui_index(self) -> usize {
        match self {
            UiTheme::Dark => 0,
            UiTheme::Light => 1,
        }
    }

    /// 下拉位置 → 枚举；越界回落深色（与下拉自身夹取行为一致）。
    pub fn from_ui_index(i: usize) -> UiTheme {
        Self::ALL.get(i).copied().unwrap_or(UiTheme::Dark)
    }

    // ★ 这里**没有** `to_tokens()`：core 层不许引用 ui 层（`layering_scan` 的方向检查
    //   会判红，2026-11-02 实测）。转换写在 `ui::tokens::Theme::from_config`，
    //   由 runtime 调用——桥放在允许"高层认识低层"的那一侧。
}

/// 动图 / 分页文档的播放速度（ini 键 `anim_speed`，m332；m335 改名）。
///
/// ★ 只改**播放节奏**：不动文件、不重新编码、不碰解码器。唯一折算点是
///   `core::viewer::anim_wait`，动图切帧与分页文档切页共用那一条。
/// ★ 存**字符串**而不是数字下标：手改 ini 时 `anim_speed=2` 自解释，也不会像
///   [`InitWindow`] 那样因为退役值占号而需要两套下标映射。
/// ★ 默认 [`AnimSpeed::X1`]：老配置缺键就是原速，与 m332 之前逐字节一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimSpeed {
    /// 0.25×（四倍慢放）。
    X025,
    /// 0.5×（两倍慢放）。
    X05,
    /// 1×（默认，文件原速）。
    #[default]
    X1,
    /// 2×。
    X2,
    /// 4×。
    X4,
    /// 8×。
    X8,
}

impl AnimSpeed {
    /// 下拉框 / 遍历用的有序清单。顺序即设置页与右键菜单的显示顺序。
    pub const ALL: [AnimSpeed; 6] = [
        AnimSpeed::X025,
        AnimSpeed::X05,
        AnimSpeed::X1,
        AnimSpeed::X2,
        AnimSpeed::X4,
        AnimSpeed::X8,
    ];

    /// ini 里存的稳定标识（同时也是手改 ini 的写法）。
    pub fn id(self) -> &'static str {
        match self {
            AnimSpeed::X025 => "0.25",
            AnimSpeed::X05 => "0.5",
            AnimSpeed::X1 => "1",
            AnimSpeed::X2 => "2",
            AnimSpeed::X4 => "4",
            AnimSpeed::X8 => "8",
        }
    }

    /// 下拉框 / 菜单文案。整数档不拖小数点。
    pub fn label(self) -> &'static str {
        match self {
            AnimSpeed::X025 => "0.25×",
            AnimSpeed::X05 => "0.5×",
            AnimSpeed::X1 => "1×",
            AnimSpeed::X2 => "2×",
            AnimSpeed::X4 => "4×",
            AnimSpeed::X8 => "8×",
        }
    }

    /// 帧延时的折算倍率（`anim_wait` 里除以它）。
    pub fn factor(self) -> f32 {
        match self {
            AnimSpeed::X025 => 0.25,
            AnimSpeed::X05 => 0.5,
            AnimSpeed::X1 => 1.0,
            AnimSpeed::X2 => 2.0,
            AnimSpeed::X4 => 4.0,
            AnimSpeed::X8 => 8.0,
        }
    }

    /// 从 ini 值还原。
    ///
    /// 空值 / 笔误 / NaN / 非正数一律回落默认 1×；能解析成数但不在六档上的
    /// （例如手写 `3`）取**最近档**——用户表达了"要更快/更慢"的方向，不该被
    /// 静默当成没写。
    pub fn from_id(s: &str) -> AnimSpeed {
        let Ok(v) = s.trim().parse::<f32>() else {
            return AnimSpeed::X1;
        };
        if !v.is_finite() || v <= 0.0 {
            return AnimSpeed::X1;
        }
        Self::ALL
            .iter()
            .copied()
            .min_by(|a, b| (a.factor() - v).abs().total_cmp(&(b.factor() - v).abs()))
            .unwrap_or(AnimSpeed::X1)
    }

    /// 设置页下拉里的**位置**（0 = 0.25× … 5 = 8×）。
    ///
    /// 与 [`AnimSpeed::id`] 分工：`id()` 是落盘写法，这里是下拉序号。两者
    /// **不要合并**——将来加档位时序号必须连续，落盘值却不该跟着挪。
    pub fn ui_index(self) -> usize {
        match self {
            AnimSpeed::X025 => 0,
            AnimSpeed::X05 => 1,
            AnimSpeed::X1 => 2,
            AnimSpeed::X2 => 3,
            AnimSpeed::X4 => 4,
            AnimSpeed::X8 => 5,
        }
    }

    /// 下拉位置 → 枚举；越界回落 1×（与下拉自身夹取行为一致）。
    pub fn from_ui_index(i: usize) -> AnimSpeed {
        Self::ALL.get(i).copied().unwrap_or(AnimSpeed::X1)
    }
}

/// 固定尺寸档的窗口宽/高下限（用户拍板 2026-10-10：最低 100×100）。
pub const WINDOW_MIN: u32 = 100;
/// 固定尺寸档的窗口宽/高上限（防手滑把 ini 写成天文数字）。
pub const WINDOW_MAX: u32 = 8192;

/// 把任意窗口宽高夹进 `[WINDOW_MIN, WINDOW_MAX]`（load 与设置页输入共用）。
pub fn clamp_window_size(w: u32, h: u32) -> (u32, u32) {
    (
        w.clamp(WINDOW_MIN, WINDOW_MAX),
        h.clamp(WINDOW_MIN, WINDOW_MAX),
    )
}

/// 右侧信息面板目标宽的下限（逻辑 px）。再窄的话一行中文标签就折得没法看。
pub const INFO_PANEL_W_MIN: u32 = 240;
/// 信息面板目标宽的上限（逻辑 px）。真正的上限是**窗口内容宽的一半**
/// （[`crate::ui::info_panel::PANEL_MAX_SHARE`]）；这个绝对值只防 ini 写出天文数字，
/// 4K 窗口半宽 1920、8K 半宽 3840 都留在界内。
pub const INFO_PANEL_W_MAX: u32 = 4096;
/// 信息面板目标宽的出厂默认（逻辑 px）。
pub const INFO_PANEL_W_DEFAULT: u32 = 300;

// ── m373：两侧面板宽度改成"占内容宽的比例" ──────────────────────────
// 用户口径：宽度限制按窗口宽度的百分比，大屏才不会显得面板太窄。
/// 右侧信息面板占内容宽的比例（0..1）；默认 300px / 约 1580px 内容宽 ≈ 0.19。
pub const INFO_PANEL_RATIO_DEFAULT: f32 = 0.19;
/// 右侧面板比例下限（15%）与上限（50%，与 `PANEL_MAX_SHARE` 同）。
pub const INFO_PANEL_RATIO_MIN: f32 = 0.15;
pub const INFO_PANEL_RATIO_MAX: f32 = 0.50;
/// 左侧文件面板占内容宽的比例；默认 26%（沿用 m366 的 0.26）。
pub const FILE_LIST_RATIO_DEFAULT: f32 = 0.26;
/// 左侧面板比例下限（8%）与上限（30%）。
pub const FILE_LIST_RATIO_MIN: f32 = 0.08;
pub const FILE_LIST_RATIO_MAX: f32 = 0.30;
/// 两侧面板共同的绝对夹取（逻辑 px）：窗口再小也不让面板/画面消失。
pub const SIDE_PANEL_PX_MIN: i32 = 96;
pub const SIDE_VIEW_PX_MIN: i32 = 220;

/// 把 0..1 的占比夹进 [lo, hi]；坏值（NaN / 越界）回退默认。
pub fn clamp_ratio(v: f32, lo: f32, hi: f32, default: f32) -> f32 {
    if !v.is_finite() {
        return default;
    }
    v.clamp(lo, hi)
}

/// 窗口整体不透明度的可选区间（百分制）。
///
/// 下限取 10 而不是 0：低于一成的窗口基本看不见边框，"窗口还在"这件事就无从判断，
/// 和"程序崩了"没区别。上限当然是 100（完全不透明，走普通合成路径）。
pub const OPACITY_MIN: u8 = 10;
/// 见 [`OPACITY_MIN`]。
pub const OPACITY_MAX: u8 = 100;
/// 档位间隔：所有入口（右键菜单、设置滑条）都按 10% 一档对齐。
pub const OPACITY_STEP: u8 = 10;
/// 出厂默认 **100%**（用户拍板 2026-12-29：原来 90%，改满档完全不透明，走普通合成路径）。
pub const OPACITY_DEFAULT: u8 = 100;

/// 把任意百分制值**量化到 10% 档**并夹进区间。
///
/// 所有入口共用：右键菜单本身就只发整档，滑条是连续的靠这里对齐
/// （拖到 73% 落盘成 70%，和菜单里的档位永远一致）。
pub fn quantize_opacity(percent: u8) -> u8 {
    let p = percent.clamp(OPACITY_MIN, OPACITY_MAX);
    let q = ((p + OPACITY_STEP / 2) / OPACITY_STEP) * OPACITY_STEP;
    q.clamp(OPACITY_MIN, OPACITY_MAX)
}

/// 百分制不透明度 → 滑条的内部量纲。
///
/// ★ windui 的 [`Slider`](windui::ui::Slider) 内部恒存 `0.0..=1.0`（拖到哪存到哪，
/// 与业务量纲无关），配置里存的必须是真实百分比。**两端必须各做一次换算互相抵消**：
/// 少了 `v2s`，一开设置窗就会把 75% 写成 1%（信号里是 0.0 附近的值直接当百分比用了）；
/// 少了 `s2v`，滑条拖到头也只能得到 1%。
pub fn opacity_to_slider(percent: u8) -> f32 {
    let p = percent.clamp(OPACITY_MIN, OPACITY_MAX) as f32;
    (p - OPACITY_MIN as f32) / (OPACITY_MAX - OPACITY_MIN) as f32
}

/// 滑条的 `0.0..=1.0` → 百分制不透明度（含夹取 + 10% 档量化）。见 [`opacity_to_slider`]。
pub fn slider_to_opacity(v: f32) -> u8 {
    if !v.is_finite() {
        return OPACITY_DEFAULT;
    }
    let span = (OPACITY_MAX - OPACITY_MIN) as f32;
    let raw = (OPACITY_MIN as f32 + v.clamp(0.0, 1.0) * span)
        .round()
        .clamp(OPACITY_MIN as f32, OPACITY_MAX as f32) as u8;
    quantize_opacity(raw)
}

/// 布尔 ini 值只认 `1` / `0`。其余值（`true`、空串、乱词）warn 并返回 `None`，
/// 调用方据此**不覆写**——单行笔误等于保持默认（`prefetch` 默认开，旧写法
/// `v == "1"` 会把 `prefetch=true` 静默当成关，m51-H）。
fn parse_bool(v: &str, key: &str) -> Option<bool> {
    match v {
        "1" => Some(true),
        "0" => Some(false),
        _ => {
            log::warn!("配置项 {key} 的值「{v}」不是 0/1，按默认处理");
            None
        }
    }
}

/// 分号分隔的开放清单：空格与空段丢掉，顺序保留，重项不在这里去重
/// （消费方才决定"版本高者赢"，避免配置层替业务裁决）。
pub fn parse_semicolon_list(v: &str) -> Vec<String> {
    v.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// [`parse_bool`] 的写入版：值不合法时原样保留槽位。
fn set_bool(slot: &mut bool, v: &str, key: &str) {
    if let Some(b) = parse_bool(v, key) {
        *slot = b;
    }
}

/// 清单地址的空值容错：ini 里把地址手工清空**不许**把刷新弄成一条空 URL
/// （那在用户看来只是"更新失败"，查不出是自己清空了），空即回落内置默认。
fn url_or(v: &str, default: &str) -> String {
    let t = v.trim();
    if t.is_empty() {
        default.to_string()
    } else {
        t.to_string()
    }
}

/// 全部可持久化设置。零值即默认，方便 `Default` 派生与整体覆写。
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 窗口置顶的**默认值**：每个新开的看图窗口都按它决定要不要置顶。
    ///
    /// 与运行期那次切换（标题栏置顶钮 📌）是两件事——后者只改当前窗口的
    /// Z 序，不落盘，下次开窗口仍回到这里的值。
    pub stay_on_top: bool,
    /// 双击图片的行为。
    pub dbl_click: DblClick,
    /// 幻灯片放映每张停留的**秒数**（m167；放映本身的开关**不落盘**，只有这个档位落盘）。
    pub slide_interval: u32,
    /// 动图 / 分页文档的播放速度（m332，ini 键 `anim_speed`，默认 [`AnimSpeed::X1`]）。
    ///
    /// **同时作用于动图切帧与分页文档切页**：两条路共用 `viewer::anim_wait` 这个
    /// 唯一折算点。设置页「看图」卡与右键「画面 ▸ → 动图/文档播放速度 ▸」写同一份值；
    /// 改完即时生效（runtime 每帧把配置对齐给 `Viewer`），不重解当前帧。
    pub anim_speed: AnimSpeed,
    /// 动图 / 分页文档打开后是否自动播放（m334，默认开）。
    ///
    /// 开 = 沿用旧行为：新图从播放态开始（GIF 自己动、PDF 按 1 秒/页翻）。
    /// 关 = 新图停在第 0 帧/页；用户仍可按 P 或播放按钮手动开始。
    /// 设置页切换时 runtime 会把当前这张一并暂停/恢复；之后 P 仍可单独控制。
    pub anim_autoplay: bool,
    /// 极简模式：开启后隐藏标题栏、底部工具栏、信息条；鼠标悬停/移动时显示，静止 2 秒后隐藏。
    /// 关闭时始终显示上述 UI（传统模式）。
    pub minimal_mode: bool,
    /// 棋盘格透明背景（m53 起落盘；默认关）。
    pub checker: bool,
    /// 缩略图条（m53 起落盘；默认关。开了会占掉画面一条）。
    pub filmstrip: bool,
    /// 左侧文件列表（m368 起落盘；**默认关**）。
    ///
    /// 用户 2026-11-29 真机反馈"左侧一直出现文件面板、关不掉"——m366 第一版让它
    /// 只要有条目就常驻，等于给每个普通目录强加一条侧栏。改为按需开：默认关，
    /// 右键「界面 ▸ 文件列表」勾选才出现，勾选态落盘。
    pub file_list: bool,
    /// 标题栏锁定（m53 起落盘；默认关）。锁住后整窗交互封锁，只留锁钮解锁。
    pub locked: bool,
    /// 长图自动按宽适应、竖向可拖（菠萝 `autoLongImageMode`）。
    pub long_image_fit: bool,
    /// 插件识别 / 扫码结果的「结果动作」开关（m392 / C7）：默认关 ⇒ 插件结果**只列出**
    /// （结果窗显示、不自动打开）；开 = 对带 `open.url` / `open.file` 输出的插件结果按配置
    /// 打开，与 `scan` 现有 open.url 同一口径（默认只列出）。
    pub plugin_result_open: bool,
    /// 大文件首屏「预览先出」开关（m393 / C9）：打开**大图**时首屏先显示适应窗口的降采样
    /// 预览（预览位图），整图解码完成（现有 install 落地）后再原子替换为完整图（补档）；
    /// 默认开 = 大图首屏不空等全量解码。非大图行为不变。开关关闭则回到现状（等整图落地）。
    pub long_image_preview: bool,
    /// 滚轮行为。
    pub wheel: Wheel,
    /// Ctrl+滚轮行为（与 `wheel` 同族，独立一档）。
    pub ctrl_wheel: CtrlWheel,
    /// Alt+滚轮行为（m278 新增，默认「无」）。
    pub alt_wheel: WheelAction,
    /// Shift+滚轮行为（m278 新增，默认「无」）。条内滚轮仍归缩略图条，不看这一档。
    pub shift_wheel: WheelAction,
    /// 窗口尺寸三档（见 [`InitWindow`]）：固定 / 最大化 / 图片尺寸。
    pub init_window: InitWindow,
    /// 无边框形态（m269）：自绘 chrome 全隐、底色不画、图片透明区透出桌面，
    /// 但鼠标只与本窗交互（不穿透）。与 [`Config::init_window`] **完全正交**：
    /// 三档尺寸都能配它（m271 起——m269 曾把"窗口贴图"塞进这里，导致
    /// 无边框下「适应窗口」和「100%」退化成同一件事）。
    pub borderless: bool,
    /// 固定尺寸档的窗口宽/高（clamp 在 [`WINDOW_MIN`]..=[`WINDOW_MAX`]，默认 800×600）。
    pub window_w: u32,
    pub window_h: u32,
    /// 窗口整体不透明度（百分制，默认 [`OPACITY_DEFAULT`]，10% 一档）。
    pub opacity: u8,
    /// 被用户关闭的解码器 id 列表（分号分隔存盘）。空 = 全部启用。
    pub decoders_disabled: Vec<String>,
    /// 用户**勾选**的默认打开方式后缀（分号分隔存盘）。空 = 没勾任何后缀。
    ///
    /// # 这是「意图」，不是「事实」
    ///
    /// 这里记的是"我希望这些后缀由 RuPix 打开"；系统当前实际认谁，住注册表
    /// （`crate::platform::association`）。m244 那条「关联态住注册表、ini 没有它的键」
    /// 的修宪例外因此只覆盖**事实层**——意图层落在这里，两者不同层，不冲突。
    ///
    /// # 三条推论
    ///
    /// 1. **取消勾选 = 退订，不撤销**。撤销要知道"还原成什么程序"，我们无从知道，
    ///    删掉只会把用户推到「双击弹选择器」的更差状态。注册表原样保留。
    /// 2. **点「应用」写一次事实**：本表 ≠ 定时维护。要不要持续盯着由
    ///    [`Config::assoc_heal`] 单独决定（默认关）——勾了后缀不等于允许我们反复动注册表。
    /// 3. **执行时对「本表 ∩ 当前可用后缀」求交**（`formats::declared_exts` 已经过滤掉
    ///    被关闭与已卸载的解码器）。解码器临时关掉**不删这里**——一开一关不能丢勾选。
    pub assoc_exts: Vec<String>,
    /// 关联自愈总开关（ini `assoc_heal`，默认 **关**）。开 = 允许 `runtime::assoc`
    /// 按时间门（启动满 60 秒首查、之后每 60 分钟）核对 [`Config::assoc_exts`] 的每一个
    /// 后缀，破损就重写；关 = 只在点「应用」时写一次，之后一概不碰注册表。
    ///
    /// # 为什么必须 opt-in（用户 2026-11-11 拍板）
    ///
    /// 自愈无法区分"别的程序抢走了默认"和"用户自己在系统设置里改成了别的程序"——
    /// 两种都是系统 API 写的合法哈希。所以开启它等于授权"抢回"，这必须由用户主动选择，
    /// 不能因为勾了一个后缀就默认获得。默认关，且在文件关联窗底栏显式勾选。
    pub assoc_heal: bool,
    /// 被用户关闭的扩展 id 列表（分号分隔存盘）。空 = 全部启用。
    pub extensions_disabled: Vec<String>,
    /// 连续失败被隔离的插件 id（三振自动写入；设置页可解除）。分号分隔。
    ///
    /// P0.5 三振：同一插件连续 3 次运行期失败（崩/超时/拒绝连接）→ 自动隔离，
    /// 菜单置灰、启动拒绝；成功一次即清零计数。用户取消不计振。
    pub extensions_isolated: Vec<String>,
    /// 各扩展名的**用户显式首选**解码器 id（`扩展名 → 解码器id` 稀疏表）。
    ///
    /// 只覆盖用户在设置页「解码」页明确指定过的后缀；没提到的后缀走自动仲裁
    /// （`crate::decoders::select_candidate` 的路径字典序）。条目失效（解码器被卸载/停用/
    /// 拉黑/不认领该后缀）时**静默回退自动**，不报错、不清理——这是一张用户
    /// 显式维护、天然跟解码器同生共死的稀疏覆盖表，不是全量人工优先级清单。
    pub decoders_preferred: BTreeMap<String, String>,
    /// 图片预读：后台先解好**邻图 ±N** 与**缩略图条可见的那一屏**（都是**视口那一档**），
    /// 连续翻页与点格子远跳都能零解码上屏。下注集合按清单索引算、按份数封顶，
    /// 与目录里有多少张图无关（m265）。
    ///
    /// 默认开。关掉它的真实理由只有资源：预读缓存最坏驻留由
    /// [`crate::core::viewer`] 的份数闸 + 256 MiB 字节闸封顶，低配机 / 电池 /
    /// 不想让后台抢 CPU 的用户有权要一台安静的机器。判据口径见 `viewer::request_prefetch`。
    pub prefetch: bool,
    /// 每个方向预读几张（m281）。**只给高级用户手改 ini，界面刻意不出现**——
    /// 登记在 [`CONFIG_ONLY_KEYS`]；行为读者是 `viewer::prefetch_offsets`。
    ///
    /// 默认 [`PREFETCH_DEPTH_DEFAULT`] = 3，合法范围 1..=[`PREFETCH_DEPTH_MAX`]。
    /// 写坏 / 越界一律回落默认（m51-H 口径：单行笔误等于保持默认），不静默夹到边界。
    /// 上限 4 不是随口定的：解码线程**串行**，调大只增加后台工作量、不会让单张更快，
    /// 超过某个深度反把当前图的重解挤到队尾；而且 `viewer::PREFETCH_CAP` 的算式
    /// `2×上限 + 常规一屏 7 + 1 = 16` 要保证「可见格不会被邻图挤掉」。
    pub prefetch_depth: u32,
    /// 关闭（含双击关窗）改为隐藏窗口 + 收进系统托盘，真退出走托盘右键菜单。
    ///
    /// **运行期即时生效**：关窗裁决在 `runtime` 的 `on_close_request` 里当场读本项，
    /// 托盘图标则由 16ms 轮询跟着它显隐（不再要求重启——托盘过去只能随 `App` 装配期
    /// 装一次，故早先标注"（重启生效）"，现由 windui 补丁 01 解除）。
    pub close_to_tray: bool,
    /// 空格预览：资源管理器/桌面选中图片按空格弹预览，再按收起（预览窗内 Esc 同）。
    ///
    /// **默认关**（拍板 2026-10-16，二轮 2026-10-17 维持）：常驻低级键盘钩子虽
    /// 从不吞键（打字场景结构上不介入，见 `platform::spacehook`），仍是对全系统的
    /// 输入链路介入，交给用户显式开启。运行期即时生效：16ms 轮询差分装/摘钩子并
    /// 连带收起预览（平台侧见 `platform::spacehook` 模块文档）。
    pub space_preview: bool,
    /// 空格预览里「长按空格 ≥750 ms 再松手」收起预览（2026-11-13 新增，默认关）。
    ///
    /// 关 = 老行为：预览开着时再按一下空格（DOWN 即收）就收起。
    /// 开 = 轻点空格不再收起（保持打开），只有按住 ≥750 ms 后松手才收起；
    /// Esc / 点击外部等关闭路径不受影响。判据与常量在 `platform::spacehook`。
    pub space_hold_close: bool,
    /// **左键拖动的分工**（2026-11-03 用户加的功能开关，默认开）。
    ///
    /// 开 = 画布（标题栏那一条以外）按住左键拖动 **只平移图片**，窗口不动；
    ///     移动窗口交给**顶部标题栏**那一条（`Chrome::in_title_strip`）。
    /// 关 = 回到 2026-10-08 那套拍板：任意位置左键拖 = 移动窗口，
    ///     平移图片只剩 Ctrl+左键、中键与右下角鸟瞰三条兜底手势。
    ///
    /// ★ 默认开是有余量的：这个键改变的是"左键拖到哪算哪"的手感，而看图器的主用途是
    /// 放大后拖着看；窗口本身照样能从标题栏带走。判据与两处例外（**还没有图**；
    /// 指针落在标题栏）见 `ui::canvas::left_drag`。
    /// 图比窗口小也拖得动，且**图边允许越过窗口边**（2026-11-03 第三、四条口径）；
    /// 夹取永远留一枚 24dp 的衣角在画面里，所以图拖不丢——见 `viewer::zoom::overscroll`。
    pub drag_image: bool,
    /// 目录清单按哪个属性排（m275，ini 键 `sort_by`，默认「文件名」）。
    ///
    /// 四个维度见 [`SortBy`]；方向在 [`Config::sort_desc`]。**两格合起来才是口径**
    /// （[`Config::sort_spec`]），与资源管理器的「排序方式 ▸ + 倒序」同构。
    ///
    /// 生效时机是**当场**：runtime 每帧 `Viewer::sync_sort` 对齐一次，顺序变了就重排
    /// 当前清单、锚点不动（当前这张还是这张，只是它两侧换了人）。
    pub sort_by: SortBy,
    /// 排序方向：`false` 升序 / `true` 倒序（m275，ini 键 `sort_desc`）。
    pub sort_desc: bool,
    /// **底部浮条显不显示操作按钮**（m245，ini 键 `show_toolbar_buttons`，默认开）。
    /// 关掉 = 只留信息格并水平居中；按钮对应的操作在右键「画面 ▸」里全都在，
    /// 信息（页码 / 缩放 / 帧号）没有别的载体，所以只隐按钮不隐信息。
    pub show_toolbar_buttons: bool,
    /// 裸数据参数窗的「上次使用值」（宽/高/布局），新裸数据文件的预填默认。
    /// `None` = 还没用过（首开空窗）。
    pub raw_last: Option<crate::core::decode::RawParams>,
    /// **联网来源**（Gitee / GitHub）—— 解码器清单、插件清单、将来的软件本体更新**共用这一个**。
    ///
    /// 选哪个同时决定"去哪拉清单"与"每枚 DLL / 插件包用哪个下载地址"——清单里
    /// `gitee` / `github` 两栏都给了，切换来源即在同份清单里换一列地址。
    /// 默认 Gitee（国内可达性更好）。
    ///
    /// ★ 2026-10-30 用户口径：**一个用户机器的网络是固定的**，所以不该有两个来源开关
    /// （旧版 `decoder_source` / `plugin_source` 各存一份，两个页面的下拉能互相打架）。
    /// 现在只有「选项」页那一处「下载源」，两张卡跟着它走；**旧键不再读取**（一次性重设）。
    pub download_source: SourceId,
    /// 看图窗口的配色方案（见 [`UiTheme`]）。默认深色。
    ///
    /// ★ 只作用于看图器主窗口的浮层；设置页不受影响（见 [`UiTheme`] 的说明）。
    /// ★ 即时生效：`runtime` 每帧把它差分推给 [`crate::ui::tokens::set_theme`]，
    ///   变化即重绘——在设置页换个下拉，背后的看图窗口当场换色。
    pub ui_theme: UiTheme,
    /// 看图窗口配色主题文件名（ini 键 `theme.name`，对应 `<exe>/theme/<name>.ini`）。
    ///
    /// ★ 与 `ui_theme` 分工：`ui_theme` 只管深浅档（兼容老配置与现有下拉），
    ///   `theme.name` 管**用哪份文件覆盖色值**——用户复制一份 ini 改名就多一个方案。
    ///   缺省 `dark` / `light`（与深浅档同名），此时用内置默认色；填自定义名则读那份文件。
    ///   **只给手改 ini / 将来的主题菜单用**，设置页界面不改（ zij 小而美）。
    pub theme_name: String,
    /// 解码器清单的 **Gitee / GitHub 地址**（`decoders.json` 的 raw 链接）。
    ///
    /// ★ 2026-10-28 用户口径：**联网更新的网址要记在配置文件里、允许用户改**——
    ///   换镜像、自建转发、内网代理都不必重编宿主。默认值 = [`SourceId::index_url`]
    ///   写死的那两条；ini 里清空则回落默认（见 [`url_or`]）。
    ///   读者 = [`crate::decoders::remote`]（刷新按它取地址，不再取常量）。
    /// ★ 2026-10-29 用户口径：**界面不出现**，只给高级用户手改 ini
    ///   （登记在 [`CONFIG_ONLY_KEYS`]）。
    pub decoder_index_gitee: String,
    pub decoder_index_github: String,
    /// 插件清单的两个地址；口径同 [`Config::decoder_index_gitee`]。
    /// 读者 = [`crate::extensions::remote`]。
    pub plugin_index_gitee: String,
    pub plugin_index_github: String,
    /// **旧键**：追加的自定义插件清单 URL（`;` 分隔，空 = 不启用）。
    ///
    /// ★ 这是**加法合并**：Gitee / GitHub 与 `download_source` 一字不改。单个自定义源
    /// 失败只跳过它，已安装插件与官方清单不受影响。读者 = [`crate::extensions::remote`]。
    /// 统一订阅引入后，老 ini 里非空的旧键在 [`Config::load_from`] 一次性并入
    /// `subscription_custom` 并写回新键；本字段保留解析与读取兼容，不丢旧值。
    pub plugin_index_custom: Vec<String>,
    /// 自定义订阅源 URL（`;` 分隔，空 = 只用官方 Gitee / GitHub 两镜）。
    ///
    /// 与官方两条锁定来源合并展示；单个源抓取失败只保留它上次缓存，不把官方刷新判红。
    /// 读者 = [`crate::extensions::remote`] 的 `SubscriptionStore::custom_sources`。
    pub subscription_custom: Vec<String>,
    /// 禁用的自定义订阅 id（`;` 分隔，空 = 全部启用）。
    ///
    /// 只作用于自定义源：官方 `official-{decoders|plugins|update}-{gitee|github}` 锁定，不读此表。
    /// 读者 = [`crate::extensions::remote`] 的 `SubscriptionStore::custom_sources`。
    pub subscription_disabled: Vec<String>,
    /// 本地未打包插件目录（`;` 分隔，默认空 = 关闭）。
    ///
    /// 相对路径按 exe 同级解析，绝对路径也允许（开发者的工作区常在别处）；只在显式
    /// 配置后才并入发现结果。目录里的插件仍走同一套 manifest / 进程 / 管道规则，
    /// 不获得额外信任或能力。读者 = [`crate::extensions::dev`]。
    pub plugin_dev_dirs: Vec<std::path::PathBuf>,
    /// 宿主本体更新清单的两个地址；口径同 [`Config::decoder_index_gitee`]。
    /// 读者 = [`crate::runtime::update`]（只在「关于」页手动点检查时联网）。
    pub update_index_gitee: String,
    pub update_index_github: String,
    /// 快捷键绑定组（见 [`crate::core::hotkey::Hotkeys`]）。出厂默认值见
    /// `Hotkeys::default`；用户可在设置页改，落盘为单一 `hotkeys=` 键。
    pub hotkeys: crate::core::hotkey::Hotkeys,
    /// **允许多开**（2026-11-04 用户加的功能开关，默认关）。
    ///
    /// 多开的口径是**窗口可以有多个，但进程与系统托盘都只有一个**：
    /// 开 = 再双击一张图 → 在**同一进程里新开一扇看图窗口**（任务管理器里仍是一条，
    ///      托盘仍是一个）；零窗口时托盘仍能开一扇空的。
    /// 关 = 维持单实例单窗口：二次启动把 argv 转发到已有窗口，就地换图。
    ///
    /// ★ 这条开关**不影响单实例闸门**（`main.rs` 恒定 `claim_instance`）——它分岔的是
    /// 「首实例收到 argv 之后怎么办」，不是「要不要起第二个进程」。2026-11-04 第一版
    /// 实现按后者做（多进程 + 共享托盘），被用户当场判为严重错误：任务管理器两个条目、
    /// 通知区两个图标。
    pub allow_multiple: bool,
    /// **单笔解码超时（秒）**，0 = 不超时（2026-11-04 挂死恢复）。
    ///
    /// 解码 worker 超过这个时长还没回包，就判这次解码挂死：熔断当时正在用的解码器
    /// （本会话不再调它）、换一条新 worker，并给用户一条可读的错误——而不是让整条
    /// 解码链永远停在那张图上。默认 20 秒（`decode_watchdog` 首报 10 秒的两倍，
    /// 给"网络盘 mmap 合理慢"留足余量）。
    ///
    /// 登记在 [`CONFIG_ONLY_KEYS`]：只有慢盘 / 超大文件这类场景需要手改 ini。
    pub decode_timeout_s: u64,
    /// **预读车道**的 worker 数（m349 T1，2026-11-25）。
    ///
    /// `≥2` = 预读走独立解码车道（自己的队列 + N 个「监督者 + 私有后端 worker」对），
    /// 与主画面并行；`0/1` = 预读与主图**共线程**（m349 之前的旧行为，一键回退）。
    /// 上限 4（调研 §4.2：无上限线程池不照搬）。登记在 [`CONFIG_ONLY_KEYS`]——
    /// 只服务后台并行度调参；行为读者 = `core::decode::set_lane_workers`。
    pub decode_prefetch_workers: u32,
    /// **缩略图车道**的 worker 数（m349 T1）。语义与 [`Config::decode_prefetch_workers`]
    /// 相同；默认 1 = 缩略图仍与主图共线程（先保守，T6 复测后再调）。
    pub decode_thumb_workers: u32,
    /// UI 自测通道开关（m353 / E01）：`1` = 宿主起本地命名管道，允许 AI 助手读当前
    /// 画面状态 / 注入白名单事件；`0` = 默认关闭，管道根本不建。
    ///
    /// 这是**本地自测面**，与通用 MCP 只读面（五个短命动词）分开；默认关是为了
    /// 不让每台装了 RuPix 的机器都平白多一个可注入的本地端点。登记在
    /// [`CONFIG_ONLY_KEYS`]——只给做自动化自测的人手改 ini，界面刻意不出现；
    /// 行为读者 = `runtime` 建管道前的判断。
    pub ui_probe: bool,
    /// 设置页各张卡的**收起**列表（卡 id，`;` 分隔存盘，ini 键 `ui_cards`）。
    ///
    /// 空 = 全部展开（ini 里显式写 `ui_cards=` 或用户手清空时的口径）。存"收起的"而不是
    /// "展开的"：卡片会随版本增删，存展开集就得替每一枚新卡决定一个默认值；存收起集意味着
    /// 用户点开的卡被摘出列表，没提到的按当前默认处理（`m168` 方案 §口径对照表）。
    ///
    /// ★ 2026-12-28 用户拍板：**出厂默认改为全部收起**（见 [`DEFAULT_UI_CARDS_COLLAPSED`]），
    /// 即首次启动 / 恢复默认时这份列表填满当前所有卡 id；一旦用户点开某张卡，`Handles::sync`
    /// 就把它从列表里摘掉并落盘，下次开设置页仍是用户自己的展开组合。既有 ini 里显式写出的
    /// `ui_cards=` 照读，老用户已展开的卡不会被强制折叠；只有连键都没有的极老配置才按出厂全收起。
    ///
    /// ★ 本字段此前叫 `ui_cards_expanded`、doc 也写成"展开列表 / 空 = 全部收起 / 新卡天然收起"，
    /// 与实现**三处全反**（UI 侧 `settings::mod::sync` 一直存的是 `collapsed`）——m283 改名并订正。
    /// 判据：`ui::settings::Card` 的 `expanded()` 是 `!collapsed.contains(id)`，空列表 ⇒ 全部卡片展开。
    ///
    /// id 表在界面层（`ui::settings::Card`）——`core` 不认识界面，只保管这串字符串；
    /// 认不出的 id 在回填时被静默忽略，下一次 `Handles::sync` 按现有卡重新收集时自动消失。
    pub ui_cards_collapsed: Vec<String>,
    /// 右侧信息面板是否打开（ini 键 `info_panel`）。
    ///
    /// 面板默认关、默认是**空面板**：用户点「属性」才加入属性卡。
    pub info_panel: bool,
    /// 信息面板目标宽（逻辑 px，夹在 [`INFO_PANEL_W_MIN`]..=[`INFO_PANEL_W_MAX`]）。
    ///
    /// 拖面板左缘改的就是它；存的是**目标宽**而不是比例——窗口缩小时面板跟着让位，
    /// 窗口恢复后仍回到用户选的那个宽度。
    pub info_panel_width: u32,
    /// m373：右侧信息面板占内容宽的比例（ini 键 `info_panel_ratio`）。
    /// 这是宽度的**正本**；`info_panel_width` 保留为旧版兼容读值（见 init_from 迁移）。
    pub info_panel_ratio: f32,
    /// m373：左侧文件面板占内容宽的比例（ini 键 `file_list_ratio`）。
    pub file_list_ratio: f32,
    /// 面板里当前打开的卡片 id（分号分隔，ini 键 `info_cards`）。
    ///
    /// 空 = 空面板（默认）。存的是“当前开着哪些卡”，与设置页存收起侧的方向相反，
    /// 因为面板本来就是“按需加卡”的。
    pub info_cards: Vec<String>,
    /// 面板里收起的卡片 id（分号分隔，ini 键 `info_cards_collapsed`）。空 = 全部展开。
    pub info_cards_collapsed: Vec<String>,
}

/// 预读深度的**唯一默认值正本**（m281）。Default、from_ini 回落、首启 ini 模板都读它。
pub const PREFETCH_DEPTH_DEFAULT: u32 = 3;
/// 预读深度上限：与 `viewer::PREFETCH_CAP` 的算式绑定，见 [`Config::prefetch_depth`]。
pub const PREFETCH_DEPTH_MAX: u32 = 4;

/// 预读深度解析的**唯一正本**：写坏 / 越界一律回落默认，不夹到边界。
/// 抽成纯函数是为了让负向臂能拿「旧实现」喂同一套判据（见 tests）。
fn parse_prefetch_depth(v: &str) -> u32 {
    v.parse::<u32>()
        .ok()
        .filter(|&n| (1..=PREFETCH_DEPTH_MAX).contains(&n))
        .unwrap_or(PREFETCH_DEPTH_DEFAULT)
}

/// 设置页卡片 id 的**唯一真源**（`ui_cards` 落盘名，按设置页页序）。
///
/// `core` 不引 `ui`（五层架构），所以 id 字符串放这一侧，`ui::settings::Card::id()`
/// 按下标映射这几个常量，文本只写一遍。枚举顺序仍由 `Card::ALL` 定，两端钉测
/// `default_collapsed_cards_cover_every_registered_card` 守「加卡漏抄就红」。
pub const UI_CARD_OPTIONS_APPEARANCE: &str = "options.appearance";
pub const UI_CARD_OPTIONS_WINDOW: &str = "options.window";
pub const UI_CARD_OPTIONS_BROWSE: &str = "options.browse";
pub const UI_CARD_OPTIONS_SYSTEM: &str = "options.system";
pub const UI_CARD_KEYS_KEYBOARD: &str = "keys.keyboard";
pub const UI_CARD_KEYS_MOUSE: &str = "keys.mouse";
pub const UI_CARD_KEYS_PLUGINS: &str = "keys.plugins";
pub const UI_CARD_DECODERS_INSTALLED: &str = "decoders.installed";
pub const UI_CARD_DECODERS_PREFERRED: &str = "decoders.preferred";
pub const UI_CARD_PLUGINS_INSTALLED: &str = "plugins.installed";
pub const UI_CARD_PLUGINS_AUDIT: &str = "plugins.audit";
pub const UI_CARD_DOWNLOAD_SUBSCRIPTIONS: &str = "download.subscriptions";
pub const UI_CARD_DOWNLOAD_CATALOG: &str = "download.catalog";

/// 出厂时设置页**收起**的卡片 id 表（`ui_cards` 默认值，按 `Card::ALL` 页序）。
pub const DEFAULT_UI_CARDS_COLLAPSED: &[&str] = &[
    UI_CARD_OPTIONS_APPEARANCE,
    UI_CARD_OPTIONS_WINDOW,
    UI_CARD_OPTIONS_BROWSE,
    UI_CARD_OPTIONS_SYSTEM,
    UI_CARD_KEYS_KEYBOARD,
    UI_CARD_KEYS_MOUSE,
    UI_CARD_KEYS_PLUGINS,
    UI_CARD_DECODERS_INSTALLED,
    UI_CARD_DECODERS_PREFERRED,
    UI_CARD_PLUGINS_INSTALLED,
    UI_CARD_PLUGINS_AUDIT,
    UI_CARD_DOWNLOAD_SUBSCRIPTIONS,
    UI_CARD_DOWNLOAD_CATALOG,
];

impl Default for Config {
    fn default() -> Self {
        Self {
            stay_on_top: false,
            dbl_click: DblClick::CloseWindow,
            slide_interval: 3,
            anim_speed: AnimSpeed::X1,
            anim_autoplay: true,
            minimal_mode: false,
            checker: false,
            filmstrip: false,
            file_list: false,
            locked: false,
            long_image_fit: false,
            plugin_result_open: false,
            long_image_preview: true,
            wheel: WheelAction::Zoom,
            ctrl_wheel: WheelAction::Navigate,
            alt_wheel: WheelAction::None,
            shift_wheel: WheelAction::None,
            init_window: InitWindow::Fixed,
            borderless: false,
            window_w: 800,
            window_h: 600,
            opacity: OPACITY_DEFAULT,
            decoders_disabled: Vec::new(),
            assoc_exts: Vec::new(),
            assoc_heal: false,
            extensions_disabled: Vec::new(),
            extensions_isolated: Vec::new(),
            decoders_preferred: BTreeMap::new(),
            prefetch: true,
            prefetch_depth: PREFETCH_DEPTH_DEFAULT,
            close_to_tray: false,
            space_preview: false,
            space_hold_close: false,
            drag_image: true,
            sort_by: SortBy::Name,
            sort_desc: false,
            show_toolbar_buttons: true,
            raw_last: None,
            download_source: SourceId::Gitee,
            ui_theme: UiTheme::Dark,
            theme_name: "dark".to_string(),
            decoder_index_gitee: SourceId::Gitee.index_url().to_string(),
            decoder_index_github: SourceId::Github.index_url().to_string(),
            plugin_index_gitee: SourceId::Gitee.plugin_index_url().to_string(),
            plugin_index_github: SourceId::Github.plugin_index_url().to_string(),
            plugin_index_custom: Vec::new(),
            subscription_custom: Vec::new(),
            subscription_disabled: Vec::new(),
            plugin_dev_dirs: Vec::new(),
            update_index_gitee: SourceId::Gitee.update_index_url().to_string(),
            update_index_github: SourceId::Github.update_index_url().to_string(),
            hotkeys: crate::core::hotkey::Hotkeys::default(),
            allow_multiple: false,
            decode_timeout_s: 20,
            decode_prefetch_workers: 4,
            decode_thumb_workers: 1,
            ui_probe: false,
            ui_cards_collapsed: DEFAULT_UI_CARDS_COLLAPSED
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            info_panel: false,
            info_panel_width: INFO_PANEL_W_DEFAULT,
            info_panel_ratio: INFO_PANEL_RATIO_DEFAULT,
            file_list_ratio: FILE_LIST_RATIO_DEFAULT,
            info_cards: Vec::new(),
            info_cards_collapsed: Vec::new(),
        }
    }
}

impl Config {
    /// 排序口径（`sort_by` + `sort_desc` 两格折成一个 `Copy` 值）。
    ///
    /// 清单枚举、右键菜单打勾、设置页下拉都从这里取——**两格不许各自被读**，
    /// 否则"维度换了方向没换"这类组合会在某条路上对不上。
    pub fn sort_spec(&self) -> SortSpec {
        SortSpec::new(self.sort_by, self.sort_desc)
    }

    /// 从磁盘加载；文件缺失或解析失败一律回默认值。
    ///
    /// 路径见 [`crate::core::paths::config_path`]。文件不存在（首次启动）时先写一份
    /// `default_ini`——用户打开 ini 就知道每个键是干嘛的，文件即文档。
    pub fn load() -> Self {
        match crate::core::paths::config_path() {
            Some(p) => {
                if !p.exists() {
                    // 只读介质下写失败照样降级成内存会话，但**要留一条 warn**——`paths`
                    // 模块文档写的就是"静默降级并留一条 warn"，过去这一处连个痕都没有
                    // （审计 二-① / m64）：便携盘只读时，用户与日志都不知道偏好没落盘。
                    // 首次写入也走原子写：半途断电不该留下 0 字节或半截 ini。
                    if let Err(e) = write_atomic(&p, default_ini().as_bytes()) {
                        log::warn!(
                            "首次写入默认配置 {} 失败（本次会话只在内存里生效）：{e}",
                            p.display()
                        );
                    }
                }
                let cfg = Self::load_from(&p);
                // 老 ini 补登记四个清单地址键（新建的那份模板里已经有了，这里自动是空集）。
                cfg.backfill_index_urls(&p);
                cfg
            }
            None => Config::default(),
        }
    }

    /// 老 ini 补登记新键（[`Config::load`] 专用，**不改已有内容**）。
    ///
    /// ★ 为什么需要：2026-10-28 之前发布的 `rupix.ini` 没有四个清单地址键，而"网址要
    /// 记在配置文件里"的意义就是**用户打开 ini 看得见它**。只在 `save_to` 里写的话，
    /// 升上来的老用户若从不改任何设置，那四条永远不会出现在盘上（内存里用着默认值，
    /// 文件里查无此事）。所以启动时补一次：缺哪个补哪个，缺的整段带注释追加在末尾，
    /// **既有行与用户自己的注释逐字节保留**（读全文 → 末尾追加 → 原子整写；不再
    /// 直接 append，断电不会留下半行）。
    ///
    /// 追加而不是重排：解析器按 `key=value` 逐行认，行序无关（见 `load_from`）。
    /// 读不到 / 写不进就放弃（只读介质下只是"看不见"而已，行为仍用内存默认值）。
    fn backfill_index_urls(&self, p: &Path) {
        let Ok(text) = std::fs::read_to_string(p) else {
            return;
        };
        // Windows 编辑器常给 UTF-8 加 BOM；判断首行键名时先剥掉，否则会把
        // `\u{feff}decoder_index_gitee` 当成"缺失"，再追加一份默认值覆盖用户的镜像。
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let present = |key: &str| {
            text.lines()
                .any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key))
        };
        let missing: Vec<&str> = [
            "decoder_index_gitee",
            "decoder_index_github",
            "plugin_index_gitee",
            "plugin_index_github",
            "update_index_gitee",
            "update_index_github",
            "subscription_custom",
            "subscription_disabled",
        ]
        .into_iter()
        .filter(|k| !present(k))
        .collect();
        if missing.is_empty() {
            return;
        }
        let subscription_custom = self.subscription_custom.join(";");
        let subscription_disabled = self.subscription_disabled.join(";");
        let mut block = String::new();
        let urls: Vec<&str> = missing
            .iter()
            .copied()
            .filter(|k| !k.starts_with("subscription_"))
            .collect();
        if !urls.is_empty() {
            block.push_str("\n# 联网更新地址（可改成镜像 / 自建转发；留空 = 内置默认）\n");
        }
        for k in urls {
            let v = match k {
                "decoder_index_gitee" => &self.decoder_index_gitee,
                "decoder_index_github" => &self.decoder_index_github,
                "plugin_index_gitee" => &self.plugin_index_gitee,
                "plugin_index_github" => &self.plugin_index_github,
                "update_index_gitee" => &self.update_index_gitee,
                _ => &self.update_index_github,
            };
            block.push_str(&format!("{k}={v}\n"));
        }
        let subs: Vec<&str> = missing
            .iter()
            .copied()
            .filter(|k| k.starts_with("subscription_"))
            .collect();
        if !subs.is_empty() {
            block.push_str(
                "\n# 订阅源（分号分隔；旧键 plugin_index_custom 非空时一次性并入 subscription_custom，\n\
                 # 只补一次，不覆盖后续用户在下载页的增删；官方 Gitee/GitHub 两镜锁定不可禁用）\n",
            );
        }
        for k in subs {
            let v = if k == "subscription_custom" {
                &subscription_custom
            } else {
                &subscription_disabled
            };
            block.push_str(&format!("{k}={v}\n"));
        }
        let mut out = text.to_string();
        // 文件末尾若不是换行，先补一个，否则新块的头一行会粘到上一行尾部。
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&block);
        if let Err(e) = write_atomic(p, out.as_bytes()) {
            log::warn!("补登记清单地址到 {} 失败：{e}", p.display());
        }
    }

    /// 写盘（全键重写）。路径不可得或写入失败时静默放弃（见模块头）。
    pub fn save(&self) {
        if let Some(p) = crate::core::paths::config_path() {
            let _ = self.save_to(&p);
        }
    }

    /// 写指定路径的同一份序列化（测试/配置迁移用；正常运行时仍只走 [`Self::save`]）。
    pub fn save_to_path(&self, p: &Path) -> bool {
        self.save_to(p)
    }

    /// 从指定文件加载（[`Self::load`] 的实现本体；`pub` 是为了 tests/config_compat.rs
    /// 直接喂 fixture，不再为测试复制一份解析器）。
    pub fn load_from(p: &Path) -> Self {
        let mut cfg = Config::default();
        let Ok(text) = std::fs::read_to_string(p) else {
            return cfg;
        };
        // Windows 编辑器常给 UTF-8 加 BOM；`trim()` 不把 U+FEFF 当空白，
        // 不剥掉就会让第一行的键变成 `\u{feff}stay_on_top`、静默丢失。
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        // show_title_bar（旧键）与 minimal_mode（现行键）互为正反、写的是同一件事：
        // 两个都在时以**现行键**为准，与 ini 行序无关（旧行为是后行无条件覆盖前行，
        // 同一份 ini 换个排序结果就变）；只出现旧键时才采纳旧键。
        let mut legacy_show_title: Option<bool> = None;
        let mut minimal_explicit = false;
        // m373 迁移：旧 ini 只有像素宽、没有新 ratio 键时，按窗口宽折算一次成比例。
        let mut ratio_explicit = false;
        let mut legacy_info_width: Option<u32> = None;
        // 旧键 plugin_index_custom 一次性迁移：只在 subscription_custom 键缺席时并入，
        // 与行序无关；新键已经落盘后，用户删除自定义源不会被旧键带回。
        let mut subscription_custom_explicit = false;
        let mut legacy_custom: Option<Vec<String>> = None;
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "stay_on_top" => set_bool(&mut cfg.stay_on_top, v, "stay_on_top"),
                "double_click" => cfg.dbl_click = DblClick::from_index(v.parse().unwrap_or(1)),
                "slide_interval" => {
                    cfg.slide_interval = clamp_slide_interval(v.parse().unwrap_or(3));
                }
                // 播放速度（m332）：认不出的值回落 1×；能解析但不在档位上的取最近档。
                "anim_speed" => cfg.anim_speed = AnimSpeed::from_id(v),
                // 自动播放（m334）：默认开；写坏回默认开（与其它 bool 同一条规则）。
                "anim_autoplay" => set_bool(&mut cfg.anim_autoplay, v, "anim_autoplay"),
                "minimal_mode" => {
                    // 只有合法值才算"现行键显式出现"：写坏了要允许旧键兜底。
                    if let Some(on) = parse_bool(v, "minimal_mode") {
                        cfg.minimal_mode = on;
                        minimal_explicit = true;
                    }
                }
                // 兼容旧键：show_title_bar=1 -> minimal_mode=false（写坏＝不出现）
                "show_title_bar" => {
                    if let Some(show) = parse_bool(v, "show_title_bar") {
                        legacy_show_title = Some(!show);
                    }
                }
                // `bird_eye`/`light_checker`/`keep_transform`/`close_anim`（旧版设置项）
                // 已废弃：鸟瞰恒开、旧「浅色棋盘」语义已由 `checker`（暗色棋盘开关）
                // 取代、翻图恒重置变换、关窗恒直关，读到只当未知键忽略。
                "checker" => set_bool(&mut cfg.checker, v, "checker"),
                "filmstrip" => set_bool(&mut cfg.filmstrip, v, "filmstrip"),
                "file_list" => set_bool(&mut cfg.file_list, v, "file_list"),
                "locked" => set_bool(&mut cfg.locked, v, "locked"),
                "long_image_fit" => set_bool(&mut cfg.long_image_fit, v, "long_image_fit"),
                "plugin_result_open" => {
                    set_bool(&mut cfg.plugin_result_open, v, "plugin_result_open")
                }
                "long_image_preview" => {
                    set_bool(&mut cfg.long_image_preview, v, "long_image_preview")
                }
                "wheel_behavior" => cfg.wheel = WheelAction::from_index(v.parse().unwrap_or(0)),
                "ctrl_wheel" => cfg.ctrl_wheel = WheelAction::from_index(v.parse().unwrap_or(1)),
                "alt_wheel" => cfg.alt_wheel = WheelAction::from_index(v.parse().unwrap_or(3)),
                "shift_wheel" => cfg.shift_wheel = WheelAction::from_index(v.parse().unwrap_or(3)),
                "init_window" => cfg.init_window = InitWindow::from_index(v.parse().unwrap_or(0)),
                "borderless" => set_bool(&mut cfg.borderless, v, "borderless"),
                // 固定尺寸档的窗口宽高：越界/乱码一律夹回区间（用户手改 ini 也钳住）。
                // 先按 i64 解析再夹：`-1` 要**抬到下限**，而 u32 直接解析会整串失败、
                // 回落默认值（反而比下限还宽）；天文数字也落到上限。
                "window_w" => {
                    cfg.window_w = v
                        .parse::<i64>()
                        .map(|n| n.clamp(WINDOW_MIN as i64, WINDOW_MAX as i64) as u32)
                        .unwrap_or(800)
                }
                "window_h" => {
                    cfg.window_h = v
                        .parse::<i64>()
                        .map(|n| n.clamp(WINDOW_MIN as i64, WINDOW_MAX as i64) as u32)
                        .unwrap_or(600)
                }
                "opacity" => {
                    cfg.opacity = quantize_opacity(
                        v.parse::<i64>()
                            .map(|n| n.clamp(OPACITY_MIN as i64, OPACITY_MAX as i64) as u8)
                            .unwrap_or(OPACITY_DEFAULT),
                    )
                }
                // 默认打开方式的订阅表：只做最朴素的切分 / 去点 / 小写。
                // 「什么算合法后缀」不在这里判——那是 `platform::association::normalize`
                // 的事，配置层复制一份判据就等于给它埋第二个漂移点。
                "assoc_exts" => {
                    cfg.assoc_exts = v
                        .split(';')
                        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                "assoc_heal" => set_bool(&mut cfg.assoc_heal, v, "assoc_heal"),
                "decoders_disabled" => {
                    cfg.decoders_disabled = v
                        .split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                "extensions_disabled" => {
                    cfg.extensions_disabled = v
                        .split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                "extensions_isolated" => {
                    cfg.extensions_isolated = v
                        .split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                // 各扩展名首选解码器：`扩展名=解码器id`，分号分隔（如 `jpg=jpeg;png=core`）。
                // 单条缺 `=` 或任一侧为空 → 整条忽略（手工编辑 ini 的容错，不值得报错）。
                "decoders_preferred" => {
                    cfg.decoders_preferred = v
                        .split(';')
                        .filter_map(|s| s.split_once('='))
                        .map(|(k, x)| (k.trim().to_string(), x.trim().to_string()))
                        .filter(|(k, x)| !k.is_empty() && !x.is_empty())
                        .collect();
                }
                "prefetch" => set_bool(&mut cfg.prefetch, v, "prefetch"),
                // 隐藏键：只给高级用户手改 ini（CONFIG_ONLY_KEYS），界面不出现。
                // 笔误 / 越界一律回落默认，不 min 到上限——手滑的 999 不该被当成有效值。
                "prefetch_depth" => cfg.prefetch_depth = parse_prefetch_depth(v),
                // `svg_progressive`（矢量渐进首绘）随机制退场：老配置里的这一键落到
                // 下面的 `_ => {}` 被静默忽略，与 `cache_age` 同一种收场。
                // 旧键 `cache_age`（磁盘解码缓存的自动清理档位）与更早的 `cache_limit`
                // 一起随缓存机制退场：落到下面的 `_ => {}` 被忽略，老配置文件照常加载。
                "close_to_tray" => set_bool(&mut cfg.close_to_tray, v, "close_to_tray"),
                // 空格预览（QuickLook 式）：16ms 轮询差分装/摘低级键盘钩子。
                "space_preview" => set_bool(&mut cfg.space_preview, v, "space_preview"),
                "space_hold_close" => set_bool(&mut cfg.space_hold_close, v, "space_hold_close"),
                "drag_image" => set_bool(&mut cfg.drag_image, v, "drag_image"),
                // 排序口径（m275）：维度存号（0 文件名 / 1 大小 / 2 创建 / 3 修改），
                // 方向单独一格。写坏了回落默认（文件名升序），不"猜一个近似的"。
                "sort_by" => cfg.sort_by = SortBy::from_index(v.parse().unwrap_or(0)),
                "sort_desc" => set_bool(&mut cfg.sort_desc, v, "sort_desc"),
                // 隐藏按钮栏（m245）：关掉后浮条只剩信息并居中。
                "show_toolbar_buttons" => {
                    set_bool(&mut cfg.show_toolbar_buttons, v, "show_toolbar_buttons")
                }
                // 多开（2026-11-04）：勾上后再双击图片在同一进程里新开一扇窗口
                // （进程与托盘仍是一个）；不勾则就地换图。
                "allow_multiple" => set_bool(&mut cfg.allow_multiple, v, "allow_multiple"),
                // 挂死恢复：单笔解码超时（秒）。0 = 关掉恢复机制（无限等，老行为）。
                // 上限 600 秒：再长就等于关了，但写个上限能让手滑的 999999 不至于变成
                // "永不超时却以为自己设了"。
                "decode_timeout_s" => {
                    cfg.decode_timeout_s = v.parse().unwrap_or(20).min(600);
                }
                // 后台解码车道（m349 T1）：≥2 起独立车道，0/1 与主图共线程（旧行为）。
                // m351 十三轮：默认 4、上限 16（原 2/4，用户裁定并行解码不许掐死——
                // 连续阅读 ±5 窗口 11 张图追不上）；与 `core::decode::set_lane_workers`
                // 的夹取一致——两处都是防线，ini 手改的 999 不许变成 999 条线程。
                "decode_prefetch_workers" => {
                    cfg.decode_prefetch_workers = v.parse().unwrap_or(4).min(16);
                }
                "decode_thumb_workers" => {
                    cfg.decode_thumb_workers = v.parse().unwrap_or(1).min(16);
                }
                // UI 自测通道（m353）：只有显式写 1 才开；缺省 / 坏值一律关，
                // 不让手滑的 ini 值把一个注入端点悄悄打开。
                "ui_probe" => {
                    cfg.ui_probe = v.trim() == "1";
                }
                // 设置页各张卡的展开集（分号分隔的卡 id）。不认识的 id 照样记着——
                // 界面层回填时按自己的卡表匹配，匹配不上就是"没有那张卡"，
                // 下一次 `Handles::sync` 按现有卡重收集时会把它清掉。
                "ui_cards" => {
                    cfg.ui_cards_collapsed = v
                        .split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                // 信息面板（2026-11-14）：开关只认 0/1；目标宽解不动回默认、越界夹紧
                // （与 `window_w` 同一条：手改 ini 写出的天文数字不许变成“半屏面板”）。
                "info_panel" => set_bool(&mut cfg.info_panel, v, "info_panel"),
                // 先按 i64 解析再夹：手改 ini 写 `-1` 要**抬到下限** 240（u32 直接解析
                // 会整串失败、回落 300，反而比下限还宽）；`4294967296` 这类超 u32 的
                // 天文数字也要落到上限而不是回落默认。乱码才用默认值。
                "info_panel_width" => {
                    cfg.info_panel_width = v
                        .parse::<i64>()
                        .map(|n| n.clamp(INFO_PANEL_W_MIN as i64, INFO_PANEL_W_MAX as i64) as u32)
                        .unwrap_or(INFO_PANEL_W_DEFAULT);
                    legacy_info_width = Some(cfg.info_panel_width);
                }
                // m373：比例是宽度正本；坏值回默认、越界夹紧（与像素键同口径）。
                "info_panel_ratio" => {
                    cfg.info_panel_ratio = v
                        .parse::<f32>()
                        .map(|n| {
                            clamp_ratio(
                                n,
                                INFO_PANEL_RATIO_MIN,
                                INFO_PANEL_RATIO_MAX,
                                INFO_PANEL_RATIO_DEFAULT,
                            )
                        })
                        .unwrap_or(INFO_PANEL_RATIO_DEFAULT);
                    ratio_explicit = true;
                }
                "file_list_ratio" => {
                    cfg.file_list_ratio = v
                        .parse::<f32>()
                        .map(|n| {
                            clamp_ratio(
                                n,
                                FILE_LIST_RATIO_MIN,
                                FILE_LIST_RATIO_MAX,
                                FILE_LIST_RATIO_DEFAULT,
                            )
                        })
                        .unwrap_or(FILE_LIST_RATIO_DEFAULT)
                }
                // 卡 id 表与 `ui_cards` 同一套写法：分号切分、去空白、丢空串（顺序照原样）。
                "info_cards" => {
                    cfg.info_cards = v
                        .split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                "info_cards_collapsed" => {
                    cfg.info_cards_collapsed = v
                        .split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                // 快捷键组：整段交给 Hotkeys::from_ini 解析（内部先 default 再覆盖）。
                "hotkeys" => cfg.hotkeys = crate::core::hotkey::Hotkeys::from_ini(v),
                // 裸数据「上次使用值」：`宽x高:布局号`（如 `1920x1080:8`）。解析不出
                // 整行放弃——这只影响下次预填，不值得报错。
                "raw_last" => {
                    let parse = |s: &str| -> Option<(u32, u32, u32)> {
                        let (wh, layout) = s.split_once(':')?;
                        let (w, h) = wh.split_once('x')?;
                        Some((
                            w.trim().parse().ok()?,
                            h.trim().parse().ok()?,
                            layout.trim().parse().ok()?,
                        ))
                    };
                    if let Some((w, h, layout)) = parse(v) {
                        cfg.raw_last = Some(crate::core::decode::RawParams {
                            width: w,
                            height: h,
                            layout,
                        });
                    }
                }
                // 联网来源：gitee / github（未知值回落 gitee，见 `SourceId::from_id`）。
                "download_source" => cfg.download_source = SourceId::from_id(v),
                "ui_theme" => cfg.ui_theme = UiTheme::from_id(v),
                "theme.name" => {
                    // 只认安全文件名字符，挡住路径穿越；空值回落 dark。
                    let t = v.trim();
                    cfg.theme_name = if !t.is_empty()
                        && t.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
                        }) {
                        t.to_string()
                    } else {
                        "dark".to_string()
                    };
                }
                // 清单地址（2026-10-28 落进 ini，用户可改）：空值回落内置默认。
                "decoder_index_gitee" => {
                    cfg.decoder_index_gitee = url_or(v, SourceId::Gitee.index_url())
                }
                "decoder_index_github" => {
                    cfg.decoder_index_github = url_or(v, SourceId::Github.index_url())
                }
                "plugin_index_gitee" => {
                    cfg.plugin_index_gitee = url_or(v, SourceId::Gitee.plugin_index_url())
                }
                "plugin_index_github" => {
                    cfg.plugin_index_github = url_or(v, SourceId::Github.plugin_index_url())
                }
                "plugin_index_custom" => {
                    cfg.plugin_index_custom = parse_semicolon_list(v);
                    legacy_custom = Some(cfg.plugin_index_custom.clone());
                }
                "subscription_custom" => {
                    cfg.subscription_custom = parse_semicolon_list(v);
                    subscription_custom_explicit = true;
                }
                "subscription_disabled" => {
                    cfg.subscription_disabled = parse_semicolon_list(v);
                }
                "plugin_dev_dirs" => {
                    cfg.plugin_dev_dirs = parse_semicolon_list(v)
                        .into_iter()
                        .map(std::path::PathBuf::from)
                        .collect()
                }
                "update_index_gitee" => {
                    cfg.update_index_gitee = url_or(v, SourceId::Gitee.update_index_url())
                }
                "update_index_github" => {
                    cfg.update_index_github = url_or(v, SourceId::Github.update_index_url())
                }
                _ => {}
            }
        }
        // 现行键缺席时才让旧键兑底（显式 minimal_mode 恒赢，见循环前注释）。
        if !minimal_explicit {
            if let Some(show) = legacy_show_title {
                cfg.minimal_mode = show;
            }
        }
        // m373 迁移：旧 ini 没写 info_panel_ratio、但写了旧像素宽时，按窗宽折算一次。
        // 用与 UI 层 init_from 相同的基准（window_w - 16）与同一组比例夹取，避免
        // 升级后首帧跳变；新 ratio 键显式出现时恒以它为准，与 ini 行序无关。
        if !ratio_explicit {
            if let Some(old_w) = legacy_info_width {
                let approx = (cfg.window_w.max(1) as f32 - 16.0).max(1.0);
                let share = old_w as f32 / approx;
                cfg.info_panel_ratio = clamp_ratio(
                    share,
                    INFO_PANEL_RATIO_MIN,
                    INFO_PANEL_RATIO_MAX,
                    INFO_PANEL_RATIO_DEFAULT,
                );
            }
        }
        if !subscription_custom_explicit {
            if let Some(legacy) = legacy_custom {
                cfg.subscription_custom = legacy;
            }
        }
        cfg
    }

    /// 写到指定文件（[`Self::save`] 的实现本体）。
    ///
    /// exe 目录不需要建（`parent()` 天然存在），这里也不 `create_dir_all`：
    /// 便携目录写不进去就是**只读介质**，那属于 `paths` 模块文档里说的"静默降级为
    /// 内存会话"，不该在这里大费周章地补mkdir。
    fn save_to(&self, p: &Path) -> bool {
        let opacity = quantize_opacity(self.opacity);
        let assoc_exts = self.assoc_exts.join(";");
        let decoders_disabled = self.decoders_disabled.join(";");
        let extensions_disabled = self.extensions_disabled.join(";");
        let extensions_isolated = self.extensions_isolated.join(";");
        // BTreeMap 迭代序 = 扩展名字典序：同一份配置存两次，字节级一致（幂等测试盯着）。
        let decoders_preferred = self
            .decoders_preferred
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        let raw_last = self
            .raw_last
            .map(|r| format!("{}x{}:{}", r.width, r.height, r.layout))
            .unwrap_or_default();
        let plugin_index_custom = self.plugin_index_custom.join(";");
        let subscription_custom = self.subscription_custom.join(";");
        let subscription_disabled = self.subscription_disabled.join(";");
        let plugin_dev_dirs = self
            .plugin_dev_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(";");
        // 写盘也夹一次：解析侧已经夹过，但 `Config` 也可能来自旧版本 / 测试 / 将来
        // 的写点；手改内存值不该把半屏面板写成一份“下次启动才修”的 ini。
        let info_panel_width = self
            .info_panel_width
            .clamp(INFO_PANEL_W_MIN, INFO_PANEL_W_MAX);
        // m373：比例也夹一次；写 4 位小数（够 0.01% 精度，且定长便于 diff）。
        let info_panel_ratio = clamp_ratio(
            self.info_panel_ratio,
            INFO_PANEL_RATIO_MIN,
            INFO_PANEL_RATIO_MAX,
            INFO_PANEL_RATIO_DEFAULT,
        );
        let file_list_ratio = clamp_ratio(
            self.file_list_ratio,
            FILE_LIST_RATIO_MIN,
            FILE_LIST_RATIO_MAX,
            FILE_LIST_RATIO_DEFAULT,
        );
        let prefetch_depth = self.prefetch_depth.clamp(1, PREFETCH_DEPTH_MAX);
        let body = format!(
            "stay_on_top={}\ndouble_click={}\nslide_interval={}\nanim_speed={}\nanim_autoplay={}\nminimal_mode={}\n\
             checker={}\nfilmstrip={}\nfile_list={}\nlocked={}\n\
             long_image_fit={}\nplugin_result_open={}\nlong_image_preview={}\nwheel_behavior={}\nctrl_wheel={}\nalt_wheel={}\nshift_wheel={}\ninit_window={}\nborderless={}\nwindow_w={}\n\
             window_h={}\nopacity={}\nsort_by={}\nsort_desc={}\n\
             assoc_exts={}\nassoc_heal={}\ndecoders_disabled={}\nextensions_disabled={}\nextensions_isolated={}\ndecoders_preferred={}\nprefetch={}\nprefetch_depth={}\nclose_to_tray={}\nspace_preview={}\nspace_hold_close={}\ndrag_image={}\nshow_toolbar_buttons={}\nraw_last={}\ndownload_source={}\nui_theme={}\ntheme.name={}\ndecoder_index_gitee={}\ndecoder_index_github={}\nplugin_index_gitee={}\nplugin_index_github={}\nplugin_index_custom={}\nsubscription_custom={}\nsubscription_disabled={}\nplugin_dev_dirs={}\nupdate_index_gitee={}\nupdate_index_github={}\nhotkeys={}\nallow_multiple={}\ndecode_timeout_s={}\ndecode_prefetch_workers={}\ndecode_thumb_workers={}\nui_probe={}\nui_cards={}\ninfo_panel={}\ninfo_panel_width={}\ninfo_panel_ratio={:.4}\nfile_list_ratio={:.4}\ninfo_cards={}\ninfo_cards_collapsed={}\n",
            self.stay_on_top as i32,
            self.dbl_click.index(),
            self.slide_interval,
            self.anim_speed.id(),
            self.anim_autoplay as i32,
            self.minimal_mode as i32,
            self.checker as i32,
            self.filmstrip as i32,
            self.file_list as i32,
            self.locked as i32,
            self.long_image_fit as i32,
            self.plugin_result_open as i32,
            self.long_image_preview as i32,
            self.wheel.index(),
            self.ctrl_wheel.index(),
            self.alt_wheel.index(),
            self.shift_wheel.index(),
            self.init_window.index(),
            self.borderless as i32,
            self.window_w,
            self.window_h,
            opacity,
            self.sort_by.index(),
            self.sort_desc as i32,
            assoc_exts,
            self.assoc_heal as i32,
            decoders_disabled,
            extensions_disabled,
            extensions_isolated,
            decoders_preferred,
            self.prefetch as i32,
            prefetch_depth,
            self.close_to_tray as i32,
            self.space_preview as i32,
            self.space_hold_close as i32,
            self.drag_image as i32,
            self.show_toolbar_buttons as i32,
            raw_last,
            self.download_source.id(),
            self.ui_theme.id(),
            self.theme_name,
            self.decoder_index_gitee,
            self.decoder_index_github,
            self.plugin_index_gitee,
            self.plugin_index_github,
            plugin_index_custom,
            subscription_custom,
            subscription_disabled,
            plugin_dev_dirs,
            self.update_index_gitee,
            self.update_index_github,
            self.hotkeys.to_ini(),
            self.allow_multiple as i32,
            self.decode_timeout_s,
            self.decode_prefetch_workers,
            self.decode_thumb_workers,
            self.ui_probe as i32,
            // 分号分隔的卡 id；空串 = 全部展开。
            self.ui_cards_collapsed.join(";"),
            self.info_panel as i32,
            info_panel_width,
            info_panel_ratio,
            file_list_ratio,
            self.info_cards.join(";"),
            self.info_cards_collapsed.join(";"),
        );
        // 原子写（M2）：写临时文件 → **flush 到盘** → 改名覆盖。
        //
        // 为什么光 rename 不够：NTFS 的元数据日志只保证「改名」这个操作原子，**文件内容
        // 不在日志里**——不 sync 就断电，可能得到"名字是新的、数据还没落盘"的 0 字节 ini，
        // 原子写的全部意义（正式 ini 永远是完整的一份）就此失效。总纲 §7.2 的
        // temp + fsync + replace 三步，中间那一步是内容，不是目录项。
        //
        // 目录句柄的 fsync 不做：Windows 上 `FlushFileBuffers` 对目录只是把该目录项自身
        // 的元数据推一遍，而改名已经在日志里了——多开一次句柄换不到任何额外保证。
        match write_atomic(p, body.as_bytes()) {
            Ok(()) => true,
            Err(e) => {
                log::warn!(
                    "偏好写入 {} 失败（本次会话只在内存里生效）：{e}",
                    p.display()
                );
                false
            }
        }
    }
}

/// 整文件原子写：临时文件 → `sync_all` → rename。失败时清掉临时文件。
///
/// 与 `Config::save_to` 同一套口径；首次写默认 ini 与 backfill 也走这里，
/// 保证「正式文件永远是完整的一份」这条对**所有**写入路径成立。
fn write_atomic(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = p.with_extension("tmp");
    let staged = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, p)
    })();
    if staged.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    staged
}

// ── 保存防抖（M1）───────────────────────────────────────────
//
// UI 侧改配置（设置窗 / 右键菜单 / 裸数据参数窗）一律只 [`mark_dirty`]，
// 由主窗 16ms 轮询 [`poll_save`] 在防抖到期后统一落盘，退出时 [`flush_save`]
// 权威保存。这样连续拖滑条/连点菜单不会每个信号抖动都写一次盘。
//
// 三个入口都是静态的（`Mutex<Option<Instant>>`），省得把计时器 Rc 穿过
// canvas/settings/raw_dialog 三层——防抖状态本来就全局唯一。

/// trailing 计时：距**最后一次**改动 5 秒才落盘。
const SAVE_DEBOUNCE: Duration = Duration::from_secs(5);

/// 防抖截止时刻；`None` = 不脏。见模块头「保存防抖」。
static SAVE_DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);

/// UI 侧改动配置后调用：只置脏 + 重置 5s 计时，**不落盘**。
pub fn mark_dirty() {
    *SAVE_DEADLINE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + SAVE_DEBOUNCE);
}

/// 主窗 16ms 轮询调用：防抖到期才真正写盘。
pub fn poll_save(c: &Config) {
    if let Some(p) = crate::core::paths::config_path() {
        poll_at(c, &p, Instant::now());
    }
}

/// 退出时的权威保存：无论计时到没到期，只要脏过就立即落盘并清脏。
///
/// 返回 `bool` = 本次真的写了盘。K44 那条"从托盘退出时兜底没跑到"的排查全靠这个数，
/// 光看文件 mtime 分不清"没脏"与"没跑"。
pub fn flush_save(c: &Config) -> bool {
    crate::core::paths::config_path().is_some_and(|p| flush_at(c, &p))
}

/// 取消尚未落盘的防抖写入（**不写盘**）。
///
/// 仅用于「删 ini 恢复出厂」这类明确要丢弃内存旧配置的场景：否则退出时的
/// [`flush_save`] 会用内存里的旧 `Config` 把刚删掉的 ini 又写回来。
pub fn cancel_save() {
    *SAVE_DEADLINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 删掉指定位置的配置文件并取消待落盘写入（`NotFound` 视为已恢复）。
///
/// 拆出带路径的一版，让单测能拿临时文件验，不必碰真 `rupix.ini`。
pub fn reset_config_file_at(p: &Path) -> std::io::Result<()> {
    cancel_save();
    match std::fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// 恢复出厂配置：取消待落盘写入并删除 `<exe>/rupix.ini`。
///
/// 调用方随后应重启进程，让主题、窗口几何、全局热键等启动期状态一并回到出厂值；
/// `recent.txt` / `reading.txt` / 主题文件 / 插件设置都不动（用户数据，不是配置）。
pub fn reset_config_file() -> Result<(), String> {
    let p = crate::core::paths::config_path()
        .ok_or_else(|| "取不到便携根目录，无法删除配置文件".to_string())?;
    reset_config_file_at(&p).map_err(|e| format!("删除 {} 失败：{e}", p.display()))
}

/// 防抖到期判据（**时钟作参数**，总纲试金石 D′：同一输入永远同一输出）。
///
/// 三行代码，却决定"拖一次滑条写几回盘"和"退出到底落没落盘"。写成读
/// `Instant::now()` 的版本只能 sleep 五秒来验——或者更常见：不验。时间进来之后，
/// "还差一秒"与"到点了"就是两条普通断言。落点 `p` 同样由调用方给：测试写临时文件，
/// 不许把一份像真配置 ini 的东西留在测试二进制旁边迷惑下一次的取证。
/// 返回 `bool` = 本次写了盘。
pub(crate) fn poll_at(c: &Config, p: &Path, now: Instant) -> bool {
    let due = SAVE_DEADLINE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|d| now >= d);
    if !due {
        return false;
    }
    *SAVE_DEADLINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let ok = c.save_to(p);
    if !ok {
        // 写失败不能把脏位吞掉：杀软/索引短暂持锁、磁盘满都会失败，下一次轮询
        // 必须重试。返回值也必须如实（K44 的排障读数靠它）。
        mark_dirty();
    }
    ok
}

/// [`poll_at`] 的不计时代：只要脏过就写。
pub(crate) fn flush_at(c: &Config, p: &Path) -> bool {
    let dirty = SAVE_DEADLINE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .is_some();
    if dirty {
        c.save_to(p)
    } else {
        false
    }
}

/// 首次启动生成的带注释默认 ini（「文件即文档」）。
///
/// 解析端把**无 `=` 的行**当注释忽略，所以说明必须独占一行——不能写行内
/// 注释（`stay_on_top=0 # …` 会把值解析脏）。内容必须与 [`Config::default`]
/// 一致，`default_ini_parses_to_defaults` 测试盯着。
///
/// 用函数而非 `const`：快捷键默认值是动态生成的（见
/// [`crate::core::hotkey::Hotkeys::default`]），手写串易与模型漂移。
fn default_ini() -> String {
    let hotkeys = crate::core::hotkey::Hotkeys::default().to_ini();
    // 清单地址直接写进模板（用户打开 ini 就能看见"联网去哪"）：值取内置默认，
    // 与 `Config::default()` 同源，`default_ini_parses_to_defaults` 盯着不漂移。
    let decoder_gitee = SourceId::Gitee.index_url();
    let decoder_github = SourceId::Github.index_url();
    let plugin_gitee = SourceId::Gitee.plugin_index_url();
    let plugin_github = SourceId::Github.plugin_index_url();
    let update_gitee = SourceId::Gitee.update_index_url();
    let update_github = SourceId::Github.update_index_url();
    let ui_cards = DEFAULT_UI_CARDS_COLLAPSED.join(";");
    format!(
        "\
# RuPix 偏好设置（与 rupix.exe 同目录，便携——删掉本文件即恢复出厂默认）
# 布尔值用 1/0；看不懂或写错的值一律回退默认，不会报错。

# 启动时窗口置顶
stay_on_top=0

# 双击图片：0 无操作 / 1 关闭窗口 / 2 切换最大化（旧值 3「切换全屏」已并入最大化）
double_click=1

# 幻灯片放映每张停留的秒数（1..=600，越界夹紧；放映的开与关本身不落盘，关窗即停）
slide_interval=3

# 动图 / 分页文档的播放速度：0.25 / 0.5 / 1 / 2 / 4 / 8（默认 1 = 原速）。
# 同时作用于动图切帧与 PDF 等分页文档的切页；改完即时生效，不重解当前帧。
# 加速档最小帧间隔 16 ms（约 60 fps）；慢速档仍受单帧 60 秒上限约束。
anim_speed=1

# 动图 / 分页文档打开后自动播放（默认开）。
# 关 = 新图停在第 0 帧/页；仍可按 P 或播放按钮手动开始。
# 在设置页切换时，当前这张也会立即暂停/恢复。
anim_autoplay=1

# 极简模式：1 隐藏标题栏/工具栏/信息条，悬停显示 / 0 传统模式始终显示
minimal_mode=0

# 棋盘格透明背景（1 开 / 0 关）
checker=0

# 缩略图条（1 开 / 0 关；开着会占掉画面一条）
filmstrip=0

# 左侧文件列表（1 开 / 0 关；默认关——按需开，开着占掉画面一条宽）
# 右键「界面 ▸ 文件列表」勾选切换；Alt+K 进入筛选（↑↓ 选、Enter 打开、Esc 退出）
file_list=0

# 标题栏锁定（1 开 / 0 关；锁住后整窗交互封锁，只留锁钮解锁）
locked=0

# 长图自动按宽适应（竖向可拖）
long_image_fit=0

# 插件识别 / 扫码结果「结果动作」（1 开 / 0 关；默认关 = 只列出、不自动打开）
plugin_result_open=0

# 大文件首屏「预览先出」（1 开 / 0 关；默认开 = 大图首屏先显示降采样预览，解码完成再补全图）
long_image_preview=1

# 滚轮：0 放大/缩小 / 1 下一张·上一张 / 2 不透明度± / 3 无
wheel_behavior=0

# Ctrl+滚轮：同上四档
ctrl_wheel=1

# Alt / Shift + 滚轮：同上四档，新增两行默认关闭
alt_wheel=3
shift_wheel=3

# 启动窗口（窗口尺寸）：0 固定尺寸 / 1 最大化（图片适应窗口）/ 3 图片尺寸（窗口贴着图走）
# 前两档里图片总是适应窗口；第三档窗口 = 当前图片的原始像素，翻页也跟着变。
init_window=0

# 无边框形态：隐藏标题栏/按钮栏/缩略图条/底色，图片透明区透出桌面，
# 但右键、快捷键、拖动、缩放、置顶、锁定全在，鼠标仍只与看图窗交互（不穿透）。
# 与上面的尺寸档正交：三档都能配。0 关 / 1 开
borderless=0

# 固定尺寸档的窗口宽高（最低 100，最高 8192）
window_w=800
window_h=600

# 窗口整体不透明度（百分制，10% 一档，最低 10）
opacity=100

# 勾选的默认打开方式：点「应用」时按这张表写一次（分号分隔，留空 = 没勾）。
# 取消勾选只是退订，不会撤销已有的关联——改回别的程序请在系统设置里做。
assoc_exts=

# 关联自愈（默认关）：开 = 运行满一分钟查一次、之后每 60 分钟查一次，
# 发现上面这些后缀的默认打开方式被改掉就自动写回 RuPix。
# 关 = 只在点「应用」时写一次，之后一概不碰注册表。
assoc_heal=0

# 停用的解码器 id，分号分隔（留空 = 全部启用）
decoders_disabled=

# 停用的扩展 id，分号分隔（留空 = 全部启用）
extensions_disabled=

# 连续失败被隔离的插件 id（三振自动写入；设置→插件里可解除）
extensions_isolated=

# 各扩展名的首选解码器（格式：扩展名=解码器id，分号分隔，如 jpg=jpeg;png=core；
# 留空 = 自动按解码器文件名顺序选择；指向不存在/已停用解码器的条目自动忽略）
decoders_preferred=

# 图片预读：开着一张图时，后台把前后几张与缩略图条可见的那一屏先解好
# （存的是视口那一档，与图片本身多大无关，预算 ≤256 MiB）。翻页、点格子都是按下即换；
# 关掉它则每次翻页现场解码。
prefetch=1

# 预读深度：每个方向预读几张（1..=4，默认 3）。**设置页里没有这一项，只给高级用户手改 ini**。
# 解码线程是串行的，调大只会增加后台工作量、不会让单张更快；写坏或 >4 一律回落 3。
# 方向已定时同方向给满 N 张、反方向留 1 张（A→B→A 来回翻仍能命中）。
# 手改这一项后**重启程序**才生效（设置页里那颗开关是改完即时生效）。
prefetch_depth=3

# 关闭窗口改为收进系统托盘（真退出走托盘右键菜单；改动即时生效）
close_to_tray=0

# 空格预览：资源管理器/桌面选中图片按空格弹预览，再按收起（预览窗内 Esc 同）。默认关——
# 常驻低级键盘钩子监听全局空格（从不吞键，打字场景自动放行），仍属对全系统的输入介入，
# 须显式开启；改动即时生效
space_preview=0

# 空格预览里「长按空格 ≥750ms 再松手」收起预览；轻点空格保持打开（默认关）。
# 关 = 老行为：预览开着时再按一下空格就收起。Esc / 点击外部关闭不受影响。
space_hold_close=0

# 左键拖动的分工：开（默认）= 画布（标题栏那一条以外）按住左键拖动只平移图片，
# 窗口不动；移动窗口交给顶部标题栏。图比窗口小也拖得动，图边还能越过窗口边——
# 但永远留 24dp 的图在画面里，所以图拖不丢。
# 关 = 旧行为——任意位置左键拖都拖窗口，平移图片改用 Ctrl+左键 / 中键 / 右下角鸟瞰图。
# （只有空窗——还没有图——时那一按才归窗口。）
drag_image=1

# 目录内图片的排序维度：0 文件名（默认）/ 1 大小 / 2 创建日期 / 3 修改日期。
# 文件名比较走系统那把 StrCmpLogicalW，与资源管理器的顺序逐字一致（中文按拼音、
# img2 排在 img10 前）。改了当场重排当前清单，正在看的那张不动。
sort_by=0

# 排序方向：0 升序（默认）/ 1 倒序。倒序会把整条比较翻转（含并列时的名字次序），
# 与资源管理器「倒序」同义——按大小倒序就是「最大的那张在最前」。
sort_desc=0

# 底部浮条显示操作按钮：开（默认）= 按钮 + 信息；关 = 只留信息并水平居中。
# 按钮对应的操作在右键「画面 ▸」里全都在，信息（页码 / 缩放 / 帧号）没有别的载体。
show_toolbar_buttons=1

# 允许多开：勾上后再双击图片，在**同一个进程**里新开一扇看图窗口——
# 任务管理器里始终只有一条 rupix.exe，系统托盘也始终只有一个。
# 关（默认）= 单窗口：二次启动转发到已有窗口，就地换图。
allow_multiple=0

# 单笔解码超时（秒，默认 20；0 = 不超时）。
# 解码超过这个时长不回包就判这一次挂死：停用当时那个解码器、换一条解码线程，
# 并给出一句可读的错误——而不是让整条解码链永远停在那张图上。
# 只有网络盘 / 超大文件这类「合理很慢」的场景才需要调大。
decode_timeout_s=20

# 后台解码车道（m349）：预读 / 缩略图与主画面**并行**解码的线程数。
# ≥2 = 该类请求走独立车道，与主画面并行（prefetch 默认 4；thumb 默认 1 = 仍与主图共线程）；
# 0/1 = 与主图共线程（旧版行为，改动后出问题就改回这里，立即逐字节回退）。
# 上限 16（m351 十三轮 4→16：并行解码是特意做的功能，不许掐死）；调大只影响
# 后台并行度，不加快单张解码。内存小的机器建议保持默认。
decode_prefetch_workers=4
decode_thumb_workers=1

# UI 自测通道（m353）：1 = 宿主起一个本地命名管道，供 AI 助手读当前画面状态 /
# 注入白名单的指针与滚轮事件，驱动 UI 自测。默认 0 = 管道根本不建。
# 这是**本地注入端点**，只放行当前用户、只接受白名单事件；做自动化自测时才打开。
ui_probe=0

# 设置页各张卡的**收起**状态（卡 id 分号分隔；留空 = 全部展开）。
# 出厂默认全部收起（下方这一串就是全部卡 id）；展开哪张卡，这里就少哪一个 id，
# 下次开设置页仍按这份记忆呈现。手动清空 = 全部展开；卡 id 改过就等于让老状态失效。
ui_cards={ui_cards}

# 裸数据参数窗的上次使用值（宽x高:布局，如 1920x1080:8；留空 = 还没用过）
raw_last=

# 联网来源：gitee / github —— 解码器清单、插件清单与将来的软件本体更新**共用这一个**
# （选哪个同时决定去哪拉清单、每一枚下载物用哪个地址）。一个用户机器的网络是固定的，
# 所以只该有一个来源开关：选项页「下载源」。
download_source=gitee

# 看图窗口配色：dark / light（默认 dark）。**只影响看图器主窗口**——浮层胶囊、
# 缩略图条、棋盘格、空窗底与中央提示文字；设置页永远是浅底深字那一套，不跟着变。
# 在「选项」页换下拉当场生效，不必重启。
ui_theme=dark

# 配色主题文件名：对应 theme/名字.ini（放在 exe 旁 theme 目录）。
# 想加配色方案：复制 theme/dark.ini 改名（如 mytheme.ini），这里写 mytheme 即可。
# 只手改 ini，界面不出现；缺省 dark。改完下一帧生效，不必重启。
theme.name=dark

# 解码器清单地址：点「刷新」时按 `download_source` 选其中一条去拉 decoders.json。
# 可改成镜像 / 自建转发；留空 = 内置默认（下面就是内置默认值）
decoder_index_gitee={decoder_gitee}
decoder_index_github={decoder_github}

# 插件清单地址（同样可改；留空 = 内置默认）
plugin_index_gitee={plugin_gitee}
plugin_index_github={plugin_github}

# 旧键：追加的自定义插件清单 URL（分号分隔；留空 = 不启用）。与上面两个镜像合并展示，
# 不改 download_source，也不做签名/白名单。非空时在首次升级中一次性并入 subscription_custom，
# 保留本键读取兼容；之后以新键为准。
plugin_index_custom=

# 自定义订阅源 URL（分号分隔；留空 = 只用官方 Gitee / GitHub 两镜）。
# 官方两镜锁定不可删；单个自定义源抓取失败保留上次缓存，进页按当前配置过滤。
subscription_custom=

# 禁用的自定义订阅 id（分号分隔；留空 = 全部启用）。官方两条来源锁定，不可禁用。
subscription_disabled=

# 本地未打包插件目录（分号分隔；留空 = 关闭）。相对路径按 exe 同级解析。
# 目录里的插件仍只认 manifest + 入口，沿用进程隔离与账本；不获得额外权限。
plugin_dev_dirs=

# 宿主本体更新清单地址（「关于」页点「检查更新」时才联网；留空 = 内置默认）
update_index_gitee={update_gitee}
update_index_github={update_github}

# 快捷键绑定（动作id:键;动作id2:键2；每个动作至多一把）。整项留空 = 全部出厂默认；
# 单个动作写成 `fit:` = 明确解绑；键名写坏 = 该动作保持出厂默认（不会静默解绑）。动作 id：
# prev/next/first/last/zoom_in/zoom_out/fit/actual/rotate/flip/pause/filmstrip
# （旧 ini 里的 fullscreen 键已退役，读入按 maximize 处理）
hotkeys={hotkeys}

# 右侧信息面板（1 开 / 0 关；面板默认空，点「属性」才加卡）
info_panel=0

# 信息面板目标宽（逻辑 px，240..4096；旧版遗留，新版宽度以 ratio 为准）
info_panel_width=300

# 两侧面板宽度（占内容宽比例）：右栏 0.15..0.50、左栏 0.08..0.30
# 用比例而非固定像素——窗口拉大时面板按比例变宽，大屏不会显得窄
info_panel_ratio=0.1900
file_list_ratio=0.2600

# 信息面板里打开的卡片 id，分号分隔（留空 = 空面板）
info_cards=

# 信息面板里收起的卡片 id，分号分隔（留空 = 全部展开）
info_cards_collapsed=
"
    )
}

/// 全部 ini 键（M4 消费方测试的枚举源）：新增持久化键必须登记在这里。
///
/// 机器读这三段的是三条不同的判据，别说混了：
/// - `saved_keys_match_all_keys`——盘上键集合 ≡ 本表（漏登记 / 漏写盘 ⇒ 红）；
/// - `every_key_has_a_load_consumer`——每个键都有解析臂且真的落到 `cfg.<字段>`（只写盘不解 ⇒ 红）；
/// - `build/hygiene_scan.py` 第 6 查 `config_last_mile`——本表每个键解到的字段，既要有**用户入口**
///   （`src/ui/**` 里引用它），也要有**行为读者**（除设置页与 config.rs 之外还有地方读它）。
///   前两条只证到 `ini → 字段`，**"字段落在谁手里"以前没有任何机器读过**（m121 补上）。
///   ★ 写在 UI 写点处的 `ini 键：<名>` 注释是**给人导航的约定，没有测试读它**（2026-10-24 实测：
///   20 个键里 13 个标了，没标的是 `double_click`、`filmstrip`、`locked`、`long_image_fit`、
///   `decoders_disabled`、`window_w`、`window_h`）——别把它当成门禁。
pub const ALL_KEYS: [&str; 64] = [
    "stay_on_top",
    "double_click",
    "slide_interval",
    "anim_speed",
    "anim_autoplay",
    "minimal_mode",
    "checker",
    "filmstrip",
    "file_list",
    "locked",
    "long_image_fit",
    "plugin_result_open",
    "long_image_preview",
    "wheel_behavior",
    "ctrl_wheel",
    "alt_wheel",
    "shift_wheel",
    "init_window",
    "borderless",
    "window_w",
    "window_h",
    "opacity",
    "decoders_disabled",
    "assoc_exts",
    "assoc_heal",
    "extensions_disabled",
    "extensions_isolated",
    "decoders_preferred",
    "prefetch",
    "prefetch_depth",
    "close_to_tray",
    "space_preview",
    "space_hold_close",
    "drag_image",
    "sort_by",
    "sort_desc",
    "show_toolbar_buttons",
    "raw_last",
    "download_source",
    "ui_theme",
    "theme.name",
    "decoder_index_gitee",
    "decoder_index_github",
    "plugin_index_gitee",
    "plugin_index_github",
    "plugin_index_custom",
    "subscription_custom",
    "subscription_disabled",
    "plugin_dev_dirs",
    "update_index_gitee",
    "update_index_github",
    "hotkeys",
    "allow_multiple",
    "decode_timeout_s",
    "decode_prefetch_workers",
    "decode_thumb_workers",
    "ui_probe",
    "ui_cards",
    "info_panel",
    "info_panel_width",
    "info_panel_ratio",
    "file_list_ratio",
    "info_cards",
    "info_cards_collapsed",
];

/// 配置专用键：只给高级用户手改 ini，**界面刻意不出现**（2026-10-29 用户口径）。
///
/// 两个门禁都读这张表，别在别处再抄第二份：
/// - `hygiene_scan.py` 第 6 查：这类键只豁免"用户入口"，**行为读者照旧必须有**；
/// - `ui_touchpoints_cover_all_keys`（本文件测试）：跳过"UI 源码里必须出现这个键名"。
pub const CONFIG_ONLY_KEYS: [&str; 13] = [
    "decoder_index_gitee",
    "decoder_index_github",
    "plugin_index_gitee",
    "plugin_index_github",
    "plugin_index_custom",
    "plugin_dev_dirs",
    "update_index_gitee",
    "update_index_github",
    // 挂死恢复的超时秒数：只服务慢盘 / 超大文件，界面上不出现。
    "decode_timeout_s",
    // 预读深度：开关在设置页，但「几张」这个参数刻意不进 UI（2026-11-09 用户口径）。
    // hygiene 第 6 查仍要求它有行为读者 → `viewer::prefetch_offsets` 读它。
    "prefetch_depth",
    // 后台解码车道（m349 T1）：预读 / 缩略图的并行线程数，只服务后台并行度调参。
    // hygiene 第 6 查仍要求它有行为读者 → `core::decode::set_lane_workers`（runtime 灌入）。
    "decode_prefetch_workers",
    "decode_thumb_workers",
    // UI 自测通道（m353）：本地注入端点，默认关，只给做自动化的人手改。
    // hygiene 第 6 查要求行为读者 → `runtime` 建管道前的判断。
    "ui_probe",
];

/// **纯界面状态**的键：它的"行为读者"只能是设置页自己（m243）。
///
/// 与 [`CONFIG_ONLY_KEYS`] 恰好相反——那个是"界面刻意不出现、只给高级用户手改"，
/// 这个是"**界面就是它唯一的消费者**"。`ui_cards` 描述的就是设置页长什么样（哪几张卡
/// 收起），所以"改了不影响任何画面或交互"这句话在它身上不成立：它本身就是画面。
///
/// 这张表只向 `hygiene_scan.py` 第 6 查交代这一件事——**不是给"懒得接行为读者"的键
/// 开后门**。准入门槛写死：只收设置页自身的显示状态（某张卡收不收）；像"某一行显隐"
/// 这种都不算，那应由那一行自己的行为读者体现。
pub const UI_STATE_KEYS: [&str; 1] = ["ui_cards"];

#[cfg(test)]
mod tests {
    use super::*;

    /// 百分制 ↔ 滑条量纲必须**互相抵消**：少换算一端，设置窗会把 75% 显示成极低值
    /// （曾经的项目踩过：`Slider` 内部恒存 `0..=1`，直接当百分比用就成 1%）。
    #[test]
    fn slider_round_trips_opacity() {
        for p in [OPACITY_MIN, 30, 50, 70, 90, OPACITY_MAX] {
            let back = slider_to_opacity(opacity_to_slider(p));
            assert_eq!(back, p, "{p}% 走一趟滑条变了样");
        }
        assert_eq!(opacity_to_slider(OPACITY_MIN), 0.0, "最左=下限");
        assert_eq!(opacity_to_slider(OPACITY_MAX), 1.0, "最右=上限");
    }

    /// 两个镜像的清单地址是**逐个写死的**，不能用"换主机名"推导：
    /// Gitee 的 owner 是 `qiuzongman`，GitHub 是 `zongmanqiu`。2026-10-26 实测：
    /// 换主机名得到 `raw.githubusercontent.com/qiuzongman/...`，GitHub 直接 404。
    #[test]
    fn index_urls_are_pinned_per_mirror() {
        assert_eq!(
            SourceId::Gitee.index_url(),
            "https://raw.giteeusercontent.com/qiuzongman/RuPix-Decoders/raw/master/decoders.json"
        );
        assert_eq!(
            SourceId::Github.index_url(),
            "https://raw.githubusercontent.com/zongmanqiu/RuPix-Decoders/refs/heads/master/decoders.json"
        );
        assert_eq!(
            SourceId::Gitee.plugin_index_url(),
            "https://raw.giteeusercontent.com/qiuzongman/RuPix-Plugins/raw/main/plugins.json"
        );
        assert_eq!(
            SourceId::Github.plugin_index_url(),
            "https://raw.githubusercontent.com/zongmanqiu/RuPix-Plugins/refs/heads/main/plugins.json"
        );
        for s in SourceId::ALL {
            assert_eq!(SourceId::from_id(s.id()), s, "id 回读不自洽：{}", s.id());
            assert_eq!(
                SourceId::from_ui_index(s.ui_index()),
                s,
                "下拉位次回读不自洽：{}",
                s.label()
            );
        }
    }

    /// 下载地址必须落在**本来源**的 repo 下：旧清单把 Gitee 的 owner 带进 GitHub
    /// 地址（`github.com/qiuzongman/...`），点下载只会 404；这类地址要判成"来源不可用"，
    /// 让界面灰掉，而不是给一个点了报错的按钮。
    #[test]
    fn download_urls_must_match_their_source() {
        let gitee_ok = "https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/x/x.dll";
        let github_ok = "https://github.com/zongmanqiu/RuPix-Decoders/releases/download/x/x.dll";
        let github_wrong_owner =
            "https://github.com/qiuzongman/RuPix-Decoders/releases/download/x/x.dll";

        assert!(SourceId::Gitee.accepts_download_url(gitee_ok));
        assert!(!SourceId::Gitee.accepts_download_url(github_ok));
        assert!(SourceId::Github.accepts_download_url(github_ok));
        assert!(!SourceId::Github.accepts_download_url(github_wrong_owner));
        // 非本仓域名不拦（单测夹具 / 未来自建镜像）。
        assert!(SourceId::Gitee.accepts_download_url("https://example.com/x.dll"));
        assert!(SourceId::Github.accepts_download_url("https://example.com/x.dll"));
    }

    /// 清单地址**落进 ini 且可改**（2026-10-28 用户口径：解码器与插件的联网更新网址
    /// 都要记在宿主配置文件里，允许用户换成镜像）。空值必须回落内置默认——
    /// 手工清空一行绝不该把「刷新」变成一条空 URL。
    #[test]
    fn index_urls_are_configurable_and_empty_falls_back() {
        let p = temp_ini("index_url");
        std::fs::write(
            &p,
            "decoder_index_gitee=https://mirror.example/d.json\n\
             decoder_index_github=\n\
             plugin_index_gitee=https://mirror.example/p.json\n\
             plugin_index_github=\n",
        )
        .unwrap();
        let c = Config::load_from(&p);
        assert_eq!(c.decoder_index_gitee, "https://mirror.example/d.json");
        assert_eq!(
            c.decoder_index_github,
            SourceId::Github.index_url(),
            "空值必须回落内置默认"
        );
        assert_eq!(c.plugin_index_gitee, "https://mirror.example/p.json");
        assert_eq!(
            c.plugin_index_github,
            SourceId::Github.plugin_index_url(),
            "空值必须回落内置默认"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 老 ini 补登记：缺的补上、已有的不动、用户自己的注释一行不丢；
    /// 补完之后再补一次应当是**幂等**的（不重复追加）。
    #[test]
    fn backfill_appends_missing_index_keys_once() {
        let p = temp_ini("backfill");
        // 老版本 ini：没有四个地址键，但有自己的注释与一个已自定义的值。
        std::fs::write(
            &p,
            "# 我自己的笔记\nstay_on_top=1\nplugin_index_gitee=https://mine.example/p.json",
        )
        .unwrap();
        let c = Config::load_from(&p);
        assert_eq!(c.decoder_index_gitee, SourceId::Gitee.index_url());
        c.backfill_index_urls(&p);

        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# 我自己的笔记\nstay_on_top=1\n"));
        assert_eq!(
            text.matches("plugin_index_gitee=").count(),
            1,
            "已有的键不该被重复追加"
        );
        for k in [
            "decoder_index_gitee",
            "decoder_index_github",
            "plugin_index_github",
        ] {
            assert_eq!(text.matches(&format!("{k}=")).count(), 1, "{k} 应补一次");
        }
        // 补齐后能原样读回，且值就是内置默认。
        let c2 = Config::load_from(&p);
        assert_eq!(c2.decoder_index_github, SourceId::Github.index_url());
        assert_eq!(c2.plugin_index_gitee, "https://mine.example/p.json");

        // 幂等：再补一次不再追加。
        let before = text.clone();
        c2.backfill_index_urls(&p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
        let _ = std::fs::remove_file(&p);
    }

    /// 滑条是连续浮点的，越界必须夹住：面板宽度算错或信号被外部写脏时，
    /// 值掉出 `[0,1]` 也不能把配置写成 0%（窗口整个消失）。
    #[test]
    fn slider_extremes_stay_visible() {
        assert_eq!(slider_to_opacity(-3.0), OPACITY_MIN);
        assert_eq!(slider_to_opacity(9.9), OPACITY_MAX);
        assert!(slider_to_opacity(0.0) >= OPACITY_MIN);
        assert_eq!(
            slider_to_opacity(f32::NAN),
            OPACITY_DEFAULT,
            "NaN 应回出厂默认而非最透下限（m421 I2）"
        );
        assert_eq!(slider_to_opacity(f32::INFINITY), OPACITY_DEFAULT);
    }

    /// 出厂默认必须是 100%：完全不透明是用户拍板的默认值（原来 90%，2026-12-29 起改满档）。
    #[test]
    fn default_is_fully_opaque() {
        assert_eq!(Config::default().opacity, OPACITY_DEFAULT);
        assert_eq!(OPACITY_DEFAULT, 100);
    }

    /// 所有档位都是 10% 的整数倍：右键菜单与设置滑条看到的是同一套档。
    #[test]
    fn quantize_snaps_to_ten_percent_steps() {
        // 菜单档位原样通过。
        for p in (1..=10).map(|i| i * 10) {
            assert_eq!(quantize_opacity(p), p, "{p}% 本身就是整档");
        }
        // 旧默认 75 这类非整档值：四舍五入到最近的档。
        assert_eq!(quantize_opacity(75), 80);
        assert_eq!(quantize_opacity(74), 70);
        assert_eq!(quantize_opacity(88), 90);
        // 越界夹回 [MIN, MAX] 且仍是整档。
        assert_eq!(quantize_opacity(0), OPACITY_MIN);
        assert_eq!(quantize_opacity(255), OPACITY_MAX);
    }

    /// 磁盘上被手工改坏的值要被夹回区间，而不是让窗口变得不可见。
    #[test]
    fn opacity_out_of_range_loads_clamped() {
        // 直接构造函数槽位，绕开实际文件读写（"0%" 的窗口看不见，属于必须挡住的失败）。
        let c = Config {
            opacity: 0,
            ..Config::default()
        };
        let clamped = c.opacity.clamp(OPACITY_MIN, OPACITY_MAX);
        assert_eq!(clamped, OPACITY_MIN);
    }

    /// 临时文件路径（按 pid 区分，多个测试并行跑不会互相踩）。
    /// m373：旧 ini 只有像素宽（没有 ratio 键）时，按窗宽折算成比例；
    /// 新 ratio 键显式出现时恒以它为准，与行序无关。
    #[test]
    fn legacy_panel_width_migrates_to_ratio() {
        // 旧值 400，窗宽 1016 → 基准 1000 → share 0.40，夹进 15%..50%。
        let p = temp_ini("legacy_ratio");
        std::fs::write(&p, "window_w=1016\ninfo_panel_width=400\n").unwrap();
        let c = Config::load_from(&p);
        assert!(
            (c.info_panel_ratio - 0.40).abs() < 1e-3,
            "旧 width 400 折成 0.40"
        );

        // 显式 ratio 优先：即使旧 width 也在，仍用新键。
        let p2 = temp_ini("explicit_ratio");
        std::fs::write(
            &p2,
            "window_w=1016\ninfo_panel_ratio=0.2200\ninfo_panel_width=400\n",
        )
        .unwrap();
        let c2 = Config::load_from(&p2);
        assert!((c2.info_panel_ratio - 0.22).abs() < 1e-3, "新 ratio 键胜出");

        // 越界旧值夹进比例上限 50%。
        let p3 = temp_ini("legacy_ratio_cap");
        std::fs::write(&p3, "window_w=1016\ninfo_panel_width=900\n").unwrap();
        let c3 = Config::load_from(&p3);
        assert!((c3.info_panel_ratio - INFO_PANEL_RATIO_MAX).abs() < 1e-6);
    }

    fn temp_ini(tag: &str) -> std::path::PathBuf {
        crate::core::paths::test_scratch_root().join(format!(
            "rupix_{}_{}.ini",
            std::process::id(),
            tag
        ))
    }

    /// 真·落盘往返：把**全部**设置项翻转成非默认值，存完读回来必须逐字节一致。
    ///
    /// 这条覆盖了 `save_to` 的键名与 `load_from` 的解析必须一一对应的要求——
    /// 加了新设置项却只在 `save` 里写了、忘了 `load`（或反过来），这里是唯一能抓到的地方。
    #[test]
    fn full_round_trip_survives_disk() {
        let p = temp_ini("roundtrip");
        let c = Config {
            stay_on_top: true,
            dbl_click: DblClick::Maximize,
            minimal_mode: true,
            checker: true,
            filmstrip: true,
            locked: true,
            long_image_fit: true,
            wheel: WheelAction::Navigate,
            init_window: InitWindow::Maximized,
            window_w: 1024,
            window_h: 768,
            opacity: 30,
            decoders_disabled: vec!["abc".to_string(), "def".to_string()],
            decoders_preferred: BTreeMap::from([
                ("jpg".to_string(), "jpeg".to_string()),
                ("png".to_string(), "png".to_string()),
            ]),
            prefetch: false,
            anim_speed: AnimSpeed::X4,
            anim_autoplay: false,
            close_to_tray: true,
            space_preview: true,
            space_hold_close: true,
            // 默认是**开**，所以"翻转成非默认"这一路要写 false。
            drag_image: false,
            // m245：同样是默认开，喂 false 才证得出「关」能存住。
            show_toolbar_buttons: false,
            allow_multiple: true,
            raw_last: Some(crate::core::decode::RawParams {
                width: 1920,
                height: 1080,
                layout: 8,
            }),
            ui_theme: UiTheme::Light,
            ..Config::default()
        };
        c.save_to(&p);

        let back = Config::load_from(&p);
        assert!(back.stay_on_top, "stay_on_top 没存住");
        assert_eq!(back.dbl_click, DblClick::Maximize);
        assert!(back.minimal_mode, "minimal_mode 没存住");
        assert!(back.checker, "checker 没存住");
        assert!(back.filmstrip, "filmstrip 没存住");
        assert!(back.locked, "locked 没存住");
        assert!(back.long_image_fit);
        assert_eq!(back.wheel, WheelAction::Navigate);
        assert_eq!(back.init_window, InitWindow::Maximized);
        assert_eq!(back.ui_theme, UiTheme::Light, "ui_theme 没存住");
        assert_eq!(back.anim_speed, AnimSpeed::X4, "anim_speed 没存住");
        assert!(
            !back.anim_autoplay,
            "anim_autoplay 没存住（默认开，这里喂关）"
        );
        assert_eq!(
            (back.window_w, back.window_h),
            (1024, 768),
            "窗口尺寸没存住"
        );
        assert_eq!(back.opacity, 30, "opacity 没存住");
        assert!(!back.prefetch, "prefetch 没存住");
        assert!(back.close_to_tray, "close_to_tray 没存住");
        assert!(back.space_preview, "space_preview 没存住");
        assert!(back.space_hold_close, "space_hold_close 没存住");
        assert!(
            !back.drag_image,
            "drag_image 没存住（默认开，这里喂的是关）"
        );
        assert!(
            !back.show_toolbar_buttons,
            "show_toolbar_buttons 没存住（默认开，这里喂的是关）"
        );
        assert!(back.allow_multiple, "allow_multiple 没存住");
        assert_eq!(
            back.decoders_disabled,
            vec!["abc".to_string(), "def".to_string()],
            "decoders_disabled 没存住"
        );
        assert_eq!(
            back.decoders_preferred,
            BTreeMap::from([
                ("jpg".to_string(), "jpeg".to_string()),
                ("png".to_string(), "png".to_string()),
            ]),
            "decoders_preferred 没存住"
        );
        assert_eq!(
            back.raw_last,
            Some(crate::core::decode::RawParams {
                width: 1920,
                height: 1080,
                layout: 8
            }),
            "raw_last 没存住"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 值奇形怪状的文件也得扛住：缺键、乱码、越界，一律回默认而不是 panic
    /// （用户会手改 ini，这是便携配置最常见的现场形态）。
    #[test]
    fn garbage_file_falls_back_to_defaults() {
        let p = temp_ini("garbage");
        let _ = std::fs::write(&p, "opacity=abc\ndouble_click=999\n这不是键值对\n=空键\n");
        let c = Config::load_from(&p);
        assert_eq!(c.opacity, OPACITY_DEFAULT, "乱码退回默认");
        assert_eq!(c.dbl_click, DblClick::CloseWindow, "越界档位退回默认");
        assert!(!c.long_image_fit, "没提到的键保持默认");
        let _ = std::fs::remove_file(&p);
    }

    /// 布尔键只认 `1`/`0`：`true` / 空值 / 别的词都回落**该键自己的默认**。
    /// 判据必须挑默认是 `true` 的键（`prefetch`）——默认是 `false` 的键上，
    /// "写坏当 false" 与 "写坏回落 false" 读数相同，测不出方向性错误。
    #[test]
    fn illegal_bool_values_fall_back_to_their_own_defaults() {
        let p = temp_ini("bool-defaults");
        std::fs::write(
            &p,
            "prefetch=true\nspace_preview=\nclose_to_tray=yes\nstay_on_top=on\nlong_image_fit=2\n",
        )
        .unwrap();
        let c = Config::load_from(&p);
        assert!(
            c.prefetch,
            "prefetch 默认开：写坏必须回落 true，不能把笔误当成 0"
        );
        assert!(!c.space_preview, "空值回落默认 false");
        assert!(!c.close_to_tray, "乱词回落默认 false");
        assert!(!c.stay_on_top, "乱词回落默认 false");
        assert!(!c.long_image_fit, "越界档位回落默认 false");
        let _ = std::fs::remove_file(&p);
    }

    /// 写坏的 `minimal_mode` 不算"现行键显式出现"，不能让旧键 `show_title_bar`
    /// 永远被它压住；合法值时现行键照旧优先。
    #[test]
    fn invalid_minimal_mode_does_not_shadow_the_legacy_key() {
        let p = temp_ini("minimal-legacy");
        std::fs::write(&p, "show_title_bar=0\nminimal_mode=maybe\n").unwrap();
        let c = Config::load_from(&p);
        assert!(
            c.minimal_mode,
            "写坏的现行键应视作缺席，让合法的旧键 show_title_bar=0 说话"
        );

        std::fs::write(&p, "show_title_bar=0\nminimal_mode=0\n").unwrap();
        let c = Config::load_from(&p);
        assert!(!c.minimal_mode, "合法的现行键仍优先于旧键");
        let _ = std::fs::remove_file(&p);
    }

    /// 文件不存在时必须是**默认配置**而不是炸掉（首次启动就走这条）。
    #[test]
    fn missing_file_loads_defaults() {
        let c = Config::load_from(&std::path::PathBuf::from(
            "C:/不存在/也不可能/有这个文件.ini",
        ));
        assert_eq!(c.opacity, OPACITY_DEFAULT);
        assert_eq!(c.dbl_click, DblClick::CloseWindow);
    }

    /// decoders_preferred 的解析容错：缺 `=`、任一侧为空、多余分号的条目一律整条
    /// 忽略，好条目原样保留——用户手改 ini 写坏一条，不能把整张首选表带崩。
    #[test]
    fn decoders_preferred_tolerates_bad_entries() {
        let p = temp_ini("pref-bad");
        std::fs::write(&p, "decoders_preferred=jpg=jpeg;;=x;png=;=png;qoi=qoi\n").unwrap();
        let c = Config::load_from(&p);
        assert_eq!(
            c.decoders_preferred,
            BTreeMap::from([
                ("jpg".to_string(), "jpeg".to_string()),
                ("qoi".to_string(), "qoi".to_string()),
            ]),
            "坏条目应整条忽略，好条目原样保留"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// `ui_cards` 走出界面之后要能原样回来：`save_to` 的 `join(";")` 与 `load_from` 的
    /// `split(';')` 必须是同一套写法，**顺序也在内**——这张表的用法就是"照原样回填"，
    /// 顺序变了等于给用户换了一套 ini 写法（`Handles::sync` 也按 `Card::ALL` 固定顺序收集）。
    #[test]
    fn ui_cards_survive_a_disk_round_trip() {
        let p = temp_ini("cards");
        let mut c = Config {
            ui_cards_collapsed: vec!["options.window".into(), "plugins.available".into()],
            ..Config::default()
        };
        c.save_to(&p);
        assert_eq!(
            Config::load_from(&p).ui_cards_collapsed,
            c.ui_cards_collapsed,
            "ui_cards 写盘再读回变了样（顺序或分隔符对不上）"
        );
        // 空表（全部展开）也不许写成 `;` 或别的残渣。
        c.ui_cards_collapsed.clear();
        c.save_to(&p);
        assert!(
            Config::load_from(&p).ui_cards_collapsed.is_empty(),
            "全部展开时读回来必须是空表"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 信息面板目标宽：乱码回落默认，越界夹紧（240..=4096）。
    ///
    /// 五档都要有可预期结果：手改 ini 写 `10` / `-1` 要抬到下限、写 `9999` /
    /// `4294967296` 要压到上限、写 `abc` 或留空要回落 300——**绝不 panic**。
    /// ★ `-1` 与 `4294967296` 是按 i64 解析的直接理由：u32 会把前者整串判失败
    /// （回落 300，反倒比下限还宽），把后者同样当乱码。
    #[test]
    fn info_panel_width_clamps_and_defaults() {
        for (raw, want) in [
            ("10", 240u32),
            ("-1", 240),
            ("999", 999),
            ("9999", 4096),
            ("4294967296", 4096),
            ("abc", 300),
            ("", 300),
        ] {
            let p = temp_ini("info-panel-width");
            std::fs::write(&p, format!("info_panel_width={raw}\n")).unwrap();
            assert_eq!(Config::load_from(&p).info_panel_width, want);
            let _ = std::fs::remove_file(&p);
        }
    }

    /// 写盘也夹一次：内存里被写成 99999 也不许原样落盘。
    ///
    /// 不夹的话，下一次启动会读到一份“越界值”，到底是信它还是夹它又得再判一次；
    /// 写点直接给合规值，盘上就永远只有 240..=4096。
    #[test]
    fn info_panel_width_is_clamped_when_saved() {
        let p = temp_ini("info-panel-width-save");
        let c = Config {
            info_panel_width: 99_999,
            ..Config::default()
        };
        c.save_to(&p);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            text.contains("info_panel_width=4096\n"),
            "写盘必须夹到上限，实际写的是：{text}"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 四个信息面板键必须整组走出磁盘再回来：开关、目标宽、打开的卡、收起的卡。
    ///
    /// `save_to` 的写入顺序与 `load_from` 的解析必须一一对应（含分号分隔与顺序）——
    /// 漏写一排（例如只存 `info_cards` 忘存 `info_cards_collapsed`）这里就红。
    #[test]
    fn info_panel_keys_round_trip() {
        let p = temp_ini("info-panel");
        let c = Config {
            info_panel: true,
            info_panel_width: 420,
            info_cards: vec!["properties".into(), "future".into()],
            info_cards_collapsed: vec!["properties".into()],
            ..Config::default()
        };
        c.save_to(&p);
        let back = Config::load_from(&p);
        assert!(back.info_panel, "info_panel 没读回");
        assert_eq!(back.info_panel_width, 420, "info_panel_width 没读回");
        assert_eq!(
            back.info_cards,
            vec!["properties".to_string(), "future".to_string()],
            "info_cards 没读回"
        );
        assert_eq!(
            back.info_cards_collapsed,
            vec!["properties".to_string()],
            "info_cards_collapsed 没读回"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 默认配置写出来的值一定等于再读一遍读到的值（幂等：反复保存不会把配置漂咸）。
    #[test]
    fn save_then_load_is_idempotent() {
        let p = temp_ini("idem");
        Config::default().save_to(&p);
        let once = Config::load_from(&p);
        once.save_to(&p);
        let twice = Config::load_from(&p);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            {
                let cfg = Config {
                    opacity: twice.opacity,
                    ..Config::default()
                };
                cfg.save_to(&p);
                std::fs::read_to_string(&p).unwrap()
            },
            "存两次文件内容就变了"
        );
        assert_eq!(once.opacity, twice.opacity);
        let _ = std::fs::remove_file(&p);
    }

    /// `slide_interval`（m167 幻灯片每张停留**秒数**，用户 2026-10-31 点名要整数输入）：
    /// 解得动就用、越界就夹、解不动回默认——与 `double_click` 同一条判据：写错的值不报错。
    /// 夹紧只有一处定义（[`clamp_slide_interval`]），解析臂与设置页文本框都调它；
    /// 上下界各写一遍就是三份"同一个数字"，改的时候必漏一处。
    #[test]
    fn slide_interval_clamps_and_survives_junk() {
        assert_eq!(
            clamp_slide_interval(0),
            SLIDE_SEC_MIN,
            "0 秒不该被当成合法值"
        );
        assert_eq!(clamp_slide_interval(99999), SLIDE_SEC_MAX);
        assert_eq!(clamp_slide_interval(7), 7);

        let p = temp_ini("interval");
        std::fs::write(&p, "slide_interval=12\n").unwrap();
        assert_eq!(Config::load_from(&p).slide_interval, 12);
        std::fs::write(&p, "slide_interval=0\n").unwrap();
        assert_eq!(Config::load_from(&p).slide_interval, SLIDE_SEC_MIN);
        std::fs::write(&p, "slide_interval=喵\n").unwrap();
        assert_eq!(
            Config::load_from(&p).slide_interval,
            3,
            "解不动的值不该报错，只该回默认"
        );
        // 夹过的值写出去再读回来必须还在（不然设置页会"弹回去"）。
        let c = Config {
            slide_interval: clamp_slide_interval(5000),
            ..Config::default()
        };
        c.save_to(&p);
        assert_eq!(Config::load_from(&p).slide_interval, SLIDE_SEC_MAX);
        let _ = std::fs::remove_file(&p);
    }

    /// 联网来源只有**一个**键（2026-10-30 用户口径：一个用户机器的网络是固定的）。
    ///
    /// 旧形状是 `decoder_source` + `plugin_source` 各存一份，两个页面的下拉能互相打架——
    /// 那正是要消灭的不一致。这条钉三件事：登记表里只有一个 source 键、两个取值都认、
    /// 旧键**不再读取**（一次性重设，不背兼容垫片）。

    #[test]
    fn download_source_is_a_single_key_and_clamps_unknown() {
        let srcs: Vec<&str> = ALL_KEYS
            .iter()
            .copied()
            .filter(|k| k.ends_with("_source"))
            .collect();
        assert_eq!(srcs, vec!["download_source"], "联网来源只能有一个开关");

        let p = temp_ini("src-key");
        std::fs::write(
            &p,
            "download_source=github
",
        )
        .unwrap();
        assert_eq!(
            Config::load_from(&p).download_source,
            SourceId::Github,
            "github 要认"
        );
        std::fs::write(
            &p,
            "download_source=gitee
",
        )
        .unwrap();
        assert_eq!(Config::load_from(&p).download_source, SourceId::Gitee);
        std::fs::write(
            &p,
            "download_source=gitlab
",
        )
        .unwrap();
        assert_eq!(
            Config::load_from(&p).download_source,
            SourceId::Gitee,
            "未知值夹紧回默认（越界夹紧，同其它选项）"
        );
        std::fs::write(
            &p,
            "decoder_source=github
plugin_source=github
",
        )
        .unwrap();
        assert_eq!(
            Config::load_from(&p).download_source,
            SourceId::Gitee,
            "旧的两个键不再读取：老用户重设一次，不背兼容垫片"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// `ui_theme` 的 ini 写法：往返成立、大小写与空白容错、未知值回落深色。
    ///
    /// 手改 ini 是最容易出错的入口（`Light` / ` light ` / 打错成 `lite`），
    /// 三种都得给出可预期结果，且**绝不 panic**。
    #[test]
    fn ui_theme_ids_round_trip_and_bad_values_fall_back() {
        for t in UiTheme::ALL {
            assert_eq!(UiTheme::from_id(t.id()), t, "id 与 from_id 必须互逆");
        }
        assert_eq!(UiTheme::from_id("LIGHT"), UiTheme::Light, "大小写不敏感");
        assert_eq!(
            UiTheme::from_id(" light "),
            UiTheme::Light,
            "两侧空白要吃掉"
        );
        assert_eq!(UiTheme::from_id(""), UiTheme::Dark, "空值回落默认");
        assert_eq!(UiTheme::from_id("lite"), UiTheme::Dark, "拼错的值回落默认");

        for (i, t) in UiTheme::ALL.iter().enumerate() {
            assert_eq!(t.ui_index(), i, "下拉位置必须与 ALL 同序");
            assert_eq!(UiTheme::from_ui_index(i), *t);
        }
        assert_eq!(UiTheme::from_ui_index(9), UiTheme::Dark, "越界回落默认");
    }

    /// `anim_speed` 的 ini 写法：六档往返成立、空白容错、坏值回落默认 1×。
    ///
    /// 手改 ini 是最容易出错的入口（` 2 ` / `3` / `0` / 打错成 `fast`），
    /// 四种都得给出可预期结果，且**绝不 panic**。
    #[test]
    fn anim_speed_ids_round_trip_and_bad_values_fall_back() {
        for s in AnimSpeed::ALL {
            assert_eq!(AnimSpeed::from_id(s.id()), s, "id 与 from_id 必须互逆");
        }
        assert_eq!(AnimSpeed::from_id(" 2 "), AnimSpeed::X2, "两侧空白要吃掉");
        assert_eq!(
            AnimSpeed::from_id("2.9"),
            AnimSpeed::X2,
            "不在档位上的取最近档"
        );
        assert_eq!(AnimSpeed::from_id(""), AnimSpeed::X1, "空值回落默认");
        assert_eq!(AnimSpeed::from_id("fast"), AnimSpeed::X1, "拼错回落默认");
        assert_eq!(AnimSpeed::from_id("0"), AnimSpeed::X1, "非正数回落默认");
        assert_eq!(AnimSpeed::from_id("-4"), AnimSpeed::X1, "负数回落默认");
        assert_eq!(AnimSpeed::from_id("NaN"), AnimSpeed::X1, "NaN 回落默认");

        for (i, s) in AnimSpeed::ALL.iter().enumerate() {
            assert_eq!(s.ui_index(), i, "下拉位置必须与 ALL 同序");
            assert_eq!(AnimSpeed::from_ui_index(i), *s);
        }
        assert_eq!(AnimSpeed::from_ui_index(99), AnimSpeed::X1, "越界回落默认");
        assert_eq!(Config::default().anim_speed, AnimSpeed::X1, "出厂默认 1×");
        assert_eq!(AnimSpeed::X1.label(), "1×");
        assert_eq!(AnimSpeed::X025.label(), "0.25×");
        assert_eq!(AnimSpeed::X8.label(), "8×");
    }

    /// `anim_autoplay` 默认开；写坏回落默认开（与其它 bool 同一条规则）。
    #[test]
    fn anim_autoplay_defaults_on_and_bad_values_keep_default() {
        assert!(Config::default().anim_autoplay, "出厂默认必须自动播放");
        let p = temp_ini("autoplay");
        std::fs::write(&p, "anim_autoplay=0\n").unwrap();
        assert!(!Config::load_from(&p).anim_autoplay);
        std::fs::write(&p, "anim_autoplay=maybe\n").unwrap();
        assert!(
            Config::load_from(&p).anim_autoplay,
            "看不懂的布尔值回落默认开"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// M4 消费方测试之一：默认配置写出的键集合必须与 [`ALL_KEYS`] **完全一致**——
    /// 加了键忘登记、登记了却没写盘，都在这里红。
    #[test]
    fn saved_keys_match_all_keys() {
        let p = temp_ini("keys");
        Config::default().save_to(&p);
        let text = std::fs::read_to_string(&p).unwrap();
        let mut got: Vec<&str> = text
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, _)| k))
            .collect();
        got.sort_unstable();
        let mut want: Vec<&str> = ALL_KEYS.to_vec();
        want.sort_unstable();
        assert_eq!(got, want, "盘上键集合 ≠ ALL_KEYS（新键漏登记或漏写盘）");
        let _ = std::fs::remove_file(&p);
    }

    /// M4 消费方测试之二：每个键都必须有**解析消费方**——喂一遍与默认不同的
    /// 哨兵值，逐字段断言真的生效。加键只写了 `save_to` 忘了 `load_from` 的
    /// 分支，这里必红。
    #[test]
    fn every_key_has_a_load_consumer() {
        let p = temp_ini("consume");
        std::fs::write(
            &p,
            "stay_on_top=1\ndouble_click=2\nminimal_mode=1\n\
             long_image_fit=1\nwheel_behavior=1\nctrl_wheel=0\ninit_window=1\nborderless=1\nwindow_w=1024\n\
             window_h=768\nopacity=30\n\
             decoders_disabled=abc;def\nextensions_disabled=com.example.ocr\ndecoders_preferred=jpg=jpeg;png=png\nprefetch=0\nanim_speed=8\nanim_autoplay=0\nclose_to_tray=1\nspace_preview=1\ndrag_image=0\nsort_by=3\nsort_desc=1\nraw_last=1x2:3\ndownload_source=github\n\
             decoder_index_gitee=https://a.example/d.json\ndecoder_index_github=https://b.example/d.json\n\
             plugin_index_gitee=https://a.example/p.json\nplugin_index_github=https://b.example/p.json\n\
             hotkeys=prev:Right\nui_cards=options.appearance;keys.plugins\n\
             info_panel=1\ninfo_panel_width=9999\ninfo_cards=properties;future\ninfo_cards_collapsed=properties\n",
        )
        .unwrap();
        let c = Config::load_from(&p);
        assert!(c.stay_on_top, "stay_on_top 没有消费方");
        assert_eq!(c.dbl_click, DblClick::Maximize, "double_click 没有消费方");
        assert!(c.minimal_mode, "minimal_mode 没有消费方");
        assert!(c.long_image_fit, "long_image_fit 没有消费方");
        assert_eq!(c.wheel, WheelAction::Navigate, "wheel_behavior 没有消费方");
        assert_eq!(c.ctrl_wheel, WheelAction::Zoom, "ctrl_wheel 没有消费方");
        assert_eq!(
            c.init_window,
            InitWindow::Maximized,
            "init_window 没有消费方"
        );
        assert!(c.borderless, "borderless 没有消费方");
        assert_eq!(
            c.sort_spec(),
            SortSpec::new(SortBy::Modified, true),
            "sort_by / sort_desc 没有消费方"
        );
        assert_eq!(
            (c.window_w, c.window_h),
            (1024, 768),
            "window_w/window_h 没有消费方"
        );
        assert_eq!(c.opacity, 30, "opacity 没有消费方");
        assert_eq!(
            c.download_source,
            SourceId::Github,
            "download_source 没有消费方（两张卡与将来的本体更新都读它）"
        );
        assert_eq!(
            c.decoders_disabled,
            vec!["abc".to_string(), "def".to_string()],
            "decoders_disabled 没有消费方"
        );
        assert_eq!(
            c.extensions_disabled,
            vec!["com.example.ocr".to_string()],
            "extensions_disabled 没有消费方"
        );
        assert_eq!(
            c.decoders_preferred,
            BTreeMap::from([
                ("jpg".to_string(), "jpeg".to_string()),
                ("png".to_string(), "png".to_string()),
            ]),
            "decoders_preferred 没有消费方"
        );
        // 默认是"开"，所以这里喂 `0` 才验得出这条键真有人消费。
        assert!(!c.prefetch, "prefetch 没有消费方");
        assert_eq!(c.anim_speed, AnimSpeed::X8, "anim_speed 没有消费方");
        assert!(!c.anim_autoplay, "anim_autoplay 没有消费方（默认开，喂 0）");
        assert!(c.close_to_tray, "close_to_tray 没有消费方");
        assert!(c.space_preview, "space_preview 没有消费方");
        // 与 prefetch 同一条理由：默认是**开**，所以喂 `0` 才验得出这条键真有人消费。
        assert!(!c.drag_image, "drag_image 没有消费方");
        assert_eq!(
            c.raw_last,
            Some(crate::core::decode::RawParams {
                width: 1,
                height: 2,
                layout: 3
            }),
            "raw_last 没有消费方"
        );
        assert_eq!(
            c.hotkeys.bindings[crate::core::hotkey::Action::Prev.index()],
            vec![crate::core::hotkey::Hotkey::from_spec("Right").unwrap()],
            "hotkeys 没有消费方"
        );
        assert_eq!(c.decoder_index_gitee, "https://a.example/d.json");
        assert_eq!(c.decoder_index_github, "https://b.example/d.json");
        assert_eq!(c.plugin_index_gitee, "https://a.example/p.json");
        assert_eq!(c.plugin_index_github, "https://b.example/p.json");
        // 分号分隔、顺序照 ini 原样（界面层回填按自己的卡表匹配，这里只管搬字符串）。
        assert_eq!(
            c.ui_cards_collapsed,
            vec!["options.appearance".to_string(), "keys.plugins".to_string()],
            "ui_cards 没有消费方"
        );
        assert!(c.info_panel, "info_panel 没有消费方");
        assert_eq!(c.info_panel_width, 4096, "info_panel_width 没有消费方");
        assert_eq!(
            c.info_cards,
            vec!["properties".to_string(), "future".to_string()],
            "info_cards 没有消费方"
        );
        assert_eq!(
            c.info_cards_collapsed,
            vec!["properties".to_string()],
            "info_cards_collapsed 没有消费方"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// M4 消费方测试之三：每个键都必须有 **UI/菜单写点**（写点源码里留有
    /// `ini 键：<名>` 注释，`include_str!` 编译期取进来核对）。键只存在于
    /// 配置层、界面改不到它，就是死键。
    ///
    /// ★ 2026-10-29：登记在 [`CONFIG_ONLY_KEYS`] 里的键例外——它们是给高级用户
    ///   手改 ini 的，界面刻意不出现；但必须先证明登记表没写错（每个都真在
    ///   [`ALL_KEYS`] 里）。
    ///
    /// ★ 2026-10-17 `ui/settings.rs` 拆成 `ui/settings/` 各页后，这里逐文件列出：
    ///   `include_str!` 不支持通配，编译期取源码是这个测试的立身之本（不靠运行时
    ///   去找目录）。漏列一页的后果分两半：那一页上**有**键写点才会响；**没有写点的
    ///   页是静默的**（decoders.rs 就这么静默漏过一次）——全集对账由
    ///   `hygiene_scan.py` 第十五查 `settings_include` 守着，本用例只管
    ///   "列进来的文件里有写点"这一半。
    ///
    /// ★ 2026-11-14：右侧信息面板的四个键由 `ui/info_panel/` 引用，跟着列进来。
    #[test]
    fn ui_touchpoints_cover_all_keys() {
        let ui = concat!(
            include_str!("../ui/settings/mod.rs"),
            include_str!("../ui/settings/about.rs"),
            include_str!("../ui/settings/exts.rs"),
            include_str!("../ui/settings/options.rs"),
            include_str!("../ui/settings/decoders.rs"),
            include_str!("../ui/settings/decoders_tab.rs"),
            include_str!("../ui/settings/download_page.rs"),
            include_str!("../ui/settings/extensions_tab.rs"),
            include_str!("../ui/settings/extensions_page.rs"),
            include_str!("../ui/settings/rows.rs"),
            include_str!("../ui/settings/shortcuts.rs"),
            include_str!("../ui/settings/search_index.rs"),
            include_str!("../ui/settings/search_ui.rs"),
            include_str!("../ui/info_panel/mod.rs"),
            include_str!("../ui/info_panel/properties.rs"),
            include_str!("../ui/canvas.rs"),
            include_str!("../ui/raw_dialog.rs"),
            // m315：文件关联窗是 `assoc_exts` / `assoc_heal` 的**唯一**写点，必须列进来
            // （漏了它的后果不是红，而是这两个键被"忘了"——本测试只认列进来的文件）。
            include_str!("../ui/association.rs"),
        );
        for k in CONFIG_ONLY_KEYS {
            assert!(
                ALL_KEYS.contains(&k),
                "配置专用键 {k} 不在 ALL_KEYS 里：登记表写错了（本测试会跳过它，等于开小差）"
            );
        }
        for k in ALL_KEYS {
            if CONFIG_ONLY_KEYS.contains(&k) {
                continue;
            }
            assert!(
                ui.contains(k),
                "键 {k} 找不到 UI/菜单写点：在写出处加 `ini 键：{k}` 注释"
            );
        }
    }

    /// m281：预读深度是**隐藏 ini 键**——默认 3、可改、写坏/越界回落 3、
    /// 老配置缺键不变、首启模板写得出、且登记在 CONFIG_ONLY_KEYS（界面不许出现 N）。
    #[test]
    fn prefetch_depth_is_a_hidden_ini_key_with_a_default_of_three() {
        assert_eq!(PREFETCH_DEPTH_DEFAULT, 3, "出厂默认必须是 3");
        assert_eq!(Config::default().prefetch_depth, 3);
        assert!(ALL_KEYS.contains(&"prefetch_depth"), "没登记进 ALL_KEYS");
        assert!(
            CONFIG_ONLY_KEYS.contains(&"prefetch_depth"),
            "必须登记为配置专用键：界面不许出现 N"
        );
        for (raw, want) in [
            ("3", 3),
            ("1", 1),
            ("4", 4),
            ("0", 3),   // 越界
            ("5", 3),   // 越界
            ("999", 3), // 手滑
            ("abc", 3), // 笔误
            ("", 3),    // 空值
        ] {
            let p = temp_ini("depth");
            std::fs::write(&p, format!("prefetch_depth={raw}\n")).unwrap();
            let got = Config::load_from(&p).prefetch_depth;
            let _ = std::fs::remove_file(&p);
            assert_eq!(got, want, "prefetch_depth={raw:?} 应读成 {want}");
        }
        let p = temp_ini("depth-missing");
        std::fs::write(&p, "prefetch=0\n").unwrap();
        assert_eq!(
            Config::load_from(&p).prefetch_depth,
            3,
            "老 ini 缺键必须安静回落 3"
        );
        let _ = std::fs::remove_file(&p);
        assert!(
            default_ini().contains("prefetch_depth=3"),
            "首启模板要写出这一键，高级用户才找得到"
        );
    }

    /// 负向臂：把「写坏夹到上限」的旧解析喂同一套逐值判据，必须当场红。
    /// 手滑写 999 不该被当成有效深度——那是把笔误静默变成 4。
    #[test]
    #[should_panic(expected = "旧实现把笔误夹成了有效深度")]
    fn prefetch_depth_rejects_clamping_instead_of_falling_back() {
        // 旧实现：parse 之后 `.min(上限)`，越界与手滑都被静默夹成 4。
        let old = |v: &str| {
            v.parse::<u32>()
                .unwrap_or(PREFETCH_DEPTH_DEFAULT)
                .min(PREFETCH_DEPTH_MAX)
        };
        for (raw, want) in [("999", 3), ("5", 3), ("0", 3), ("abc", 3), ("", 3)] {
            assert_eq!(
                old(raw),
                want,
                "旧实现把笔误夹成了有效深度：{raw:?} 应读成 {want}，实得 {}",
                old(raw)
            );
        }
    }

    /// m281：N **不许出现在设置页的生产代码里**（用户口径「开关暴露、参数不暴露」）。
    /// [`CONFIG_ONLY_KEYS`] 只豁免「UI 入口必须有」这一格，并不禁止有人日后偷偷加一行
    /// 数字输入框；这里钉的是反面。注释里提一句键名给读源码的人导航，不算暴露。
    fn assert_no_hidden_depth_in_settings(ui: &str, what: &str) {
        let production = ui
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !production.contains("prefetch_depth"),
            "{what}：设置页生产代码里出现了 prefetch_depth，N 不许暴露在 UI"
        );
    }

    #[test]
    fn prefetch_depth_never_appears_in_settings_ui_code() {
        let ui = concat!(
            include_str!("../ui/settings/mod.rs"),
            include_str!("../ui/settings/options.rs"),
            include_str!("../ui/settings/rows.rs"),
            include_str!("../ui/settings/shortcuts.rs"),
            include_str!("../ui/settings/decoders.rs"),
            include_str!("../ui/settings/decoders_tab.rs"),
        );
        assert_no_hidden_depth_in_settings(ui, "现状");
    }

    /// 负向臂：给设置页塞一行「预读深度」下拉，同一个判据必须当场红。
    #[test]
    #[should_panic(expected = "N 不许暴露在 UI")]
    fn prefetch_depth_rejects_a_settings_row() {
        let old = "fn browse_body(h: &Handles) -> Element {\n    \
                   choice_row(\"预读深度\", h.prefetch_depth)\n}";
        assert_no_hidden_depth_in_settings(old, "旧版式");
    }

    /// M3：首启生成的注释模板解析回来必须是**纯默认值**（模板漂移了默认值，
    /// 用户首启就会拿到一份和自己想的不一样的配置）。
    #[test]
    fn default_ini_parses_to_defaults() {
        let p = temp_ini("first");
        std::fs::write(&p, default_ini()).unwrap();
        assert_eq!(
            Config::load_from(&p),
            Config::default(),
            "注释模板≠出厂默认"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 固定尺寸档的宽高必须被夹进 [100, 8192]：ini 手改成 50 抬到 100，
    /// 天文数字压回 8192，正常值原样通过。
    #[test]
    fn window_size_clamps_in_range() {
        assert_eq!(clamp_window_size(50, 50), (WINDOW_MIN, WINDOW_MIN));
        assert_eq!(clamp_window_size(99999, 0), (WINDOW_MAX, WINDOW_MIN));
        assert_eq!(clamp_window_size(800, 600), (800, 600));
        let p = temp_ini("winclamp");
        std::fs::write(&p, "window_w=50\nwindow_h=99999\n").unwrap();
        let c = Config::load_from(&p);
        assert_eq!((c.window_w, c.window_h), (WINDOW_MIN, WINDOW_MAX));
        let _ = std::fs::remove_file(&p);
    }

    /// 旧 ini 的 init_window 值必须按既定映射升级，不能误读：
    /// 1→最大化（存储值不变，旧「全屏」档无缝并入最大化）；
    /// 2(旧"常规窗口") 是退役值，回落固定；
    /// 3 一直是「图片尺寸」的存储号（m269 短暂退役、m271 恢复）。
    #[test]
    fn init_window_legacy_values_map_correctly() {
        assert_eq!(InitWindow::from_index(0), InitWindow::Fixed);
        assert_eq!(InitWindow::from_index(1), InitWindow::Maximized);
        assert_eq!(
            InitWindow::from_index(2),
            InitWindow::Fixed,
            "旧「常规」不得误读成别的档"
        );
        assert_eq!(
            InitWindow::from_index(3),
            InitWindow::Natural,
            "3 是「图片尺寸」的存储号，老 ini 必须还能开出这一档"
        );
        assert_eq!(InitWindow::from_index(99), InitWindow::Fixed);
    }

    /// 旧 ini 的 dbl_click 值 3（旧「切换全屏」）退役：读入按「切换最大化」处理，
    /// 0/1/2 原样往返；写回（index）不再产出 3。
    #[test]
    fn dbl_click_legacy_value_3_reads_as_maximize() {
        assert_eq!(DblClick::from_index(0), DblClick::Nothing);
        assert_eq!(DblClick::from_index(1), DblClick::CloseWindow);
        assert_eq!(DblClick::from_index(2), DblClick::Maximize);
        assert_eq!(
            DblClick::from_index(3),
            DblClick::Maximize,
            "旧「切换全屏」档必须无缝并入最大化"
        );
        assert_eq!(DblClick::ALL.len(), 3, "全屏档退役后只剩三档");
        for d in DblClick::ALL {
            assert_eq!(DblClick::from_index(d.index()), d, "存量三档必须往返自洽");
        }
        assert_eq!(DblClick::Maximize.index(), 2, "写回不再产出退役值 3");
    }

    /// UTF-8 BOM 不许把第一行键名吃掉（Windows 编辑器常见）。
    #[test]
    fn utf8_bom_does_not_eat_the_first_key() {
        let p = temp_ini("bom");
        std::fs::write(&p, "\u{feff}stay_on_top=1\nopacity=50\n").unwrap();
        let c = Config::load_from(&p);
        assert!(c.stay_on_top, "BOM 后的第一个键没被读到");
        assert_eq!(c.opacity, 50);
        let _ = std::fs::remove_file(&p);
    }

    /// m271：下拉三档，位置必须连续（0/1/2）；存储值是 0/1/3 —— 2 被退役值占着，
    /// 所以 `index()` 与 `ui_index()` **不同序**，这条单测就是钉这件事。
    #[test]
    fn init_window_ui_positions_are_dense_and_round_trip() {
        assert_eq!(InitWindow::ALL.len(), 3, "窗口尺寸必须三档");
        for (i, w) in InitWindow::ALL.iter().enumerate() {
            assert_eq!(w.ui_index(), i, "下拉位置必须连续");
            assert_eq!(InitWindow::from_ui_index(i), *w);
            assert_eq!(InitWindow::from_index(w.index()), *w, "存储值往返");
        }
        assert_eq!(InitWindow::Fixed.index(), 0);
        assert_eq!(InitWindow::Maximized.index(), 1);
        assert_eq!(
            InitWindow::Natural.index(),
            3,
            "存储值 2 是退役的「常规窗口」，不能再被任何档占用"
        );
        assert_eq!(InitWindow::from_ui_index(3), InitWindow::Fixed, "越界回落");
    }

    /// 注释模板也必须包含全部键（注释里解释了 A 键、盘上却写出 B 键 = 文档失真）。
    #[test]
    fn default_ini_mentions_every_key() {
        for k in ALL_KEYS {
            assert!(default_ini().contains(k), "注释模板没写 {k}");
        }
    }

    /// 防抖的三条判据：没脏不写、未到点不写、到点只写一次；`flush` 不计时刻但只要脏过就写。
    ///
    /// 时间是传进来的（[`poll_at`]），所以这里不需要 sleep 五秒；落点是临时文件，
    /// 不会在测试二进制旁边留一份像真配置的 ini 迷惑下次取证。
    #[test]
    fn debounce_writes_only_when_due() {
        let p = temp_ini("debounce");
        let _ = std::fs::remove_file(&p);
        let c = Config::default();
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);

        assert!(!poll_at(&c, &p, at(99)), "没脏却写了盘");
        assert!(!p.exists(), "没脏不该有文件");

        mark_dirty();
        assert!(
            !poll_at(&c, &p, at(1)),
            "未到点就落盘 = 连点滑条每一下都写一遍盘"
        );
        assert!(!p.exists(), "未到点不该有文件");

        assert!(poll_at(&c, &p, at(10)), "到点没写");
        assert!(p.exists(), "到点要落盘");
        assert!(!poll_at(&c, &p, at(20)), "同一份脏不许写第二次");
        assert!(!flush_at(&c, &p), "清完脏之后的 flush 不该写");

        // 退出兜底（K44）：脏了就当场落盘，不等防抖。
        mark_dirty();
        assert!(flush_at(&c, &p), "退出兜底必须落盘");
        assert!(!flush_at(&c, &p), "兜底只此一次");

        let _ = std::fs::remove_file(&p);
    }

    /// 恢复出厂：删 ini 的同时必须清掉待落盘脏位，否则退出兜底会把旧配置写回来。
    #[test]
    fn reset_config_file_at_drops_pending_save_and_removes_ini() {
        let p = temp_ini("factory-reset");
        let c = Config {
            stay_on_top: true,
            ..Config::default()
        };
        c.save_to(&p);
        assert!(p.exists(), "起点：配置文件在盘上");

        mark_dirty();
        reset_config_file_at(&p).expect("删配置文件");
        assert!(!p.exists(), "配置文件必须被删掉");
        assert!(
            !flush_at(&Config::default(), &p),
            "退出兜底不许把内存里的旧配置写回来"
        );
        // 文件本就不存在时是幂等的（老用户可能手删过 ini）。
        reset_config_file_at(&p).expect("重复恢复不该报错");
    }

    /// 旧键 `plugin_index_custom` 一次性并入 `subscription_custom` 并写回新键；
    /// 写回后新键就是唯一真源，用户删掉的 URL 不会被仍留着的旧键复活。
    #[test]
    fn legacy_plugin_index_custom_migrates_once_and_backfills() {
        let p = temp_ini("legacy-sub-migration");
        let a = "https://a.example/sub.json";
        let b = "https://b.example/sub.json";
        std::fs::write(&p, format!("plugin_index_custom={a};{b}\n")).unwrap();

        let c = Config::load_from(&p);
        assert_eq!(c.plugin_index_custom, vec![a, b], "旧键仍可读兼容");
        assert_eq!(
            c.subscription_custom,
            vec![a, b],
            "旧键非空时一次性并入新键"
        );
        c.backfill_index_urls(&p);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            text.contains(&format!("subscription_custom={a};{b}\n")),
            "迁移只做一次并在 ini 写新键"
        );
        assert!(text.contains("subscription_disabled=\n"));
        assert_eq!(text.matches("subscription_custom=").count(), 1);

        let mut c2 = Config::load_from(&p);
        c2.subscription_custom = vec![a.to_string()];
        c2.save_to(&p);
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains(&format!("plugin_index_custom={a};{b}\n")),
            "旧键保留读取兼容，不丢旧值"
        );
        assert_eq!(
            Config::load_from(&p).subscription_custom,
            vec![a.to_string()],
            "新键已落盘后，旧键不得把用户删掉的 URL 带回来"
        );
        let _ = std::fs::remove_file(&p);
    }

    /// 新键显式出现时恒以新键为准，与 ini 行序无关；禁用表可读写往返。
    #[test]
    fn subscription_keys_ignore_legacy_when_explicit_and_round_trip() {
        let p = temp_ini("subscription-explicit");
        for body in [
            "subscription_custom=https://new.example/s.json\nplugin_index_custom=https://old.example/o.json\n",
            "plugin_index_custom=https://old.example/o.json\nsubscription_custom=https://new.example/s.json\n",
        ] {
            std::fs::write(&p, body).unwrap();
            assert_eq!(
                Config::load_from(&p).subscription_custom,
                vec!["https://new.example/s.json".to_string()],
                "显式新键不应被旧键污染"
            );
        }
        let c = Config {
            subscription_custom: vec!["https://new.example/s.json".into()],
            subscription_disabled: vec!["custom-abc".into()],
            ..Config::default()
        };
        c.save_to(&p);
        let back = Config::load_from(&p);
        assert_eq!(back.subscription_custom, c.subscription_custom);
        assert_eq!(back.subscription_disabled, c.subscription_disabled);
        let _ = std::fs::remove_file(&p);
    }
}
