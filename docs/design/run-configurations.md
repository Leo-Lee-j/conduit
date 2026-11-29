# 运行配置（Run Configurations）设计

状态：设计中（P1 范围已确认：Node、Java、Python 首批支持）

## 1. 背景与目标

`docs/project-tools.md` 目前写明“不提供项目运行配置”。从 IDEA 等 IDE 迁移过来的用户需要在 Conduit 里完成“改参数、启动、看日志、停止/重启”的闭环。

目标：

- 提供与语言无关的运行配置：调用某个程序、传入参数、注入环境变量、在指定目录运行，输出进入终端标签。
- 自动嗅探项目类型，打开面板即可看到可运行的候选，一键运行或保存。
- P1 首批支持 **Node、Java（Maven / Gradle / jar）、Python**，外加通用 Command 模板。
- 停用插件时零开销；启用但未打开面板时不扫描。

非目标：

- 断点调试（仍交给 IDEA / VS Code；P2 提供调试端口开关，可用 Remote JVM Debug 等方式连接）。
- 构建系统、依赖安装、任务编排工具。
- 可从 GitHub 单独安装或更新：本功能随主程序发布。

## 2. 插件形态

采用**宿主内置原生插件**，与 `conduit.programmer-encourager` 相同：Rust 代码编进主程序，在 `src/plugins/builtins.rs` 声明贡献，界面由 `src/app/plugin_ui/` 渲染。

| 形态 | 能否承载 | 原因 |
| --- | --- | --- |
| 宿主内置原生贡献 | 可以 | 原生代码，可直接调用终端 Runtime |
| Shell 脚本插件（P2-A 原型） | 不行 | 只授权 `workspace.metadata.read`、`session.summary.read`，无进程/文件权限 |
| 可安装包（GitHub 目录） | 不行 | 只支持声明式 `kind: file-icons` |

插件形态带来的是代码边界和开关隔离，不会降低被启动进程本身的开销。可执行插件完成 G1–G6 准入后，可再评估迁出。

### 2.1 贡献声明

- Owner：`conduit.run-configs`（保留 `conduit.*` 命名空间，以宿主身份注册）。
- 视图：`conduit.run-configs.panel`，`Location::Right`，`Scope::Workspace`。
- 命令（均为 `ArgumentPolicy::None`）：
  - `conduit.run-configs.run-selected`、`.stop`、`.restart`：`Scope::Workspace`，`requires_writable: true`
  - `conduit.run-configs.open-panel`：打开右侧视图
- 状态栏项：显示“▶ 当前配置名 · 运行状态”，点击执行 `run-selected`（同 owner、同 scope、无参数命令，满足注册校验）。
- 宿主补充：`HostCatalog` 增加 `play` 图标；为面板 renderer 调用 `allow_renderer`，写法参照 `ENCOURAGER_VIEW`。

### 2.2 性能预算

| 状态 | 开销 |
| --- | --- |
| 插件停用 | 零：不注册贡献，不分配 renderer |
| 启用、面板未打开 | 注册表一条 owner + 一个状态栏项；不扫描 |
| 打开面板 | 后台执行一次有界嗅探；无常驻文件监听，手动刷新 |
| 运行中 | 等同一个普通终端标签 |

应用启动时不做任何扫描。

## 3. 分层架构

| 层 | 职责 | 与语言的关系 |
| --- | --- | --- |
| 执行层 | `(exe, args, env, cwd)` 交给 ConPTY + Job 运行，输出进终端标签，负责停止、重启、进程树清理 | 无关 |
| 模板层 | 把配置字段翻译成最终命令 | 每种项目一个模板 |
| 嗅探层 | 只读扫描工作区，产出候选配置 | 每种项目一个探测器 |
| 工具链层 | 列出可选运行时版本，生成要覆盖的环境变量 | 每种运行时一个提供者 |

代码布局：

```
src/run_configs.rs               纯数据：模型、校验、模板 → 命令构建（可单测，不依赖 GPUI）
src/run_configs/detect.rs        探测器接口与调度（有界、后台）
src/run_configs/detect/node.rs   Node 探测器
src/run_configs/detect/java.rs   Maven / Gradle / jar 探测器
src/run_configs/detect/python.rs Python 探测器
src/run_configs/ready.rs         就绪信号匹配
src/app/plugin_ui/run_configs.rs 面板渲染与表单
src/plugins/builtins.rs          新增 run_configs() 与 renderer 白名单
```

## 4. 数据模型

语言专属字段放在模板枚举里各自携带，便于逐模板校验：

