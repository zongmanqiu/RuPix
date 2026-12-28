# 文档登记簿（DOCS_MANIFEST.md）

> 三列登记簿：**文件 | 何时更新 | 谁验证**。写文档前先读它；新增文档必须来此登记。
> 验证方式写命令 / 测试名；「自检」= 改完重读一遍该文件相应章节。
> 本清单本身也在本表内登记（自指）。行数上限以实测为准，不在此处硬编码（避免登记簿秒腐）。

## 一、`main/` 根目录

| 文件 | 何时更新 | 谁验证 |
|---|---|---|
| `README.md` | 功能清单 / 快速开始命令表 / 技术栈版本 / 架构简图 / **文档地图** / 命令行参数表 / License 行 / 致谢变化时 | 自检 + `python build/layering_scan.py`（引用了分层结论时）+ `docs_consistency.rs::j18`（技术栈表 windows feature 集 = Cargo.toml 实际声明，双向判等；E2 下沉 2026-11-10） |
| `AGENTS.md` | 规则本身变化时：§一 五层架构与禁引、§四 布局与术语铁律（含保留项）、§五 解码器 ABI 契约、§六 执行环境坑、§七 源码陷阱、§八 编码纪律、§九 交付清单——增删任一条即更 | `python build/gate.py run config` 等门禁全绿 + 自检 |
| `目录结构说明.md` | 新建 / 删除 / 移动 `src/` 文件或子目录；§二根目录约定变化。**第一、三、四节的数字与第五节符号索引不许手改**——跑 `python build/structure_gen.py --write`；第三节「说明」列与 §二是人写的职责描述，生成器只动数值格 | `python build/structure_gen.py --check`（j10）+ j9 Rust 独立走盘对账 + j11 生成器自检，全在 `cargo test --release -- --test-threads=1`（docs 组）里 |
| `开发指南.md` | §一六步流程、§二改动→文档对照表、§三写文档决策树、§四源码提交与发布资产分工、**§五发布前同步点清单（E1–E12 + 三方对齐）**、**§六编译档位（体积/速度/依赖合编）**任一处变化；「明确不做」清单变化。★ §五 的判据是"**这两件事之间没有机器读过**"才许进：做成门禁后该行要删或改成"已下沉"，本节应越用越短 | 自检；与本登记簿交叉核对；每条命令必须能在 `main/` 下照抄跑出数（本轮 12 条逐条跑过） |
| `update.json` | 每次发版：版本号、日期、面向使用者的说明、两条 release 下载地址；**先上传资产再推本文件** | `python build/check_update_asset.py`（两镜像 `[ok]`）+ 自检：无 `sha256` / `size` 字段 |
| `build/gen_update_json.py` / `build/check_update_asset.py` | 清单字段或两条判据变化 | 前者照 `main/` 下用法跑一遍；后者 `--local <zip>` 与两镜像核对都过 |
| `DOCS_MANIFEST.md`（本文件） | 任何文档新建 / 改名 / 删除 / 废弃时（包括本表任何一行的触发条件变化） | 自检（每行指向的文件必须真实存在，【待建】除外） |
| `HISTORY.md` | **顶部追加**：用户可感知的功能 / 行为 / 兼容 / 性能 / 门禁里程碑；每条含日期（同一天可多节，见卷首第 2、3 条）。卷首约束 §一～§七 | 自检（不改写旧条目；版本号与 `Cargo.toml` 实读一致）。★ 取材按**结论可追**判、不按格式判：卷首第 4 条要的是「数字与结论能追到当日工作日志或本文件」，**不要求每节写一行 `> 取材：`**——全文只有 2 节带这种显式行（早期格式痕迹），不为对齐格式回填两百多节（那是改写历史，收益为零） |
| `THIRD-PARTY-NOTICES.md` | 新增 / 移除 / 更换**宿主直接依赖**、windui 补丁落地、分发方式变化；[待核] 项逐个补核为 [实测]。**解码器依赖不在本文件**（`解码器仓库许可清单`） | `cargo metadata` / 宿主 `Cargo.lock` 实读比对 + 自检 |
| `LICENSE` | 不更新（AGPL-3.0 官方全文；改许可证须用户拍板并同步 HISTORY + THIRD-PARTY-NOTICES） | — |
| `llms.txt` | 面向 AI 助手/新接手开发者的进门索引（入口文档顺序、铁律速记）；正本文档改名/新增/职责变化时同步 | 自检（所列路径全部可达；不引仓外路径）。不参与 j6 根 `.md` 白名单（它是 `.txt`） |

