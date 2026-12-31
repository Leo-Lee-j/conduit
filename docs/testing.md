# 测试与验收

测试按行为模块组织；下面是可运行入口，不是当前提交的测试结果。逐次日志、截图和性能报告写入忽略目录，不再新增按日期或轮次命名的进度文档。

## 环境隔离

使用 Windows x64 / Rust MSVC 和 Windows SDK，工具链版本以 [CI](../.github/workflows/ci.yml) 为准。常规测试使用隔离数据，不以日常 `state.json`、真实仓库或已安装 CLI 作为可修改夹具。

```powershell
$env:CONDUIT_DATA_DIR = Join-Path (Get-Location).Path 'target/manual-acceptance-data'
cargo run --locked
# 直接打开设置：cargo run --locked -- --settings
```

真实模型、账户、付费调用或额外软件依赖的测试需明确选择，不默认启用全部 `--ignored`。正在使用的程序被 Windows 锁定时，保留现有进程，采用隔离构建/预览程序记录实际验证对象。

## 核心检查

单选下拉使用 GPUI Kit Combobox。`cargo test --locked --features ui-tests --bin conduit app::choice_picker:: -- --test-threads=1`
覆盖同名不同 ID、搜索后行号复用、重新展开时搜索与光标复位、键盘确认、重复选择、Esc/外部点击不写入、禁用项及目录刷新。
设置页迁移还需运行 `app::settings::` 与 `model_picker_` 回归，检查窄窗分类导航、弹窗焦点恢复、服务与模型保存。
操作菜单、带额外操作的列表和复合模型面板保留各自组件。

文档与设计输入单独运行离线检查：

```powershell
python scripts/check-docs.py
git diff --check
```

检查覆盖仓库内 Markdown 文件链接（含图片和引用式目标）、未纳入版本管理的目标，以及误放在设计目录的生成产物；不检查外链可达性或标题锚点。聊天正文夹具的应用文件链接按工作区路径解释。Windows CI 同样执行该检查。

本地、普通 CI 和发布补充验证统一使用：

```powershell
./scripts/check-core.ps1
```

脚本依次检查翻译、格式、Clippy，运行核心测试，最后构建不带测试特性的主程序和更新助手。测试统一开启 `ui-tests`，一次执行普通测试与核心 UI 集成测试，避免先运行普通测试、再重复执行 `app::`。任一步失败都会停止；发布仍要求标签对应提交通过 CI。

Windows CI 将同一脚本拆成 `-Stage Verify`（检查与测试）和 `-Stage Build`
（无测试特性的三个程序入口），在两个 Windows runner 上并行执行。名为 `check`
的总检查只有在两者均成功时才通过，失败、取消或跳过任意一项都不能通过。无参数的
本地检查和发布补充验证仍执行完整流程。每个命令的耗时写入日志和 Actions Summary，
测试编译及程序构建还会生成 `target/cargo-timings/` 报告，上传为保留 3 天的构建产物。

CI 的 Verify 阶段使用 `-TestRunner Nextest`，通过固定版本和 SHA-256 校验的预编译
nextest 执行测试。配置见 [nextest.toml](../.config/nextest.toml)：`git::` 测试最多四路
进程并行，每个进程独立持有语言状态，每个测试使用自己的临时仓库；其余测试独占全部
执行槽位，既不彼此并行，也不与 Git 测试重叠。失败不自动重试，完整报告包含失败和忽略
项，写入 `target/nextest/ci/junit.xml` 并保留 3 天。脚本另行执行 doctests，`pet-core`
测试也照常执行，维持原有覆盖。无参数入口和发布补充验证仍使用 Cargo 串行测试。

本地可显式复现同一并行策略（安装器只下载到临时工具目录）：

```powershell
./scripts/install-nextest.ps1
./scripts/check-core.ps1 -Stage Verify -TestRunner Nextest
```