```rust
struct RunConfig {
    id: u64,
    workspace: PathBuf,
    name: String,
    cwd: String,                      // 相对工作区，规范化后不得越界
    env: Vec<EnvVar>,                 // { key, value, sensitive }
    toolchain: Option<ToolchainRef>,  // P2：JDK / Node 版本 / Python 解释器
    template: Template,
}

enum Template {
    Command   { program: String, args: Vec<String> },
    Maven     { goals: Vec<String>, jvm_args: Vec<String>, profiles: Vec<String>, debug_port: Option<u16> },
    Gradle    { task: String, jvm_args: Vec<String>, profiles: Vec<String>, debug_port: Option<u16> },
    JavaJar   { jar: String, jvm_args: Vec<String>, app_args: Vec<String>, debug_port: Option<u16> },
    NodeScript{ manager: NodeManager /* Npm|Pnpm|Yarn|Bun */, script: String, args: Vec<String> },
    Python    { interpreter: Option<String>, target: PyTarget /* Script(path)|Module(name) */, args: Vec<String> },
}
```

模板只负责输出 `(exe, args, env)`；参数始终是 `Vec<String>`，从不拼接 shell 字符串。

### 4.1 模板翻译规则

- **Maven**：优先 `mvnw.cmd`，否则 `mvn`。`spring-boot:run -Dspring-boot.run.jvmArguments="…" -Dspring-boot.run.profiles=…`。`MAVEN_OPTS` 只影响 Maven 自身 JVM，不用于传应用参数。
- **Gradle**：优先 `gradlew.bat`。`bootRun`，JVM 参数通过 `JAVA_TOOL_OPTIONS` 传入。
- **JavaJar**：`java <jvm_args> -jar <jar> --spring.profiles.active=… <app_args>`。
- **NodeScript**：`<manager> run <script> [-- args]`（yarn / bun 按各自语法）。
- **Python**：解释器优先 `.venv\Scripts\python.exe`（直接调用，无需 activate，同时设置 `VIRTUAL_ENV`）；`Script` → `python <path> args`，`Module` → `python -m <name> args`（如 `-m uvicorn app:app`）。
- **Command**：原样执行 `program args`。

## 5. 项目嗅探

### 5.1 探测器接口

```rust
trait Detector {
    fn id(&self) -> &'static str;
    fn detect(&self, root: &WorkspaceView) -> Vec<Candidate>;
}
struct Candidate {
    config: RunConfig,
    confidence: Confidence,  // Certain | Guessed（推测，需用户确认）
    reason: String,          // 例如“package.json scripts.dev”
}
```

`WorkspaceView` 是只读、有界的文件访问封装，探测器无法绕过上限。

### 5.2 P1 规则

| 类型 | 依据 | 候选 |
| --- | --- | --- |
| Node | `package.json` 的 `scripts`；包管理器按 `packageManager` 字段，其次锁文件（`pnpm-lock.yaml` / `yarn.lock` / `bun.lock*` / `package-lock.json`） | 每个 script 一张卡片，`dev`、`start` 排前，Certain |
| Java / Maven | `pom.xml` 含 `spring-boot-maven-plugin` | `spring-boot:run`，优先 `mvnw`，Certain |
| Java / Gradle | `build.gradle(.kts)` 含 `org.springframework.boot` | `gradlew bootRun`，Certain |
| Java / jar | `target/*.jar`、`build/libs/*.jar` | jar 模板，Certain |
| Python | 解释器：`.venv` / `uv.lock` / `poetry.lock`；入口：`pyproject.toml` 的 `[project.scripts]`、`manage.py`（Django `runserver`）、根目录 `main.py` / `app.py` | `[project.scripts]` 与 Django 为 Certain，其余为 Guessed |

Spring profile 取自 `src/main/resources/application-*.yml|yaml|properties`，在表单中显示为可点选标签。

### 5.3 约束

- **只读，不执行**：嗅探不运行 `npm`、`gradle`、`python` 等任何程序；打开陌生仓库不会执行其代码，候选必须由用户点击才运行。
- **有界**：只扫根目录，最多再下探两层以识别 monorepo（`package.json` 的 `workspaces`、Maven `<modules>`、Gradle `settings.gradle`）；限制文件数、单文件大小（如 1 MiB）与总耗时；超限时返回已得结果并提示“部分结果”。
- **触发时机**：首次打开面板或手动刷新；不常驻监听。
- 解析失败的文件只影响对应探测器，不影响其他候选。

## 6. 就绪信号

每个模板可带可选的就绪正则，匹配终端输出后：

- 状态从“启动中”变为“运行中”；
- 识别出的 URL 可一键打开，复用现有“产物收藏”的打开方式。

内置示例：`Local:\s+(http://\S+)`（Vite）、`Tomcat started on port\(?s?\)?:?\s*(\d+)`、`Uvicorn running on (http://\S+)`、Django `Starting development server at (http://\S+)`。匹配在已有终端解析路径上按行进行，限制单行长度，不引入额外日志系统。

## 7. 执行层改动（P0）

