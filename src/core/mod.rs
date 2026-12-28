//! core 层模块声明：**纯逻辑，不许碰窗口、不许碰框架**。
//!
//! 本层的判据只有一条——**离屏能跑**：单测不建窗、不装解码栈也能把这里全部跑完。
//! 因此禁引 `windui` / `windows`（由 `build/layering_scan.py` 机器执行），也**不 import
//! 任何解码器**：解码走本层自己声明的 [`decode::DecodeBackend`] trait（消费方定义契约），
//! 实现由 `crate::decoders::Host` 在运行期注入（见 `src/lib.rs::install_decode_stack`）。
//!
//! 本文件只做**声明**：每个 `pub mod` 后面那行 `///` 是它在分层图里的职责。
//! 想实现什么请进对应文件——这里不放任何函数体（与 CurSeen 的 `core/mod.rs` 同款：
//! 声明 + 一行职责，零实现）。

/// 解码器 ABI 的宿主侧镜像（`#[repr(C)]` 结构 + 错误码 + 编译期断言）。
pub mod abi;
/// 开放动作层的纯契约：manifest `actions`、参数校验与工具入参投影（离屏可测）。
pub mod action;
/// 压缩包来源：容器递归展平成一层真实文件，供 `Gallery` 按目录清单消费（离屏可测）。
pub mod archive;
pub mod b64;
pub mod config;
pub mod decode;
pub mod decode_watchdog;
/// 档位本地派生：把"从原图档重采样一档像素"这件按源尺寸计价的活儿交给一条专属线程，
/// 换档时 UI 线程只投递不换图（M2，实测一次 36MP 重采样要在调用线程上花 0.12–0.13 s）。
pub mod derive;
/// 下载目录统一视图模型：旧清单归一、订阅合并与安装态投影（不碰网络与文件）。
pub mod download;
pub mod error;
/// 非解码器扩展的纯数据模型：manifest / 能力 / 类型（不碰文件系统与 UI）。
pub mod ext;
/// 扩展进程的请求/响应 JSON 契约（传输层无关）。
pub mod ext_protocol;
/// 一次插件运行的结构化身份、闭合结果与失败阶段（运行审计的纯数据词汇）。
pub mod ext_run;
/// 左侧文件列表的纯逻辑（m366）：条目模型、进层/回层、包含匹配与可见行窗口；离屏可测。
pub mod file_list;
pub mod formats;
pub mod gallery;
/// 生成能力的纯契约：动作声明、候选图片验证、显式保存计划与结果复用（离屏可测）。
pub mod generator;
pub mod geometry;
/// 快捷键数据模型与匹配：动作枚举、单条快捷键、整组绑定（INI 落盘见 `config`）。
pub mod hotkey;
/// 极简 JSON 解析（只为读解码器清单；无 serde 依赖，带深度上限与 UTF-8 校验）。
pub mod json;
/// 操作账本的纯事件模型与 JSONL 单行编码（不碰文件、不读时钟）。
pub mod oplog;
/// 便携模式的唯一落点（exe 同级目录）。config 与 panic_guard 都从这里取路径。
pub mod paths;
/// 开放动作的窄链结果复用：候选 ResourceRef、按类型绑定与失败清理（离屏可测）。
pub mod pipeline;
pub mod pixels;
/// 阅读位置记忆（`<exe>/reading.txt`，最多 200 本）：按"书"记当前项 / 帧页 /
/// 视图，供重开恢复；记录点在 `runtime` 防抖，恢复在 `Viewer::open`。
pub mod reading;
/// 最近打开的文件（`<exe>/recent.txt`，最多 100 条）：只服务右键「最近 ▸」，
/// 不做书签 / 会话恢复 / 启动页；记录点在 `viewer::Viewer::open` 成功之后。
pub mod recent;
/// 会话租约、长任务事件、面板生命周期与声明式视图模型的纯契约（离屏可测）。
pub mod session;
/// 设置全局搜索的纯逻辑（m363）：索引条目、匹配排序、跳转解析；只读、离屏可测。
pub mod settings_search;
/// 统一订阅目录的纯模型：JSON v2 解析、镜像合并与一行摘要（不碰网络与文件）。
pub mod subscription;
/// 不可信展示文本的单行净化与 UTF-8 安全截断（去终端转义/双向控制）。
pub mod text_safe;
/// 用户配色主题文件解析：`<exe>/theme/*.ini` 的别名/直值解析与目录发现（离屏可测）。
pub mod theme_file;
/// 缩略图条的后台解码账本（在途请求 + 内存缓存 + LRU 淘汰）。
pub mod thumbs;
/// UI 自测通道的纯逻辑（m353）：状态快照结构 + 一行 JSON + 注入事件白名单。
/// 不碰管道 / 窗口 / 配置，单测无头可跑；IPC 接线在阶段②。
pub mod ui_probe;
/// 宿主自更新的纯逻辑：版本 / 清单 / 「文件名 + 版本号」两条判据（离屏可测）。
pub mod update;
/// 跨层复用的小工具（字节数格式化等）。放 core 是因为 core 不能反向依赖上层。
pub mod util;
pub mod viewer;
