//! 命令行解析（`main` 的全部决策，搬到库里来）。
//!
//! # 为什么不在 `main.rs` 里解析
//!
//! `tests/` 只能链接 **lib target**，`bin` 里的代码对集成测试**不可见**（总纲 §2.4）。
//! 这段解析曾经踩过一次真坑：`--probe-decode` 自己被判成"未知选项"打了一条 warn，
//! 而脚本按「有 warn 就算异常」判读探针输出（2026-10-17 审计 §三b）。修的时候是
//! 手工改两遍循环、手工跑一遍确认——正因为它没法被单测盯着。现在它是 [`parse`]，
//! 那条回归有自己的用例。

use std::path::PathBuf;

/// `--bench-thumb` 缺省重复次数：够中位数稳（本项目配对基准的口径是 n≥200）。
pub const BENCH_DEFAULT_REPS: usize = 200;

/// 无头命令面的五个纯读动词（m293；m317 加 `list-formats`）。
///
/// 全部以 `--<动词>` 选项形式出现，**不做位置参数**：`initial_path` 取首个非 `--`
/// 参数当要打开的文件，位置动词会被它抢走。五个动词都不建窗、不进单实例闸门，
/// 输出由 `headless` 模块统一回一行 JSON。
///
/// `list-formats` 是唯一**不带路径**的动词：它回答「这台机器现在能开哪些后缀」，
/// 输入是解码器目录本身，不是某个文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessCmd {
    List,
    Metadata,
    Thumbnail,
    Render,
    ListFormats,
    /// UI 自测通道的只读状态查询（m353 / E01 阶段②）。
    ///
    /// 与其余四个不同：它**不走本地解码**，而是连到常驻宿主的命名管道拿当前画面
    /// 状态。宿主必须开着 `ui_probe=1` 才有这条管道；没开就连不上、回明确错误。
    UiState,
    /// UI 自测通道的白名单事件注入（m353 / E01 阶段③）：`--ui-input <json>`。
    /// 同样走命名管道，只接受 `core::ui_probe::parse_event` 认得的事件。
    UiInput,
    /// UI 自测通道的**序列注入**（m393 / C10）：AI 自动驱动多步 UI 自测时一次送一条
    /// 动作序列。边界与 `UiInput` 同口径——序列里每个元素仍必须过
    /// `core::ui_probe::parse_event` 的白名单精确键校验，绝不额外放宽字段。
    UiDrive,
    /// 只读本地自检：账本降级态与最近已提交运行记录；不建窗、不联网、不改授权。
    SelfCheck,
    /// 只读发现：列出已安装插件的动作与 inputSchema（B-04 的工具定义来源）。
    ListActions,
    /// 内置会话/provider/面板诊断器：真跑脚本化事件流、租约迁移与面板生命周期。
    SessionProbe,
    /// 内置测试 provider 子进程：在插件管道上发多帧进度/心跳/取消 ACK 与终态。
    EventProvider,
}

impl HeadlessCmd {
    /// 出现在 JSON `cmd` 字段里的稳定名字；契约的一部分，不许随 UI 文案改名。
    pub const fn name(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Metadata => "metadata",
            Self::Thumbnail => "thumbnail",
            Self::Render => "render",
            Self::ListFormats => "list-formats",
            Self::UiState => "ui-state",
            Self::UiInput => "ui-input",
            Self::UiDrive => "ui-drive",
            Self::SelfCheck => "self-check",
            Self::ListActions => "list-actions",
            Self::SessionProbe => "session-probe",
            Self::EventProvider => "event-provider",
        }
    }

    /// 认选项名；返回 `None` 时交给 `parse` 的未知选项分支。
    pub fn from_option(s: &str) -> Option<Self> {
        match s {
            "--list" => Some(Self::List),
            "--metadata" => Some(Self::Metadata),
            "--thumbnail" => Some(Self::Thumbnail),
            "--render" => Some(Self::Render),
            "--list-formats" => Some(Self::ListFormats),
            "--ui-state" => Some(Self::UiState),
            "--ui-input" => Some(Self::UiInput),
            "--ui-drive" => Some(Self::UiDrive),
            "--self-check" => Some(Self::SelfCheck),
            "--list-actions" => Some(Self::ListActions),
            "--session-probe" => Some(Self::SessionProbe),
            "--event-provider" => Some(Self::EventProvider),
            _ => None,
        }
    }

    /// 这条动词是否必须带路径。`list-formats` / `--ui-state` / `--ui-input` /
    /// `--ui-drive` 都不带路径：它们吃 JSON 参数（列表格式 / 状态 / 事件 / 动作序列），
    /// 把「没给 JSON」判成参数错会把合法命令变成 GUI。
    pub const fn needs_path(self) -> bool {
        !matches!(
            self,
            Self::ListFormats
                | Self::UiState
                | Self::UiInput
                | Self::UiDrive
                | Self::SelfCheck
                | Self::ListActions
                | Self::SessionProbe
                | Self::EventProvider
        )
    }
}