CI 使用分离的 `verify`、`build`、`release` 缓存，只保存成功任务的依赖产物，
包含仓库内 GPUI vendor 依赖，不缓存整个 `target/`。缓存身份覆盖实际 `rustc`
和 Cargo 版本、构建脚本、依赖清单、锁定依赖、vendor 全部内容及构建相关环境变量，不受其他
预装 Rust 版本影响。仅在一次性 GitHub runner 中固定 vendor 文件时间；vendor
内容变化必定产生新缓存，且不回退到其他键。应用源码保持 checkout 时间，由 Cargo
重新检查。此策略不修改本地 profile、features、rustflags、工具链或增量编译设置。

验证工作流脚本和缓存键可运行 `python scripts/test-ci.py`。缓存路径或规范化规则
变化时应同步提升 `.github/actions/rust-cache/prepare.py` 中的 `SCHEMA`，旧缓存无需
先删除。对比性能时分别记录首次构建与缓存命中后的运行；正式包缓存预热见
[发布指南](releasing.md#发布)。

只保留能发现功能或数据风险的自动测试：

| 核心行为 | 定向检查范围 |
| --- | --- |
| 发送前保存、失败回滚、草稿与附件、队列恢复 | `app::runtime::saves::tests`、`app::queue::tests`、`persistence::` |
| 首页、Design 工作台与版本交接 | `cargo test --locked --features ui-tests --bin conduit design -- --test-threads=1` 覆盖启动恢复、审批与未读导航、按工作区选择项目、窄窗面板切换、更换作品目录、仅修改需求时的工作副本比较、版本差异、当前及历史版本的设计说明、50 条验收项的交接滚动，以及按所选版本新建独立 Coding 草稿 |
| 设计目录快照、二进制资源、路径边界、来源变化、不可变实现基线 | `design::` 覆盖快照和版本差异。浏览器进程的按需启动、初始化中关闭和退出释放另做原生预验 |
| 聊天命令补全、空结果与普通输入、目录刷新、参数限制、通用命令分屏归属与附件保留、Skill/MCP 小窗搜索和扫描生命周期 | `commands::`、`app::commands::tests`、`app::commands::extensions::tests`、`app::composer::tests`、`app::runtime::saves::tests`、`protocol::codex_commands::`、`protocol::opencode::commands::` |
| 子代理键盘展开、历史、任务复制与草稿保护 | `app::subagents::`、`app::ui_tests::subagent_panel_tracks_concurrent_tasks_and_disconnects_without_false_success` |
| 数据持久化、迁移、正文完整性、过期加载隔离 | `store::`、`transcript::`、`app::transcripts::tests` |
| 多引擎协议、权限审批、用户输入、会话恢复 | `protocol::`、`cli_adapter::`、`chat_runtime::` |
| 取消、异常退出、子进程与终端清理 | `child::`、`chat_runtime::`、`terminal::` |
| 跨会话隔离、审批失效、插件权限与路径边界 | `app::ui_tests`、`app::notifications::tests::approvals`、`plugins::`、`plugin_packages::` |
| 内容分栏的发送目标、预览归属、异步刷新、引用定位、比例持久化及事件驱动预览刷新 | `app::files::panes::tests`（含 `layout` 的真实拖动/窄窗/新视图恢复、`watch` 的磁盘通知/内容校验/隐藏与关闭隔离）、`app::files::watch::tests`、`app::github::tests`、`app::usage::tests`、`store::tests::ui_settings_default_to_five_sessions_and_roundtrip`、`store::tests::content_split_ratio_defaults_and_rejects_invalid_preferences` |
| 双聊天共用组件、发送绑定、独立导航和草稿恢复 | `app::files::panes::tests::composer_ui`、`app::files::panes::tests::tabs`、`app::composer::tests`、`app::shell::tests::split`、`app::outline::tests`、`app::user_input::focus_tests`、`app::update::tests` |
| 文件变化、工具证据核对、Unicode 回放及新版本取消 | `content_review_`，覆盖不明确替换/截断 patch/竞争工具拒绝关联、可见快照语义、Markdown 恢复、减少动态效果与跟随暂停 |
| 后台 Git 让位于发送、保存与退出双条件、linked worktree 互斥、草稿回滚及空闲后恢复 | `app::runtime::saves::tests::git_wait`、`app::git_log::tests`、`git::tests::incoming_fetch_cancellation_stops_slow_transport_before_reporting_completion` |
| Git 写操作、更新验签、安装回滚、重启恢复 | `git::`、`update::`、`app::update::tests` |

纯布局尺寸、渲染次数、缓存命中次数、主题样式和品牌图标映射交由界面改动时人工验收。滚动保留异步正文、流式输出与待处理输入的行为回归，不逐一锁定控件几何尺寸。缓存测试检查过期结果隔离和数据正确性，不要求指针复用或固定解析次数。新增测试应说明它保护的核心行为；已有覆盖足够时扩展现有用例，不为每个控件或辅助函数增加一组测试。

同一逻辑的输入变体优先用表驱动测试，并在断言中标明场景；设置持久化复用往返夹具，比较完整设置，保留旧版本默认值与非法输入检查。已有端到端用例覆盖的辅助函数成功路径不重复建夹具；数据丢失、权限边界、取消恢复和过期异步结果仍保留独立回归。

示例文件若被演示脚本或测试作为输入读取，应随夹具保留。Shell 原型的资源隔离、测量验证器和显式性能探针有独立用途，按[插件验证](plugins/validation.md)运行，不并入主程序常规检查。

小改动可先运行相关范围，例如：

```powershell
cargo test --locked --features ui-tests --bin conduit chat_runtime:: -- --test-threads=1
cargo test --locked --features ui-tests --bin conduit app::runtime::saves::tests -- --test-threads=1
cargo test --locked --lib update:: -- --test-threads=1
```

选择筛选条件后核对实际执行数量，避免零测试通过。默认忽略的真实 CLI / 账户测试不进入 CI，按需明确选取单个用例。子进程测试以握手信号确认启动，再检查取消和资源释放，不把冷启动耗时算作清理耗时。

### AI 审查真实模型验收

`review::ai::live_tests::real_model_review_repair_and_verification` 使用已登录的 Claude CLI 和真实模型服务，默认忽略。显式设置可执行文件路径后运行，可能产生模型费用；模型配置沿用 CLI 默认值，也可通过 `CONDUIT_CLAUDE_TEST_MODEL`、`CONDUIT_CODEX_TEST_MODEL` 指定。

```powershell
$env:CONDUIT_REVIEW_LIVE_CLAUDE = 'C:/path/to/claude.exe'
# 可选：加入 Codex 跨引擎复核，并由 Codex 完成修复后复验。
$env:CONDUIT_REVIEW_LIVE_CODEX = 'C:/path/to/codex.exe'
cargo test --locked --features ui-tests --bin conduit review::ai::live_tests::real_model_review_repair_and_verification -- --exact --ignored --nocapture --test-threads=1
```

验收在独立临时 Git 仓库中制造一个边界条件错误，复用产品的需求绑定、风险提示、请求格式、CLI 运行时、报告导入与验证命令执行器。先确认真实命令失败，再由模型审查、提出修复并复验；修复内容限定为一个允许的比较运算符，由夹具写入文件，不执行任意模型生成的脚本。设置 Codex 路径时，第二引擎复用第一份请求的原始材料，跨引擎结果不能缺失或以单引擎结果替代。

通过要求包括：实际发现成功导入、修复前后命令分别退出 12 和 0、复验逐项关联原发现和修复版本、结论为 `fixed`，且意见仍为待复核、验收项未勾选、文件未标为已查看。模型请求禁用工具并使用新会话；每轮最多等待 180 秒，超时请求取消并等待运行时清理。普通测试和 CI 不访问模型账户。

请求、助手正文、模型调用状态、命令结果和最终 `summary.json` 保存在 `target/review-live-<时间>-<进程>/`，临时仓库路径记在 `fixture.json` 中。仅最终 `summary.json` 的 `passed: true` 表示该次验收通过；`cross_engine` 明确记录是否覆盖第二引擎。失败不会自动重试或伪造模型回复。该验收覆盖运行时与审查领域逻辑，不替代桌面点击流程、完整开发任务或不受限模型编辑的验收。

CLI 自身的服务重试会记录在 `<轮次>-failures.json`（最近 32 条），轮次结果同时保留失败原因、最后活动和取消原因。诊断超时时先检查这些记录中的 HTTP 状态与错误类型；CLI 显示已登录、服务首页可达均不等于消息接口可用。认证失败或服务端无可用账户时，修复对应配置或等待服务恢复后再显式重跑，不把纯等待或取消当成验收通过。

## Windows 人工验收

Design 工作副本预览使用 `cargo test --locked --features ui-tests --bin conduit app::design_mode::preview::` 检查保存与原子替换。`artboard` 测试过滤器覆盖多文件导入、对话目标与选中方案确认，以及会话执行时自动打开预览、窄窗和弹窗隐藏时延迟打开、手动关闭、失败重试和选择 HTML 时的竞态。GPUI 测试验证启动请求与状态，真实 WebView 仍需窗口验收。用 Node 22+ 运行 `node --test scripts/tests/design-preview-live.test.mjs scripts/tests/design-boards.test.mjs` 可验证 Chromium 里的多板选择、平移缩放、逐板刷新、变化定位和点选反馈。画布回归同时检查聚焦时的响应式宽度、手动缩放后的中心保持，以及真实子页面在切板、切工具、切设备、Esc 和刷新后的点选取消。测试会查找本机 Edge 或 Chrome，也可通过 `CHROMIUM_PATH` 指定浏览器。

在 Windows 桌面验收时，进入含多个画板的 Design 项目，确认无需点击“打开预览”便显示页面，再保存其中一个 HTML。截取整个可见窗口，检查左栏对话与右侧画板同时可见，且光标标出刚改动的元素。点击「点选反馈」并选择页面元素后，直接键入中文修改要求，确认内容追加在元素信息后、原草稿保留且没有自动发送；窄窗应自动切回对话。普通浏览画板后再次点击对话输入框，也应能正常键入。`design_annotation` 测试过滤器覆盖草稿、光标、焦点、窄窗回切及不可编辑会话保护；原生 WebView 与输入法焦点仍需桌面验收。打开「设计说明」检查画布让出弹窗，关闭后检查画板和选中项恢复。手动关闭预览后等待几个刷新周期，确认保持关闭且可重新打开。WebView 自身的截图无法检出桌面窗口遮挡。

Design 受管理工作目录回归同样包含在 `design` 测试过滤器中：检查不同工作区/项目隔离、会话共享目录、原工作区仍用于 Coding、实际离线 CLI 的执行目录、资源复制与原文件保留、旧项目迁移、首次 HTML 自动发现和不安全路径拒绝。全窗验收另需在新项目发送设计要求，确认首次输出自动显示，并检查输出位于应用数据目录中。

画板 Chromium 测试还覆盖追加后的页面、选中项与手动视图，以及快照的画布操作、点选反馈和禁用自动刷新。Windows 验收时分别用手动导入、目录扫描和清单发现追加画板，确认原画板中的已输入内容和滚动位置保留，再修改新增画板的文件并确认自动刷新。切到快照后，保存工作副本并确认快照画面保持原版。

Design 下拉列表回归使用 `cargo test --locked --features ui-tests --bin conduit design -- --test-threads=1`。覆盖单行标题与 ID 搜索、复制原生 ID 且不切会话、待生成 ID 的禁用状态、键盘选择、新建对话、归档草稿保留、删除确认与取消、运行中及只读保护、空项目重新进入、对话栏新建项目入口、工作副本与快照切换，以及 Esc、外部点击和模式切换时的关闭。画板截帧测试覆盖 PNG 解码、错误拒绝及关闭后迟到回调隔离。原生验收另需检查菜单展开时保留当前画面而非白板、菜单可操作，关闭或移除下拉入口后恢复实时画板；静帧和逻辑测试不能代替原生窗口的层级验证。

[smoke.ps1](../scripts/smoke.ps1)提供窗口启动冒烟，[ui-acceptance.ps1](../scripts/ui-acceptance.ps1)提供自动预验。运行前阅读脚本参数和环境要求。隐藏进程仍在运行、一次截图或 GPUI 模拟输入均不能替代完整人工验收。

| 场景 | 验收重点 |
| --- | --- |
| 输入与 IME | 微软拼音和另一常用输入法；候选确认不误发送，换行、`@`、双 Shift、Esc 与粘贴互不抢占 |
| 会话并发 | 多工作区/多引擎持续输出，切换保留草稿和阅读位置，停止只影响目标任务，审批不会串会话 |
| Design 与 Coding | 首页和 Coding 不创建预览；恢复 Design 后手动打开，初始化中切走也不重新出现；单实例预览、设备切换、点选反馈只填草稿、完整版本确认、交接保存后切换且不自动发送、旧 Coding 基线保持不变；关闭后确认所属浏览器进程最终退出 |
| 工作区长列表 | 100 条会话展开后从中间精简；标题吸顶与跨组替换、标题上的滚轮、置顶保留、当前聊天与草稿不变；标题右侧浅底列表图标和底部“精简列表”均可点击，鼠标精简无边框，键盘圆角焦点不改变行尺寸与位置 |
| 队列与恢复 | 排队、撤回编辑、保存失败、取消、普通退出及更新后恢复正文与附件，不重复发送 |
| 阅读与文件 | 长回复、代码、Mermaid、文本选择复制、冷正文加载/重试、精确/模糊查找和独立滚动；Markdown 悬浮大纲的层级、折叠、重复标题跳转、窄视口和内容刷新 |
| 内容分栏 | 两聊天并排独立显示流式消息、草稿和发送目标；切换/搬回/关闭不串会话；跨工作区参考文件不改变发送目标；全区/并排搬移、组内批量关闭、窄窗切组与比例恢复；拖动比例后重启，重新打开并排时恢复比例且不自动重开文件；双文件刷新、旧快照保留及删除重建恢复；同大小同时间戳覆盖、原子替换、重命名和目录替换后继续刷新；隐藏/关闭后旧通知隔离 |
| 文件变化与回放 | 普通刷新不滚动或切文件；修改块与删除边界；主动回放、暂停/继续/重播、返回当前 Markdown；中文/组合字符/emoji、查找和复制当前可见内容；滚动/换会话/隐藏暂停跟随，新版本结束旧回放 |
| Git | 部分暂存与未选中文件、按钮状态、分支鼠标菜单、冲突恢复、标签推送失败重试、统一通知；自动远端检查期间发送后自动取消检查并继续发送，自动暂存期间等待完成，手动操作仍拦截；连续追问时后台操作延后 |
| 终端 | 实际 cwd、中文/空格路径、TUI/鼠标、Ctrl+C 与复制区别、多行粘贴、切换/收起/关闭及子进程清理 |
| 设置 | 表单未保存离开、只读、模型/来源切换、敏感信息、CLI 检查与安装状态、MCP 检测取消 |
| 通知 | 后台消息不抢焦点，导航来源正确，过期审批不可执行，长错误可阅读复制 |
| 更新 | 真实签名 A → B 升级、助手权限、运行任务屏障、磁盘不足、坏包、失败恢复、重启草稿 |
| 无障碍与窗口 | 键盘与 Narrator、可见焦点、弹窗 Esc、系统缩放、多屏、长路径和状态颜色之外的文字表达 |

至少覆盖明暗主题，850×500、1100×700、1200×800、1600×1000 逻辑视口，以及 100%/125%/150%/200% DPI。重点操作不能被长说明或错误挤出可见区；测量输入和滚动延迟，不用静态尺寸推断实际响应。

2026-11-22 内容分栏 Windows 原生预验：使用独立 `CONDUIT_DATA_DIR` 和系统临时目录 workspace，确认种子会话与样例 `reference.md` 隔离加载。1600×1000 下文件双击打开、Markdown/代码块渲染、全区转并排、拖动分割条、866×600 窄窗切组及放大恢复均已截图核对；在同一打开文件窗口另测 850×500（系统最小窗口约束到 866×508）、1100×700 与 1200×800。外部磁盘更新在同一窗口显示新文本和 `+2 / -2` 变化提示。拖动后的 `content_split_ratio=0.5750636` 在新进程重新打开并排时保留。截图和 UIA 记录位于 `target/content-panes-acceptance/next-20261122-run4/out/`，隔离数据位于对应 `data/`，workspace 位于 `%LOCALAPPDATA%/Temp/conduit-content-panes-acceptance-20261122-run4/workspace/`。首次文件预览关闭请求 5 秒未退出；保留该首次超时记录，随后空白会话及并排文件预览两次正常关闭重试均成功，所有操作仅针对路径核验的隔离 PID。本预验不覆盖 DPI 多档、IME、辅助技术或真实 CLI 并发，也不等同人工签收。

## 结果记录

每次验收记录提交或工作区差异、可执行文件/源码身份、工具链、数据目录、命令、退出码、通过/失败/忽略数及产物路径。中断、超时、环境缺失和未执行分别记录；重跑成功保留首次失败，不追认整轮一直通过。

人工结果需要实际操作步骤、窗口/DPI/主题、预期与观察。截图和日志保留在 `target/` 或原型 artifacts，不提交账户数据或凭据。性能使用固定负载和完整报告，见[性能与指标](performance.md)；Shell 的 G1–G6 准入另见[插件验证](plugins/validation.md)。

新增回归放进所属模块，不按审查批次另建测试文件。更新实现约束和验收清单即可，无需将每次命令输出追加到长期文档。

Codex 模型切换恢复回归：`protocol::codex_model_switch::` 覆盖旧模型压缩失败后的单次恢复、原会话身份、已保存输入不重复发送、执行后的错误不重试，以及修复失败和过期事件隔离。`chat_runtime::adapter_tests::adapter_restart_waits_for_cleanup_and_cancellation_prevents_the_second_launch` 验证重连前进程清理及取消屏障。设置 `CONDUIT_CODEX_EXE` 为原生可执行文件绝对路径后，显式运行 `cargo test --locked --features ui-tests --bin conduit chat_runtime::codex_tests::installed_codex_recovers_removed_model_without_duplicate_input -- --exact --ignored --nocapture --test-threads=1`，使用独立配置和本地模拟模型复现 A → B、删除 A 后的历史压缩错误，并检查 B 恢复续聊、原生会话 ID 与用户消息唯一性。产物保存在 `target/model-switch-native/`，不连接真实模型服务。

子代理导航与编辑回归：`cargo test --locked --features ui-tests --bin conduit app::subagents:: -- --test-threads=1`。覆盖主任务持续输出、任务行/详情/返回的键盘操作、根草稿与输入选区保留、错误目标与重复原生 ID 拒绝关联、读取失败返回、标签路由恢复及主记录缺失时禁止误发。同时覆盖独立子草稿、附件恢复、来源身份隔离、发送前保存、定向控制回执和根记录删除保护；真实 CLI 的子会话写入或停止能力由下述原生探针验证。


子会话交互回归使用 `app::subagents::`、`protocol::subagents::`、`cli_adapter::child_history::` 三组过滤器，覆盖独立输入恢复、历史/实时去重、保存门闩、旧回合拒绝及未知命令不重发。跨模块回归包括 `app::runtime::saves::`、`app::queue::`、`app::transcripts::`、`app::update::` 和通知/审批测试。

原生协议探针：`python scripts/probe-subagent-protocol.py --codex <绝对可执行文件路径>`。探针使用独立 CODEX_HOME 和本地合成模型响应，验证真实父子关系的定向控制、历史与续聊，不连接真实模型服务。成功必须包含全部断言；结果和原生事件在 `target/subagent-protocol-probe/`，不作为实际模型质量或真实窗口验收证据。


多引擎子历史回归增加 `history::children::` 和 `protocol::claude_tasks::`，覆盖 OpenCode 全量快照/祖先链、Claude 分支/sidecar/结构化 agent 身份、截断尾行与损坏记录、累计读取预算和数据源覆盖。`app::subagents::` 同时验证原生 provider 身份、父连接持有时禁止续聊、Claude 只读降级以及错误来源不重新绑定。

OpenCode 子会话端到端验收显式执行：`cargo test --locked --features ui-tests --bin conduit chat_runtime::opencode_tests::installed_opencode_subagent_lifecycle -- --exact --ignored --nocapture --test-threads=1`。使用已安装 OpenCode、隔离 XDG/数据库目录及本地 HTTP/SSE 模拟模型；真实创建子任务，读取其原生历史，等待父连接清理后恢复原有子会话 ID，断言旧子上下文保留且父消息不变。Claude 前台/后台子代理生命周期与只读历史验收显式执行：`cargo test --locked --features ui-tests --bin conduit chat_runtime::claude_subagent_tests:: -- --ignored --nocapture --test-threads=1`。隔离 `CLAUDE_CONFIG_DIR`，使用本地 Anthropic SSE 模拟模型，验证真实 Agent/Read 工具流、主子正文隔离、后台子任务延迟完成时父 runtime 等待、子代理 JSONL 历史读取及读取不修改源文件。两组测试均不需要模型账户，但不代表真实模型服务、认证或窗口验收；Claude 子历史仍不可独立恢复、追加或定向中断。


文件参数流回归：`cargo test --locked --features ui-tests content_proposal -- --test-threads=1`；与分栏、磁盘快照及回放一同验证使用 `content_` 过滤器。覆盖原生 Claude 脱敏事件顺序、增量 JSON/Unicode、身份与预算、队列合并、事件数/字节数边界快照替换、多调用拥塞撤销不耗控制保留槽、聊天事件回收预览容量、晚到帧抑制、路径与唯一基线、瞬态状态不进入历史、不写磁盘、暂停/继续/查找/源码与 Markdown 恢复、工具栏按下跨帧重绘后松开的实际指针交互、查找关闭时的焦点归还及外部输入焦点保留、空文件入口、新磁盘版本、并发冲突和取消后迟到事件。

原生文件协议探针（显式选择已安装 CLI，不访问真实模型或日常认证配置）：

```powershell
python scripts/probe-file-tool-stream.py --claude <绝对可执行文件路径>
python scripts/probe-codex-file-stream.py --codex <绝对可执行文件路径>
```

Claude 探针要求真实 Read/Edit/Edit 成功、最终文件一致、参数增量存在及退出码 0；可传 `--fixture <路径>` 导出删去会话 ID、UUID、时间、环境与输出元数据的协议夹具。Codex 探针驱动默认工具集的实际文件写入并记录是否暴露文件变化事件；没有事件表示此次来源不可用于参数预览，不能据此伪造生成动画。产物分别保存在 `target/file-tool-stream-probe/` 和 `target/codex-file-stream-probe/`，包含事件、磁盘内容、退出码及二进制身份。模型服务由本地合成响应替代，这些探针不证明真实模型服务或原生窗口的完整人工验收。


Claude 文件探针也有显式 Rust 测试入口：设置 `CONDUIT_CLAUDE_EXE` 为原生可执行文件绝对路径后，运行 `cargo test --locked --features ui-tests --bin conduit chat_runtime::claude_tests::installed_claude_file_tool_stream -- --exact --ignored --nocapture --test-threads=1`。默认全量检查忽略这个需要已安装 CLI 和 Python 的测试，协议夹具回归照常执行。


文件监听回归：`cargo test --locked --features ui-tests --bin conduit content_watch -- --test-threads=1 --nocapture`。原生测试覆盖目录通知、同 metadata 覆盖、原子替换、重命名、删除重建、双文件、目录重新布防、订阅失败后恢复及退出释放；纯逻辑测试覆盖 75 ms 去抖、250 ms 连续变化上限、有界 dirty 槽和代际隔离。GPUI 测试冻结 metadata 轮询以单独验证事件驱动的快照更新，输出 `content_watch_latency` 耗时，并验证同 metadata 变化撤销提案、低频内容核对兜底、隐藏后不读与恢复可见时核对。此回归不替代真实网络目录、原生窗口、多屏 DPI、IME 或长时间并发人工验收。

2026-11-22 文件监听增量验证：完整核心检查 937 通过、27 忽略、0 失败；严格 Clippy、格式、文案、vendor 及三个无测试特性入口开发构建通过。最终专项 8 项通过，六类真实磁盘操作的本机预览更新耗时为 161–248 ms，复测冻结 metadata 轮询，不与全量结果重复计数。日志和受检源码校验记录以 `target/content-file-watch-` 为前缀，详细采样值见设计文档的事件刷新章节。