## 二、`main/docs/`

| 文件 | 何时更新 | 谁验证 |
|---|---|---|
| `docs/生成器接入规范.md` | generator Action 契约、候选 PNG 验证、`commit_save_plan` / `generator_save` 账本终态、结果复用与 `--generate` 无窗口入口任一项变化时 | `cargo test --release --test generator_contract -- --test-threads=1` + 自检；与 `docs/可靠性边界说明.md`、`docs/扩展体系.md` 同步 |
| `docs/会话与面板接入规范.md` | 进度/取消ACK/心跳、会话租约、面板订阅（不伪造选区）、声明式 ViewModel、设置页只读运行记录与 `--self-check` 账本查询变化时 | `tests/session_contract.rs` + `python build/gate.py run ui` + 自检 |
| `docs/可靠性边界说明.md` | 故障注入范围、保存/账本可靠性证据、现有原子替换/回收/省略计数评估变化时 | `tests/reliability_contract.rs` + 自检 |
| `docs/踩坑记录/踩坑记录.md`（**第 1 册**，含总索引） | **复现新坑时按编号续写**——★ 2026-10-26 起**分册**：`踩坑记录.md` / `-2` / `-3` / `-4` / `-5` / `-6` / `-7`。新坑一律追加到**最后一册**末尾；K 号 → 册的对照表在第 1 册顶部，别处写「见 K68」照表跳册即可。旧坑根治后标「已根治」不删条目。★ 卷首写的是**目标**上限（≤700 行），**没有任何门禁量它**：册 1/5/6/7 实测 752 / 808 / 837 / 269 行——要当真判据用就得给 j5 加一条按册量，别在登记簿里写做不到的话。★ **2026-11-07 起 7 册统一放 `docs/踩坑记录/`**，册名与 K 号都不变；`vendor/rupix-abi` 是逐字节快照（`开发指南.md` §五 E11 明写不许改），其中 K26 那句仍写 `docs/踩坑记录.md`，按目录名理解，别为它去改快照 | 自检（每条含现象 / 原因 / 解法，可照抄执行）；行数由 `wc -l` 现数，别抄文档里的数 |
| `docs/踩坑记录/踩坑记录-2.md` … `-7.md` | 同上（各册头部写明"新坑追加到最后一册"）。**只有第 1 册收总索引** | 同上；`docs_consistency` 的 j3/j4 扫全部 md，册名不影响判据 |
| `docs/Rust 软件工程设计总纲.md` | **工程方法论宪章**（此前未登记，2026-10-19 补上）。只在"新的编译期约束被采纳 / 某条裁决被推翻"时更新顶部那张《采纳状态》表；正文方法论按需查阅，不追改。**只保留本仓采纳后的方法论**，不复制外部全文 | 自检 + `cargo test --release --test docs_consistency`（j3/j4/j5：点名的 `.rs` 存在、现行文档无考古串、行数上限） |
| `docs/界面版式规范.md` | **版式正本**（2026-11-06 建）：对话框四边留白 / 行间距 / 按钮位 / 按钮文案与顺序变化时；新开一扇自绘对话框、新加一颗底栏按钮的规则也写在这里。**改版式先改它、再改代码**，两边不一致当场二选一 | `ui/dialog_footer.rs` 三条几何判据（340/480/640 三种窗宽量右缘 = 窗宽−16、下缘 = 窗高−16、间距 = 8）+ `python build/hygiene_scan.py`（第十四查 `footer_buttons`）+ 自检 |
| `docs/排版规范.md` | **字体/字号/字重正本**（2026-11-14 建）：换字体、换字号、加字重、新增字号档位时；新元素取排版参数的规则也写在这里。例外（图标字形 / 展示性大标题）必须先在 §3 登记 | `src/ui/tokens.rs` 的 `FAMILY_UI` / `SIZE_BODY` / `FAMILY_ICON` / `SIZE_ICON` / `WEIGHT_EMPHASIS` + `python build/hygiene_scan.py`（第十六查 `literal_font`）+ 自检 |
| `docs/扩展体系.md` | 扩展 manifest / 能力 / 目录约定 / 分层 / 安全底线变化时；未落地项随 P0.1b 更新 | `cargo test --release --lib core::ext -- --test-threads=1` + `python build/layering_scan.py` + 自检 |
| `docs/架构总览.md` | 五层分层、§三关键类型（`DecodeBackend` / `Fail` / `ImageCache` 等）、§五解码路由与清单规则（**只写动态并集，不登记具体 DLL**）、§七性能红线、§八改动影响面任一变化；「明确不做」清单（§九）变化 | `python build/layering_scan.py` + `hygiene_scan.py` 均 `violations: 0` |
| `docs/功能设计/README.md` | 新增 / 删除功能设计文档、四节写法、与 AGENTS/架构总览/HISTORY 的分工变化时 | 自检（表内链接可达）+ `cargo test --release --test docs_consistency -- --test-threads=1`（j1/j4/j5） |
| `docs/功能设计/解码设计.md` | 解码真源表、跨库契约、改动同步矩阵、机器判据任一变化（改 ABI / 能力位 / 路由 / 首屏 / 打包器前先读它） | `cargo test --release --lib core::abi` + `cargo test --release --test docs_consistency` + 文中第五节各命令 |
| `docs/功能设计/架构设计.md` | 五层 / 禁引 / 装配点 / 新功能归属任一变化 | `python build/layering_scan.py` + `hygiene_scan.py` + `docs_consistency::j7/j19` |
| `docs/功能设计/UI与面板设计.md` | 左右坞 / 底部条 / 权重布局 / split handle / 绘制三契约任一变化（加面板前先读 §5 K218） | `cargo test --release --lib ui` + hygiene 字面色值/字体查 + 文中第五节 grep 判据 |
| `docs/功能设计/设置页与对话框设计.md` | 设置 tab / 两列版式 / 底栏唯一构造点 / 搜索任一变化 | `cargo test --release --lib ui::settings` + hygiene footer_buttons查 + j20 |
| `docs/功能设计/快捷键与输入设计.md` | 按键链路 / 单键不变式 / 裸空格保留 / 边界翻译任一变化 | `cargo test --release --lib core::hotkey` + `to_key_input` 用例 |
| `docs/功能设计/文件浏览与包层设计.md` | 文件列表 / 排序筛选 / 压缩包逐层 / 清单路由同源任一变化 | `cargo test --release --lib core::file_list` + `core::archive` |
| `docs/功能设计/窗口与系统集成设计.md` | 无边框 / 透明 / 置顶 / 单例 / 托盘 / 文件关联 / DPI 任一变化 | `python build/layering_scan.py` + `cargo test --release --lib platform::association` |
| `docs/功能设计/诊断与运维设计.md` | 日志 / 会话头 / 崩溃取证 / dump_sym / 本体更新任一变化 | `dump_sym.py` + `check_update_asset.py` + 会话头用例 |
| `docs/功能设计/主题与设计令牌设计.md` | tokens / 两套主题 / 排版版式规范任一变化 | `python build/hygiene_scan.py`（色值/字体查）+ j20 + theme 相等单测 |
| `docs/功能设计/扩展体系设计.md` | 插件协议 / 形态 / 实时预览 / 跨仓同步任一变化 | 插件仓 `check_manifests.py` + 宿主 `core::ext` 组测试 |
| `docs/功能设计/缓存与预览设计.md` | 三车道 / 首屏两阶段 / 纹理判脏 / 连续阅读任一变化 | `core::viewer` + `core::thumbs` 组测试 + `bench_decode` 基线复测 |
| `docs/功能设计/配置与持久化设计.md` | ini 键 / 便携落点 / 日志形状任一变化 | `python build/hygiene_scan.py` + `config_compat` 测试 |
| `docs/功能设计/发布链设计.md` | 版本裁定 / 发布序 / 打包 / 清单任一变化 | `6_deploy.bat` + `check_update_asset.py` + 黄金对照 |
| `docs/解码器开发规范.md`（**宿主侧 ABI 对接说明**，自包含） | 宿主看到的 ABI 版本、导出、结构体、错误码、缓冲所有权、能力路由变化时更新；契约结构体以 `vendor/rupix-abi` 为准 | 宿主 `cargo test --release --lib core::abi -- --test-threads=1` 全绿 + `cargo test --release --test docs_consistency -- --test-threads=1` |
| `docs/图片格式与后缀名.md` | 宿主内置路径（只有 resvg 一枚，管 svg/svgz）与「动态并集」规则变化；**具体解码器清单不写在这里**（清单真源在解码器侧，运行时用 `--list-formats`；生成视图见 `docs/格式覆盖.md`；发布包不附快照，按需 `--list-formats`） | `ext` 组测试（`python build/gate.py run ext`）+ 真实文件冒烟 |
| `docs/格式覆盖.md` | **生成物，勿手改**：解码器仓 `decoders.json` 或 `BUILTIN_DECODERS` 变化时重跑 `python build/gen_formats.py` | `python build/gen_formats.py --check` + 自检 |
| `docs/待办.md` | **唯一清单**（2026-11-09 m291 合并两份）：只收「还开着、且真有可能做」的条目、等外力项与已知边界；已拥有 / 不值得做 / 永久不提供的一律不列。新增或关闭条目时更新 | 自检 + `cargo test --release --test docs_consistency -- --test-threads=1`（j12 不写体积数字） |
| `docs/产品定位与边界.md` | 战略定位 / 职责边界 / "轻量"硬定义 / 明确不做清单任一变化；本文件是战略层，内容长期稳定，改动应稀少 | 自检 + `python build/layering_scan.py`（引用分层结论时） + `cargo test --release --test docs_consistency` 全绿 |
| `docs/建议筛选-值得开发清单.md` | 外部建议（`.ex/其它/建议/`）再进新一轮筛选、或某条候选开工并按 `待办.md` 卷首收录判据定档后更新 | 自检 + `cargo test --release --test docs_consistency`（j1 登记 / j3·j4 无考古串 / j5 行数） |
| `docs/superpowers/plans/2026-10-12-titlebar-topmost-lock.md` | 已执行完毕的计划存档，不更新（同类新工作另开新文件） | 自检（与同名 spec 成对存在） |
| `docs/superpowers/specs/2026-10-12-titlebar-topmost-lock-design.md` | 设计变更时（被 `src/ui/chrome.rs` 注释与 `HISTORY.md` 引用） | 自检（引用路径成立） |
| `docs/superpowers/plans/2026-11-14-info-panel.md` | 已执行完毕的计划存档（m342；执行后不再更新，同类新工作另开新文件） | 自检（与同名 spec 成对存在；任务状态见该文件顶部状态行） |
| `docs/superpowers/specs/2026-11-14-info-panel-design.md` | 设计变更时（被实现计划与 `HISTORY.md` 引用） | 自检（引用路径成立） |
| `docs/superpowers/plans/2026-11-15-fullscreen-retire-plugin-refresh.md` | 已执行完毕的计划存档（执行后不再更新，同类新工作另开新文件） | 自检（与同名 spec 成对存在；任务状态见该文件顶部状态行） |
| `docs/superpowers/specs/2026-11-15-fullscreen-retire-plugin-refresh-design.md` | 设计变更时（被实现计划与 `HISTORY.md` 引用） | 自检（引用路径成立） |
| `docs/默认打开方式策略-UserChoice哈希.md` | 文件关联策略正本（自算 UserChoice 哈希）：判定链、哈希算法口径、注册表落点任一变化时；实现落点 `src/platform/association.rs` | 自检 + `cargo test --lib platform::association -- --test-threads=1` |
| `docs/随包说明.txt` | 随包分发的纯文本快速上手说明（面向拿到发行包的人，不是仓库访客）。★ 真源放 `docs/` 而不是仓根：仓根已有 `README.md`，再摆一份 `.txt` 会让人当成同一份的两份拷贝。版本号**必须写 `{{VERSION}}`**，由 `build/deploy.py` 代入 `Cargo.toml` 的值后落地 `.build\README.txt`（落地名保持 README.txt，解压第一眼认得出）；标题目录、常用操作、源码与反馈地址变化时 | `python build/deploy.py --selftest`（含缺镜像地址 / 残留占位符 / 版本号写死 / 空壳四条红证）+ `6_deploy.bat` 落地字节同源 |
| `docs/MCP接入指南.md` | 宿主五个无头动词的对外契约、任意 AI 客户端的接入与验收方式、外置解码器边界任一项变化；用户要换 AI 客户端来验时先读这一份 | `python build/deploy.py --selftest`（含「随包 docs 混入脚本会红」负向臂）+ `6_deploy.bat` 随包字节同源 |