1. **环境变量注入**：`src/terminal/pty.rs` 中 `CreateProcessW` 当前环境块为 `null`。改为可选传入覆盖值，与父环境按不区分大小写的键合并、排序，生成 UTF-16 环境块，并加 `CREATE_UNICODE_ENVIRONMENT`。`Runtime::command` 增加 `env` 参数。
2. **会话来源**：`Session.environment` 改为来源枚举 `Shell | Remote(Environment) | Run(config_id)`，使 `restart_terminal` 可按配置重跑，面板可找到配置对应的标签。
3. **终端名额**：当前每工作区 4 个、全局 8 个，已退出标签也占名额。改为每个配置固定对应一个标签，重跑复用；运行标签独立计数（每工作区 6、全局 12），与手工 shell 分开。
4. **`.cmd` / `.bat` 安全启动（必做）**：`npm`、`pnpm`、`yarn`、`mvnw.cmd`、`gradlew.bat` 均需经 `cmd.exe /c`，存在 BatBadBut 注入风险。参数含 `% ^ & | < > "` 等字符时，按批处理规则转义，无法安全转义则拒绝并提示原因。Python 直接调用 `python.exe`，不经过 cmd。
5. **停止**：先发 Ctrl+C，超时后由 Job 结束整个进程树（覆盖 vite、esbuild 等派生子进程）。

## 8. 面板体验

1. **打开即可用**：无配置时直接显示嗅探候选卡片，每张卡片有“运行”“保存”；Guessed 候选带“推测”标记。
2. **表单两层**：基础区（名称、模板字段、profile、JVM 参数、环境变量）；高级区默认折叠（工作目录、工具链、原始命令）。
3. **命令预览**：底部实时显示最终命令行。
4. **环境变量**：支持粘贴 `KEY=VALUE` 多行或 `.env` 内容自动拆分；可标记“敏感”。
5. **运行反馈**：一键运行并聚焦对应终端标签；状态栏可运行、停止、重启。启动报错时可把选中的堆栈附到 AI 草稿（复用现有功能）。

## 9. 存储

- **P1**：存应用数据，与 `Environment` 共用 `Workflow` 的持久化与上限（50 条），沿用现有编辑身份与工作区校验规则；不进仓库，不产生合并冲突。
- **敏感变量（P2）**：复用 `forge-tokens.json` 的 DPAPI 加密方式单独保存，配置中只存引用；敏感值不得出现在状态文件、日志或命令预览中（预览显示 `***`）。
- **P3**：支持导入导出 `.conduit/run-configs.json` 供团队共享，导出不含敏感值。

## 10. 工具链（P2）

选 JDK、Node 版本、Python 解释器本质都是“注入环境变量”，统一抽象为 `Toolchain` 提供者：列出候选版本并生成环境覆盖。

- JDK：`JAVA_HOME`、`Program Files\Java|Eclipse Adoptium|Zulu`、`~/.jdks`、scoop；读取 `release` 文件获得版本；设置 `JAVA_HOME` 并前置 `bin` 到 `PATH`。
- Node：nvm-windows、fnm、volta 的版本目录前置到 `PATH`。
- Python：`.venv`、uv、poetry、`py -0p` 不执行，改为读取注册表 / 已知目录。

检测同样后台、有界、不执行项目代码。

## 11. 分期

| 期 | 内容 | 验收要点 |
| --- | --- | --- |
| P0 执行层 | 环境块注入、`Runtime::command` 增加 env、会话来源枚举、运行标签独立名额、`.cmd` 安全启动、进程树停止 | 真实 ConPTY 测试：环境变量覆盖、中文路径、批处理参数注入被拒、进程树清理 |
| P1 MVP | 插件注册、面板、通用 Command、**Node scripts**、**Maven / Gradle / jar**、**Python（venv + 脚本/模块/Django）**、探测器接口、命令预览、运行/停止/重启、状态栏、就绪信号 | 停用插件后零注册；未打开面板时不扫描；同一配置重跑复用标签；嗅探不启动任何进程；三种语言各有候选测试夹具 |
| P2 | Toolchain 选择、敏感变量 DPAPI、调试端口、导入 IDEA（`.idea/runConfigurations/*.xml`、`.run/*.run.xml`）与 VS Code（`.vscode/launch.json`）配置、多配置组合启动 | 敏感值不出现在状态文件和日志中 |
| P3 | `.conduit/run-configs.json` 导入导出；Cargo、Go、.NET、docker-compose 探测器 | 导出不含敏感值 |

## 12. 待定事项

以下按推荐方案先行写入，实现前可调整：

1. 存储：P1 存应用数据，P3 再支持项目内文件。
2. 运行标签：每个配置固定一个标签，独立名额（每工作区 6、全局 12）。

## 13. 文档同步

> 备注：以下两处文档改动由用户在另外的会话中处理，本设计任务不修改。

- 修改 `docs/project-tools.md` 中“不提供项目运行配置”的描述。
- 插件 README 的当前状态表加入 `conduit.run-configs` 内置插件。