/// 一条无头请求：动词 + 路径 + `render` 的可选目标框。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headless {
    pub cmd: HeadlessCmd,
    pub path: PathBuf,
    /// `Some((w,h))` 只由 `--render <文件> <宽> <高>` 两数同时给出时产生；
    /// 缺省 `(0,0)` = 按原图尺寸解。其余三个动词恒 `None`。
    pub target: Option<(u32, u32)>,
    /// `--ui-input <json>` 的事件 JSON 原文。只有 UiInput 动词有值；其余恒 `None`。
    /// 存原文而不是解析后的结构：白名单校验在 `core::ui_probe::parse_event`，
    /// CLI 层只负责把它原样送到管道，不在这里提前判成败。
    pub input_json: Option<String>,
    /// `--ui-drive <json>` 的**动作序列** JSON 原文（m393 / C10）。序列元素仍需过
    /// `core::ui_probe::parse_event` 白名单，CLI 层只原样送到管道。
    pub drive_json: Option<String>,
}

/// `--run-plugin <run_key> [图片]`：无头同步执行命令型插件（MCP/AI 的正式动作入口起点）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPlugin {
    pub plugin_id: String,
    pub image_path: Option<PathBuf>,
    /// 重复的 `--action-arg key=value` 原文；类型转换交给动作 schema 校验。
    pub action_args: Vec<String>,
}

/// `--generate <exe 或已安装动作 id> --output <路径>`：真实生成器的无窗口调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generate {
    /// 本地 exe 路径；不是文件时按已安装动作 id 查表。
    pub entry: PathBuf,
    pub output: PathBuf,
    pub action_id: String,
    pub width: u32,
    pub height: u32,
    pub scheme: String,
    pub overwrite: bool,
    /// 把已校验结果作为分析动作输入，回一行最小统计。
    pub analyze: bool,
}

/// 解析结果。字段彼此独立，调用方按用途各取所需。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// `--probe-decode <文件>`：离屏解码探针（不建窗口）。路径缺省 = 探针无参，
    /// 由 `main` 打用法并以非 0 退出——标志出现过要看 [`Self::probe_flag`]。
    pub probe: Option<PathBuf>,
    /// `--bench-thumb <文件> [reps]`：缩略图两腿配对基准。
    pub bench: Option<(PathBuf, usize)>,
    /// `--probe-decode` 是否出现过（含不带值）。少了这一位就分不清
    /// "没要探针"和"要了探针但没给文件"——后者旧行为会静默起一个空白 GUI。
    pub probe_flag: bool,
    /// `--bench-thumb` 是否出现过（含不带值）。语义同 [`Self::probe_flag`]。
    pub bench_flag: bool,
    /// `--safe-mode`：停用全部第三方解码器（`crate::decoders::set_safe_mode`）。
    pub safe_mode: bool,
    /// 无头命令面（m293）：`--list` / `--metadata` / `--thumbnail` / `--render`。
    pub headless: Option<Headless>,
    /// `--run-plugin <run_key> [图片]`：显式调用已安装命令型插件。
    pub run_plugin: Option<RunPlugin>,
    /// `--generate <exe 或动作 id> --output <路径>`：显式调用生成器的无窗口入口。
    pub generate: Option<Generate>,
    /// `--generate` 出现过；与 `headless_flag` 同理，缺输出时不能静默起 GUI。
    pub generate_flag: bool,
    /// `--subscription-summary <订阅 JSON>`：可重复，只读解析并合并预览，不下载。
    pub subscription_summary: Vec<PathBuf>,
    /// 无头动词出现过、但没拿到路径。与 `probe_flag` 同理：少了这一位会静默起 GUI。
    pub headless_flag: bool,
    /// 内置事件 provider 子进程要连接的宿主管道名（由 `extensions::run` 生成）。
    pub rupix_pipe: Option<String>,
    /// 内置事件 provider 协商的协议版本。
    pub rupix_protocol: Option<u32>,
    /// 认不出来的 `--*` 选项。解析器**不**自己打日志：warn 属于表现层，
    /// 留在这里，`main` 与测试都能看见同一份事实。
    pub unknown: Vec<String>,
}