## 三、补充登记

| 文件 | 何时更新 | 谁验证 |
|---|---|---|
| `build/build_readme.md` | 构建 / 测试脚本名、流水线步骤、环境变量契约变化 | `build/full.bat` 全绿 |
| `build/gen_formats.py` | 解码器仓 `decoders.json` 字段 / 档位变化，或宿主 `BUILTIN_DECODERS` 变化时重生成 `docs/格式覆盖.md` | `python build/gen_formats.py --check` |
| `patches/PATCHES.md`（windui 卷，编号只增） | 每落一枚 windui 补丁加一章；撤除时在原章写「豁免」并给原因 | `python build/hygiene_scan.py` 第 7 查 `patch_parity`（章节 ↔ `.3rd` 标记双向对；读不到任一侧判「本查失明」）+ j13 归档逐字节 |
| `patches/usvg-0.50.0/PATCHES.md`（usvg 卷，U 号只增） | 每落一枚 usvg 补丁加一章；**判废的号不复用**（U02 随 0.48.1 卷退役、判"上游已内建"，见 m406；副本被消费由 j21 守） | j13 归档逐字节（`deploy.py` / `docs_consistency` 的 j13 把 usvg 一起比） |
| `tests/locked_decoder_dll.rs` | 真机「加载中的解码器 DLL 删不掉」这条物证判据变化（独占句柄、改名可行 / 删除 code 5） | `cargo test --release --test locked_decoder_dll -- --test-threads=1`（需要 `.build/decoders` 可寻址） |
| `patches/README.md` | windui 补丁的**机制与生命周期**（登记 + 修改后完整文件归档）变化。★ 标题里**不写份数**：份数是第二正本，上一版写「19 份」时磁盘已到 025 | `python build/hygiene_scan.py` 第 7 查 `patch_parity`（章节 ↔ `.3rd` 标记双向对，机器读的是 PATCHES.md 与本目录归档，不读这句散文） |
| `tests/README.md` | 测试布局（门禁组 vs 探针）变化 | `cargo test --release -- --test-threads=1` 全绿 |
| `tests/probes/README.md` | **探针写法与登记方式**变化（本目录当前零枚探针：探针都要按 `[[test]]` 显式登记才参与构建，没登记就不编译） | 登记过的探针用 `cargo test --release --test <名> -- --test-threads=1` 跑；★ 判据不是 `--example`——`tests/` 下的东西是 `[[test]]`，`examples/` 下的才是 example |
| `tests/docs_consistency.rs` | 新增/删除根文档、登记簿条目变化、考古串回流、src 文件增减、结构文档数字或符号索引漂移（j9 独立走盘 / j10 新鲜度 / j11 生成器自检）、发布目录自洽判据有没有钉子（j14 拉起 `deploy.py --selftest`） | `cargo test --release --test docs_consistency -- --test-threads=1` 全绿 |
| `tests/config_compat.rs` + `tests/fixtures/default.ini` | 新增/修改/废弃 ini 键（fixture 与 DEFAULT_INI 同步改） | `cargo test --release --test config_compat -- --test-threads=1` 全绿 |
| `tests/config_pipeline_e2e.rs` | 新增/修改 config→解码接线（decoders_disabled / decoders_preferred / safe-mode / 解码器目录解析） | `cargo test --release --test config_pipeline_e2e -- --test-threads=1` 全绿（需 `.build/decoders` 已发布） |

## 四、明确不入库（不在本登记簿）

`.temp/`（编译中间产物、临时文件、日志）、`.build/`（发布产物，可分发但不是文档）、
工具状态目录、`*.dll` / `*.exp` / `*.lib` / `*.pdb` / `*.obj`、
草稿与一次性实测转储（落 `.temp/`）。