/// 是不是一条无头命令。单实例闸门、GUI 装配都由它分流。
pub fn is_headless(args: &Args) -> bool {
    args.headless.is_some()
        || args.run_plugin.is_some()
        || args.generate.is_some()
        || !args.subscription_summary.is_empty()
}

/// 单实例闸门要不要生效：**只有 GUI 才要**。
///
/// 探针与基准绕过闸门是老规矩（进闸门会被转发给首实例、自己反而没跑）；无头命令
/// 同理，而且它连窗口都没有，更不该被「一个进程、一个托盘」的模型收编。把这个判据
/// 放在 lib 里而不是 `main.rs`，是因为 `tests/` 链接不到 bin target——闸门例外必须
/// 有单测盯着，否则哪天少一个分支就是「命令被转发给 GUI、自己没跑」。
pub fn needs_instance_gate(args: &Args) -> bool {
    !is_headless(args) && args.probe.is_none() && args.bench.is_none() && !args.generate_flag
}

/// 一次遍历分辨「离屏探针」「safe-mode」「无头命令」「未知选项」。
///
/// 分段的旧写法会让第二段从头再看一遍 argv，于是探针标志自己被当成未知项——
/// 模块头说的那次事故。带参标志会把**紧跟其后的路径参数**一起吃掉，避免它
/// 落到未知项判定里；而"看起来像次数却不是数字"的那一颗**不吞**，留给调用方
/// 判断（吞掉一个真选项会让脚本误判"参数被接受了"）。
///
/// 要打开的文件路径不在这里取：它由 [`crate::initial_path`] 单独负责——
/// 单实例转发给首实例的也是那份 argv，两处必须共用同一判据。这也是无头动词
/// 一律做成 `--选项` 而不是位置参数的原因。
pub fn parse(argv: &[String]) -> Args {
    let mut out = Args::default();
    let mut it = argv.iter().skip(1).peekable();
    while let Some(a) = it.next() {
        if a == "--probe-decode" {
            out.probe_flag = true;
            out.probe = it.next().map(PathBuf::from);
        } else if a == "--bench-thumb" {
            out.bench_flag = true;
            let path = it.next().map(PathBuf::from);
            let reps = it.peek().and_then(|s| s.parse::<usize>().ok());
            if reps.is_some() {
                it.next();
            }
            if let Some(p) = path {
                out.bench = Some((p, reps.unwrap_or(BENCH_DEFAULT_REPS)));
            }
        } else if a == "--safe-mode" {
            out.safe_mode = true;
        } else if a == "--rupix-pipe" {
            out.rupix_pipe = it.next().cloned();
        } else if a == "--rupix-protocol" {
            out.rupix_protocol = it.next().and_then(|s| s.parse::<u32>().ok());
        } else if a == "--run-plugin" {
            let plugin_id = it.next().cloned().unwrap_or_default();
            let mut image_path = None;
            let mut action_args = Vec::new();
            // 图片与 `--action-arg` 谁先谁后都认：老调用只有一个位置参数，新调用
            // 可以重复给参数；`--` 开关一律不再被误吞成图片路径。
            while let Some(next) = it.peek().cloned() {
                if next == "--action-arg" {
                    it.next();
                    match it.next() {
                        Some(arg) => action_args.push(arg.clone()),
                        None => action_args.push(String::new()),
                    }
                } else if !next.starts_with("--") && image_path.is_none() {
                    it.next();
                    image_path = Some(PathBuf::from(next));
                } else {
                    break;
                }
            }
            out.run_plugin = Some(RunPlugin {
                plugin_id,
                image_path,
                action_args,
            });
        } else if a == "--subscription-summary" {
            match it.next() {
                Some(path) => out.subscription_summary.push(PathBuf::from(path)),
                None => out.unknown.push("--subscription-summary".to_string()),
            }
        } else if a == "--generate" {
            out.generate_flag = true;
            let entry = it.next().map(PathBuf::from).unwrap_or_default();
            let mut output: Option<PathBuf> = None;
            let mut action_id = "sdk-template-generate.checkerboard".to_string();
            let mut width = 64u32;
            let mut height = 64u32;
            let mut scheme = "mono".to_string();
            let mut overwrite = false;
            let mut analyze = false;
            while let Some(next) = it.peek().cloned() {
                match next.as_str() {
                    "--output" => {
                        it.next();
                        match it.peek().filter(|s| !s.starts_with("--")).cloned() {
                            Some(value) => {
                                it.next();
                                output = Some(PathBuf::from(value));
                            }
                            None => out.unknown.push("--output".to_string()),
                        }
                    }
                    "--action" => {
                        it.next();
                        match it.next() {
                            Some(value) => action_id = value.clone(),
                            None => out.unknown.push("--action".to_string()),
                        }
                    }
                    "--width" => {
                        it.next();
                        match it.peek().and_then(|s| s.parse::<u32>().ok()) {
                            Some(value) => {
                                it.next();
                                width = value;
                            }
                            None => out.unknown.push("--width".to_string()),
                        }
                    }
                    "--height" => {
                        it.next();
                        match it.peek().and_then(|s| s.parse::<u32>().ok()) {
                            Some(value) => {
                                it.next();
                                height = value;
                            }
                            None => out.unknown.push("--height".to_string()),
                        }
                    }
                    "--scheme" => {
                        it.next();
                        match it.peek().filter(|s| !s.starts_with("--")).cloned() {
                            Some(value) => {
                                it.next();
                                scheme = value.clone();
                            }
                            None => out.unknown.push("--scheme".to_string()),
                        }
                    }
                    "--overwrite" => {
                        it.next();
                        overwrite = true;
                    }
                    "--analyze" => {
                        it.next();
                        analyze = true;
                    }
                    _ => break,
                }
            }
            if let Some(output) = output {
                out.generate = Some(Generate {
                    entry,
                    output,
                    action_id,
                    width,
                    height,
                    scheme,
                    overwrite,
                    analyze,
                });
            }
        } else if let Some(cmd) = HeadlessCmd::from_option(a) {
            out.headless_flag = true;
            if !cmd.needs_path() {
                // `--list-formats` / `--ui-state` 不吃参数：紧跟其后的留给
                // `initial_path`（它们本来就不建窗，不会被当成要打开的文件消费）。
                // `--ui-input` 是例外：它吃一个事件 JSON 参数；`--ui-drive` 吃一个
                // 动作序列 JSON 参数（序列元素仍走同一白名单）。两路各取一个 JSON 参数。
                let (input_json, drive_json) = match cmd {
                    HeadlessCmd::UiInput => (it.next().cloned(), None),
                    HeadlessCmd::UiDrive => (None, it.next().cloned()),
                    _ => (None, None),
                };
                out.headless = Some(Headless {
                    cmd,
                    path: PathBuf::new(),
                    target: None,
                    input_json,
                    drive_json,
                });
                continue;
            }
            let path = it.next().map(PathBuf::from);
            // 只有 `--render` 吃可选目标框；两数必须同时给且都 > 0，缺一按原尺寸。
            let target = if cmd == HeadlessCmd::Render {
                let w = it.peek().and_then(|s| s.parse::<u32>().ok());
                if w.is_some() {
                    it.next();
                }
                let h = if w.is_some() {
                    it.peek().and_then(|s| s.parse::<u32>().ok())
                } else {
                    None
                };
                if h.is_some() {
                    it.next();
                }
                match (w, h) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(p) = path {
                out.headless = Some(Headless {
                    cmd,
                    path: p,
                    target,
                    input_json: None,
                    drive_json: None,
                });
            }
        } else if a.starts_with("--") {
            out.unknown.push(a.clone());
        }
    }
    // `--event-provider` 自身不吞参数：管道名由 `--rupix-pipe` 在后面给，
    // 解析完整段 argv 后再回填到 headless.path，避免和 spawn_plugin 的参数顺序耦合。
    if let Some(pipe) = out.rupix_pipe.clone() {
        if out
            .headless
            .as_ref()
            .is_some_and(|h| h.cmd == HeadlessCmd::EventProvider)
        {
            if let Some(headless) = out.headless.as_mut() {
                headless.path = PathBuf::from(pipe);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// 探针标志不许把自己报成未知项（2026-10-17 审计 §三b 的那次事故）。
    #[test]
    fn probe_flag_is_not_unknown() {
        let a = parse(&argv(&["rupix.exe", "--probe-decode", "D:\\a.tif"]));
        assert_eq!(a.probe.as_deref(), Some(std::path::Path::new("D:\\a.tif")));
        assert!(
            a.unknown.is_empty(),
            "探针命令面的 warn 会骗过脚本判读：{:?}",
            a.unknown
        );
    }

    /// 选项值彼此不许串台：`--bench-thumb` 的次数跟着走，后面的文件仍归 `--probe-decode`。
    #[test]
    fn bench_takes_optional_reps_only_when_numeric() {
        let a = parse(&argv(&["rupix.exe", "--bench-thumb", "D:\\b.png", "50"]));
        assert_eq!(
            a.bench,
            Some((PathBuf::from("D:\\b.png"), 50)),
            "显式次数要生效"
        );
        let b = parse(&argv(&["rupix.exe", "--bench-thumb", "D:\\b.png"]));
        assert_eq!(
            b.bench,
            Some((PathBuf::from("D:\\b.png"), BENCH_DEFAULT_REPS)),
            "缺省次数 = 配对基准的中位数口径"
        );
        // 不是数字的那一颗留着：吞掉它等于让脚本以为"参数被接受了"。
        let c = parse(&argv(&[
            "rupix.exe",
            "--bench-thumb",
            "D:\\b.png",
            "--safe-mode",
        ]));
        assert_eq!(
            c.bench,
            Some((PathBuf::from("D:\\b.png"), BENCH_DEFAULT_REPS))
        );
        assert!(c.safe_mode, "--safe-mode 不该被当成次数吃掉");
    }

    /// 标志后面空了：`--probe-decode` / `--bench-thumb` 不带路径 = 探针无参，
    /// 不许 panic，也不许凭空造出一个空路径；但**标志出现过**这件事必须留下，
    /// 否则调用方分不清"没要探针"和"要了探针却没给文件"（后者会静默开 GUI）。
    #[test]
    fn flags_without_value_degrade_to_none() {
        let a = parse(&argv(&["rupix.exe", "--probe-decode"]));
        assert_eq!(a.probe, None);
        assert!(a.probe_flag, "标志出现过要能被调用方看见");
        assert!(a.unknown.is_empty());
        let b = parse(&argv(&["rupix.exe", "--bench-thumb"]));
        assert_eq!(b.bench, None, "没有文件路径就不该有基准");
        assert!(b.bench_flag);
    }

    /// 没有任何探针标志时两个"出现位"必须是假——否则正常启动会被当成缺参。
    #[test]
    fn absent_flags_stay_false() {
        let a = parse(&argv(&["rupix.exe", "D:\\c.jpg"]));
        assert!(!a.probe_flag && !a.bench_flag);
    }

    /// 真未知项要逐条列出来（调用方负责 warn），且不影响其余选项。
    #[test]
    fn unknown_options_are_collected_not_swallowed() {
        let a = parse(&argv(&[
            "rupix.exe",
            "--nope",
            "--safe-mode",
            "--also-bad",
            "D:\\c.jpg",
        ]));
        assert_eq!(
            a.unknown,
            vec!["--nope".to_string(), "--also-bad".to_string()]
        );
        assert!(a.safe_mode);
    }

    /// 文件名（要打开的那张）由 `initial_path` 负责，与解析器共用同一份 argv：
    /// 选项在前、文件在后也认得。
    #[test]
    fn initial_path_agrees_with_parser() {
        let v = argv(&["rupix.exe", "--safe-mode", "D:\\c.jpg"]);
        assert_eq!(
            crate::initial_path(&v).as_deref(),
            Some(std::path::Path::new("D:\\c.jpg"))
        );
        assert!(parse(&v).safe_mode, "两处判据必须同时成立");
    }

    /// 五个无头动词都认得、都不进 `unknown`；`--render` 的可选目标框要两数齐备。
    #[test]
    fn headless_verbs_parse_with_optional_box() {
        let check = |opt: &str, cmd: HeadlessCmd| {
            let a = parse(&argv(&["rupix.exe", opt, "D:\\dir"]));
            assert_eq!(a.unknown, Vec::<String>::new(), "{opt} 不许自报未知项");
            assert_eq!(a.headless.as_ref().map(|h| h.cmd), Some(cmd));
            assert_eq!(a.headless.as_ref().unwrap().target, None);
            assert!(a.headless_flag);
        };
        check("--list", HeadlessCmd::List);
        check("--metadata", HeadlessCmd::Metadata);
        check("--thumbnail", HeadlessCmd::Thumbnail);
        check("--render", HeadlessCmd::Render);

        // `--list-formats` 是唯一不带路径的动词：没有路径也必须成为一条请求，
        // 不能落进 `main` 的「标志出现过但没给路径」参数错分支。
        let f = parse(&argv(&["rupix.exe", "--list-formats"]));
        assert_eq!(f.unknown, Vec::<String>::new());
        assert_eq!(
            f.headless.as_ref().map(|h| h.cmd),
            Some(HeadlessCmd::ListFormats)
        );
        assert!(f.headless.as_ref().unwrap().path.as_os_str().is_empty());
        assert!(f.headless_flag);

        let sc = parse(&argv(&["rupix.exe", "--self-check"]));
        assert_eq!(sc.unknown, Vec::<String>::new());
        assert_eq!(
            sc.headless.as_ref().map(|h| h.cmd),
            Some(HeadlessCmd::SelfCheck)
        );
        assert!(sc.headless.as_ref().unwrap().path.as_os_str().is_empty());
        assert!(sc.headless_flag);

        // --ui-state 与 list-formats 同族：不吃路径；它是走管道的只读状态动词。
        let u = parse(&argv(&["rupix.exe", "--ui-state"]));
        assert_eq!(u.unknown, Vec::<String>::new());
        assert_eq!(
            u.headless.as_ref().map(|h| h.cmd),
            Some(HeadlessCmd::UiState)
        );
        assert!(u.headless.as_ref().unwrap().path.as_os_str().is_empty());
        assert!(u.headless_flag);

        // --ui-drive（m393 / C10）：序列注入动词，吃动作序列 JSON，不吃路径。
        let d = parse(&argv(&[
            "rupix.exe",
            "--ui-drive",
            r#"{"actions":[{"kind":"wheel","dx":0,"dy":1}]}"#,
        ]));
        assert_eq!(d.unknown, Vec::<String>::new(), "--ui-drive 不许自报未知项");
        assert_eq!(
            d.headless.as_ref().map(|h| h.cmd),
            Some(HeadlessCmd::UiDrive)
        );
        assert_eq!(
            d.headless.as_ref().unwrap().drive_json,
            Some(r#"{"actions":[{"kind":"wheel","dx":0,"dy":1}]}"#.to_string())
        );
        assert!(d.headless.as_ref().unwrap().path.as_os_str().is_empty());
        assert!(d.headless_flag);
        // --ui-input 与 --ui-drive 的 JSON 字段互不串台：各走各自的通道。
        let i = parse(&argv(&[
            "rupix.exe",
            "--ui-input",
            r#"{"kind":"wheel","dx":1,"dy":2}"#,
        ]));
        assert_eq!(
            i.headless.as_ref().unwrap().input_json,
            Some(r#"{"kind":"wheel","dx":1,"dy":2}"#.to_string())
        );
        assert!(
            i.headless.as_ref().unwrap().drive_json.is_none(),
            "--ui-input 不应带 drive_json"
        );
        assert!(i.headless_flag);

        let r = parse(&argv(&["rupix.exe", "--render", "D:\\a.png", "800", "600"]));
        assert_eq!(r.headless.as_ref().unwrap().target, Some((800, 600)));
        // 只给一个数 / 给了 0：不吃成目标框，按原尺寸解；真选项仍留在循环里。
        let one = parse(&argv(&[
            "rupix.exe",
            "--render",
            "D:\\a.png",
            "800",
            "--safe-mode",
        ]));
        assert_eq!(one.headless.as_ref().unwrap().target, None);
        assert!(one.safe_mode, "--safe-mode 不该被当成高度吃掉");
        let zero = parse(&argv(&["rupix.exe", "--render", "D:\\a.png", "0", "0"]));
        assert_eq!(zero.headless.as_ref().unwrap().target, None);
    }

    /// 无头动词缺路径：标志留下了、请求为 None，`main` 据此回退出码 2。
    #[test]
    fn headless_flag_without_path_degrades_to_none() {
        let a = parse(&argv(&["rupix.exe", "--list"]));
        assert!(a.headless_flag);
        assert_eq!(a.headless, None);
        assert!(a.unknown.is_empty());
        // 负向臂：`--list-formats` 不带路径是**合法**的，不许跟着降级成 None。
        let f = parse(&argv(&["rupix.exe", "--list-formats"]));
        assert!(f.headless_flag);
        assert!(f.headless.is_some(), "无路径动词不许被判成缺路径");
    }

    #[test]
    fn run_plugin_parses_optional_image_and_bypasses_gui_gate() {
        let a = parse(&argv(&["rupix.exe", "--run-plugin", "analyze:levels"]));
        let rp = a.run_plugin.as_ref().expect("must parse run_plugin");
        assert_eq!(rp.plugin_id, "analyze:levels");
        assert!(rp.image_path.is_none());
        assert!(is_headless(&a));
        assert!(!needs_instance_gate(&a));
        let with_img = parse(&argv(&[
            "rupix.exe",
            "--run-plugin",
            "analyze:levels",
            "D:\\样例 图.png",
        ]));
        let rp = with_img.run_plugin.as_ref().expect("must parse with image");
        assert_eq!(
            rp.image_path.as_deref(),
            Some(std::path::Path::new("D:\\样例 图.png"))
        );
        assert!(with_img.unknown.is_empty());
    }

    /// 闸门例外：五个动词一律绕开，GUI 一律进，老探针 / 基准照旧绕开。
    /// ★ 负向臂：把 `is_headless` 这一项从判据里拿掉（即旧公式），五个动词就会
    /// 被判成"要进闸门"——那正是「命令被转发给 GUI、自己没跑」的老故障。
    #[test]
    fn headless_bypasses_instance_gate_with_negative_arm() {
        for cmd in [
            HeadlessCmd::List,
            HeadlessCmd::Metadata,
            HeadlessCmd::Thumbnail,
            HeadlessCmd::Render,
            HeadlessCmd::ListFormats,
            HeadlessCmd::UiState,
            HeadlessCmd::UiInput,
            HeadlessCmd::UiDrive,
            HeadlessCmd::SelfCheck,
        ] {
            let a = Args {
                headless: Some(Headless {
                    cmd,
                    path: PathBuf::from("a.png"),
                    target: None,
                    input_json: None,
                    drive_json: None,
                }),
                ..Default::default()
            };
            assert!(!needs_instance_gate(&a), "{cmd:?} 不该进闸门");
            let old_formula = a.probe.is_none() && a.bench.is_none();
            assert!(
                old_formula,
                "负向臂：漏掉 is_headless 时 {cmd:?} 会被误判进闸门"
            );
        }
        let gui = Args::default();
        assert!(needs_instance_gate(&gui), "普通 GUI 仍要进闸门");
        let probe = Args {
            probe: Some(PathBuf::from("a.png")),
            ..Default::default()
        };
        assert!(!needs_instance_gate(&probe), "老探针通道不许被改坏");
        let bench = Args {
            bench: Some((PathBuf::from("a.png"), 3)),
            ..Default::default()
        };
        assert!(!needs_instance_gate(&bench), "老基准通道不许被改坏");
    }

    #[test]
    fn list_actions_is_a_read_only_pathless_verb() {
        let a = parse(&argv(&["rupix.exe", "--list-actions"]));
        assert_eq!(a.unknown, Vec::<String>::new());
        assert_eq!(
            a.headless.as_ref().map(|h| h.cmd),
            Some(HeadlessCmd::ListActions)
        );
        assert!(!HeadlessCmd::ListActions.needs_path());
        assert_eq!(HeadlessCmd::ListActions.name(), "list-actions");
        assert!(is_headless(&a));
    }

    #[test]
    fn run_plugin_accepts_repeated_action_args_without_losing_the_image() {
        let a = parse(&argv(&[
            "rupix.exe",
            "--run-plugin",
            "analyze.levels",
            "--action-arg",
            "level=3",
            "D:\\样例.png",
            "--action-arg",
            "note=x=y",
        ]));
        let rp = a.run_plugin.as_ref().expect("run_plugin");
        assert_eq!(rp.plugin_id, "analyze.levels");
        assert_eq!(
            rp.image_path.as_deref(),
            Some(std::path::Path::new("D:\\样例.png"))
        );
        assert_eq!(rp.action_args, vec!["level=3", "note=x=y"]);
        assert!(a.unknown.is_empty());

        let legacy = parse(&argv(&["rupix.exe", "--run-plugin", "analyze:levels"]));
        let rp = legacy.run_plugin.as_ref().expect("legacy run_plugin");
        assert!(rp.action_args.is_empty());
        assert!(rp.image_path.is_none());
    }

    #[test]
    fn generate_output_rejects_an_option_like_value() {
        let a = parse(&argv(&[
            "rupix.exe",
            "--generate",
            "gen.exe",
            "--output",
            "--overwrite",
            "out.png",
        ]));
        assert!(a.generate.is_none(), "--output 不能吃掉另一个选项当路径");
        assert!(a.generate_flag);
        assert!(
            a.unknown.iter().any(|x| x == "--output"),
            "缺值的 --output 必须留给调用方报参数错：{:?}",
            a.unknown
        );
    }

    /// 新增五个动词后，老的 `--probe-decode` / `--bench-thumb` 解析逐值不变。
    #[test]
    fn legacy_probe_channels_unchanged() {
        let a = parse(&argv(&["rupix.exe", "--probe-decode", "D:\\a.tif"]));
        assert_eq!(a.probe.as_deref(), Some(std::path::Path::new("D:\\a.tif")));
        assert!(!a.headless_flag && a.headless.is_none());
        let b = parse(&argv(&["rupix.exe", "--bench-thumb", "D:\\b.png", "50"]));
        assert_eq!(b.bench, Some((PathBuf::from("D:\\b.png"), 50)));
        assert!(!b.headless_flag);
    }
}
