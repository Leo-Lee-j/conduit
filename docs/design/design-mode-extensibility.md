# Design 模式扩展性架构

**状态**：阶段 1C 素材类别配置已接入；专用预览、后处理、导出及插件 API 待实现（2026-12-07）\
**触发**：游戏素材调研引出的设计问题——Design 模式应该是固定类型还是可扩展框架？

## 实施评估与当前边界（2026-12-07）

采用渐进式扩展方向，先提取已有类型策略，再用游戏素材验证第二个实现。
下文的完整 trait、游戏素材、注册表和插件示例仍是候选设计，以下决定优先于示例：

1. **领域策略放在 `src/design/project_types/`**。纯提示文本和入口偏好不依赖
   `ConduitApp`、GPUI 或 WebView2；UI 只负责选中项目、窗口与事务编排。
   内置实现也不通过处理器直接修改应用状态。
2. **只提取有真实调用者的能力**。本次内部 `ProjectTypeHandler` 接管设计提示、
   自动发现时的首选入口、Coding 交接中的类型说明。使用借用的无状态处理器，
   不在每次渲染或构造提示时分配 `Box`。初始化、校验、后处理、导出暂不设空实现。
3. **宿主负责完整性和副作用**。快照归属检查、文件包含关系、硬链接/重解析点检查、
   有界复制、哈希、不可变版本及会话绑定仍由核心执行。处理器只提供交接的一段文本，
   不能覆盖核心的基线约束；导出能力引入时必须另行定义冲突处理、失败回滚和目标授权。
4. **预览入口与产物清单分开**。当前实际能力是加载工作目录里的静态 HTML，
   并非示例中的内置 `web_prototype.html`。首选入口保持 `index.html`；HTML 入口校验
   仍在宿主。PNG/WAV 等资源已可被快照保存，不能用入口扩展名过滤整份快照。
   游戏素材使用 `gallery.html` 复用该后端，专用播放器另行接入。
5. **持久化格式保持稳定**。新增 `project_type: {"type":"web-prototype"}`，
   缺失字段按旧界面原型加载。后续类型参数放在同一个带标签对象中，阶段 2 不应直接
   改为字符串而丢弃配置。未知类型、未知配置字段或不完整配置以原始 JSON 值保留，
   不静默降级；它们仍能随 Store 加载和保存，只禁用对应项目的进入、执行、预览、捕获与交接。
   这不等于接受任意未来快照格式：文件路径、大小、已知格式版本与元数据哈希仍须通过验证。
6. **版本语义随快照保存**。新捕获使用 revision v2，类型 ID/配置参与元数据哈希；
   交接读取已确认版本中的类型，而非用可变项目配置解释历史版本。项目与版本类型必须一致。
   v1 保留原哈希算法且只能代表界面原型，不接受额外的未参与哈希的类型字段，既有快照无需重写。
7. **开放插件由能力成熟度决定**。类型数量可作参考，不是自动升级到注册表或公开 API 的门槛。
   预览消息必须经过宿主验证和受限动作分发；“验证 HTML 安全性”不足以替代网络隔离、
   来源校验和权限控制，插件也不应直接返回任意外部命令。

### 已落地：阶段 1A–1C

- `DesignProject` 保存类型，旧项目默认 `WebPrototype`；元数据更新禁止改变项目类型。
- `src/design/project_types.rs` 定义内部契约，`project_types/web_prototype.rs` 实现已有行为。
- 新建/续接设计会话、首个预览自动发现、确认版本交接均使用处理器。
- 增加旧数据迁移、快照/基线保持、类型格式与交接保护的回归覆盖；沿用已有发现、导入和快照测试。
- 新建弹窗和项目选择器均可选择界面原型或游戏素材；类型一经创建不能改写。
- `game_assets.rs` 提供游戏素材设计上下文、`gallery.html` 首选入口与冲突检查交接说明。
  两个新建表单均可勾选精灵、音效、地图，默认全选且至少保留一类；创建后类型和配置固定。
  在同一表单中切换类型会保留游戏素材选项，取消后重新打开则恢复默认值，不改动已有项目或草稿。
- 每轮设计上下文带上实际类型、入口和工作目录，不再固定指向 `index.html`。
- 初始草稿明确限定所选素材目录，交接读取快照记录的配置；不根据目录中出现的文件自动改写配置。
- 新版本记录完整类型配置，拒绝类型/配置篡改及跨类型版本绑定；未知类型的原始数据继续保存。
- 回归覆盖固定 v1 哈希、旧快照加载、v2 配置哈希、未知类型 Store 往返、游戏素材创建→捕获→Coding 草稿。
- 素材夹具使用可解码的 16×16 PNG、100ms PCM WAV 和地图 JSON；覆盖 7 种非空配置、
  实际快照资源读取和预览入口解析。该自动回归不等于真实 CLI 生成质量或原生浏览器播放验收。

素材生成仍由用户发送草稿后通过已有 CLI 和可用工具完成；未增加生成服务或质量保证。
原生精灵/音效/地图工具、后处理、引擎自动导出及第三方类型尚未实现。

### 后续范围

当前交接只准备独立 Coding 草稿，不自动写入代码工作区。草稿要求核对目标文件冲突，
保留快照并复制所需资源。若后续增加应用侧导出，需先定义原子发布、冲突处理与失败回滚，
不能按原示例直接“移入 assets/”。专用预览、异步后处理和引擎导出契约由真实需求驱动。

复验入口：`cargo test --locked --bin conduit --features ui-tests design:: -- --test-threads=1`
及 `cargo test --locked --bin conduit --features ui-tests app::design_mode:: -- --test-threads=1`。

---

## 一、问题的本质

### 1.1 当前观察

在调研游戏素材生成时发现：

```
界面原型（现有）：
  - 预览：WebView2 加载 HTML
  - 产物：HTML/CSS/JS 文件
  - 交互：点选元素、实时刷新
  - 交接：快照 → Coding（实现真实组件）

游戏素材（调研中）：
  - 预览：精灵/音效/地图专用预览器（也是 WebView2 加载的 HTML）
  - 产物：PNG/WAV/JSON 文件
  - 交互：点选帧/瓦片、播放动画
  - 交接：快照 → Coding（写入 assets/，生成引擎元数据）
```

**两者的共同模式**：
- 都是"对话 + 多画板对比"的工作台
- 都需要确认不可变版本
- 都要交接到 Coding
- 都要点选反馈、差异对比、版本追溯

**两者的差异**：
- 预览器不同（通用浏览器 vs 专用播放器）
- 产物格式不同（网页文件 vs 资源文件）
- 后处理管线不同（HTML 语法检查 vs 像素网格对齐）
- 交接产物不同（组件代码 vs 资源引用）

### 1.2 自然引出的疑问

> 如果可以做游戏素材，是不是也可以做其他设计路线？
> - 移动应用原型（Figma 风格，导出 React Native）
> - 数据可视化（生成 D3.js / ECharts 图表）
> - API 文档（生成 OpenAPI spec + 交互示例）
> - 数据库 Schema（生成 ER 图 + 迁移脚本）
> - 3D 场景（Three.js / Babylon.js 预览）

**核心问题**：Design 模式应该是：
- **A 方案：固定的几种类型**（界面原型、游戏素材、... 每种硬编码）
- **B 方案：可扩展的框架**（提供扩展点，让第三方或未来的自己添加新类型）

---

## 二、架构选择的权衡

### 2.1 方案 A：固定类型（当前隐含方向）

```rust
pub enum ProjectType {
    WebPrototype,     // 界面原型
    GameAssets {      // 游戏素材
        sprites: bool,
        sfx: bool,
        maps: bool,
    },
    // 未来可能加：
    // MobilePrototype,
    // DataVisualization,
    // ApiDocumentation,
}
```

**实现方式**：
- 每种类型的预览器、后处理、导出逻辑都在 `src/app/design_mode/` 里硬编码
- `match project.project_type` 决定渲染哪个预览器
- 新增类型需要改核心代码、重新编译、发新版本

**优点**：
- 实现简单直接
- 每种类型都能深度定制
- 类型之间可以共享核心逻辑（版本管理、对话、画布）
- 不需要设计扩展 API，没有稳定性负担

**缺点**：
- 扩展性差，第三方无法贡献新类型
- 团队要维护所有类型的代码
- 新增类型的节奏受制于主版本发布周期
- 长期可能导致 `design_mode/` 目录膨胀

**适用场景**：
- 团队明确知道 Design 模式只会支持 2–5 种类型
- 每种类型都是团队主动维护的核心功能
- 不期望社区贡献设计类型

### 2.2 方案 B：可扩展框架

```rust
// 核心框架只定义契约
pub trait DesignProjectType {
    fn id(&self) -> &str;  // "game-assets", "web-prototype"
    fn name(&self) -> &str; // "游戏素材"

    // 预览器
    fn preview_html(&self) -> &str;  // 返回内置 HTML 路径
    fn handle_preview_message(&self, msg: &str) -> Option<Action>;

    // 产物
    fn supported_file_types(&self) -> Vec<&str>; // [".png", ".wav"]
    fn post_process(&self, files: &[PathBuf]) -> Result<Vec<PathBuf>>;
    fn validate(&self, files: &[PathBuf]) -> Vec<ValidationIssue>;

    // 交接
    fn export_format(&self) -> ExportFormat;
    fn generate_coding_draft(&self, snapshot: &Snapshot) -> String;
}

// 注册表
pub struct DesignTypeRegistry {
    types: HashMap<String, Box<dyn DesignProjectType>>,
}
```

**实现方式**：
- 核心提供扩展点：预览器加载、文件处理、导出、交接
- 内置类型（界面原型、游戏素材）也通过扩展点注册
- 第三方可以通过插件贡献新类型

**优点**：
- 可扩展，第三方或未来的团队可以添加新类型
- 核心代码保持简洁，每种类型独立维护
- 社区可以实验性地添加类型，成熟后考虑合并

**缺点**：
- 设计扩展 API 需要前期投入，且要保持稳定
- 扩展点可能限制深度定制（比如核心画布交互）
- 需要文档、验证、沙箱、版本兼容性管理
- 可能过度设计（如果最终只有 2–3 种类型）

**适用场景**：
- 团队预期 Design 模式会有 5+ 种类型
- 希望社区贡献实验性类型
- 长期愿景是 "Design 成为通用的创作工作台"

---

## 三、与现有插件系统的关系

### 3.1 现有插件能力（`src/plugins/`）

当前插件系统提供：
- **右侧视图**（`ViewDescriptor`）：显示工具输出、通知、扩展面板
- **命令**（`CommandDescriptor`）：注册命令、快捷键
- **活动项/状态项**：侧栏入口、状态栏图标
- **文件图标主题**：自定义文件树图标

**作用域**：
- Global（全局）
- Workspace（工作区）
- Session（会话）

**核心约束**：
- 插件不能改变主工作台布局（左侧、主区、右侧的划分是固定的）
- 插件不能接管核心流程（聊天、文件预览、Git）
- 插件是"扩展功能"，不是"替换核心"

### 3.2 Design 类型与插件的层次关系

```
┌────────────────────────────────────────────────┐
│          Conduit 核心架构                       │
├────────────────────────────────────────────────┤
│  模式（Mode）                                   │
│   ├─ 首页（Home）         [核心]               │
│   ├─ Coding               [核心]               │
│   └─ Design               [核心]               │
│       └─ 项目类型（可扩展？）                   │
│           ├─ 界面原型      [内置]              │
│           ├─ 游戏素材      [内置 或 扩展]      │
│           └─ ??? ...       [扩展]              │
├────────────────────────────────────────────────┤
│  插件（Plugins）                                │
│   ├─ 右侧视图             [扩展点]             │
│   ├─ 命令                 [扩展点]             │
│   ├─ 活动项/状态项        [扩展点]             │
│   └─ 文件图标             [扩展点]             │
└────────────────────────────────────────────────┘
```

**关键问题**：Design 项目类型应该在哪一层？

#### 选项 1：Design 项目类型是核心的一部分（方案 A）

```
Design 模式（核心）
  ├─ 对话 + 画布框架（核心）
  ├─ 版本管理（核心）
  ├─ 交接流程（核心）
  └─ 项目类型（核心硬编码）
      ├─ 界面原型
      └─ 游戏素材
```

**理由**：
- Design 模式本身是产品的核心价值
- 项目类型深度依赖核心流程（版本、交接、画布交互）
- 保持设计的一致性和质量控制

#### 选项 2：Design 项目类型是插件（方案 B 变体）

```
Design 模式（核心）
  ├─ 对话 + 画布框架（核心）
  ├─ 版本管理（核心）
  ├─ 交接流程（核心）
  └─ 项目类型扩展点（核心）

插件
  ├─ design-web-prototype（内置插件）
  ├─ design-game-assets（内置插件）
  └─ design-data-viz（第三方插件）
```

**理由**：
- 核心只负责"设计工作流"的抽象
- 具体类型作为插件，可以独立迭代
- 社区可以贡献新类型

---

## 四、推荐方案：渐进式扩展性

### 4.1 核心思路

**不要一开始就做通用框架，但要为未来的扩展留出空间。**

#### 阶段 1：固定类型 + 内部抽象（当前 → P1）

```rust
// src/app/design_mode/project_types/mod.rs
pub(crate) trait ProjectTypeHandler {
    fn preview_config(&self) -> PreviewConfig;
    fn post_process(&self, files: &[PathBuf]) -> Result<Vec<PathBuf>>;
    fn export(&self, snapshot: &Snapshot, target: &ExportTarget) -> Result<()>;
}

// 内部实现
mod web_prototype;
mod game_assets;

pub(crate) enum ProjectType {
    WebPrototype,
    GameAssets { sprites: bool, sfx: bool, maps: bool },
}

impl ProjectType {
    pub(crate) fn handler(&self) -> Box<dyn ProjectTypeHandler> {
        match self {
            Self::WebPrototype => Box::new(web_prototype::Handler),
            Self::GameAssets { .. } => Box::new(game_assets::Handler),
        }
    }
}
```

**要点**：
- `ProjectType` 仍然是 `enum`，外部不可扩展
- 但内部通过 `trait ProjectTypeHandler` 解耦
- 每种类型的实现在独立模块里（`web_prototype.rs`、`game_assets.rs`）
- 核心代码通过 `handler()` 调用，不直接 `match` 类型

**优点**：
- 实现简单，当前可以快速迭代
- 内部解耦，未来重构成本低
- 为扩展留出架构空间，但暂不暴露

#### 阶段 2：内置类型注册（P2 或后续）

```rust
// src/app/design_mode/project_types/mod.rs
pub struct ProjectTypeRegistry {
    types: HashMap<String, Box<dyn ProjectTypeHandler>>,
}

impl ProjectTypeRegistry {
    pub fn new() -> Self {
        let mut registry = Self { types: HashMap::new() };

        // 内置类型注册
        registry.register("web-prototype", Box::new(web_prototype::Handler));
        registry.register("game-assets", Box::new(game_assets::Handler));

        registry
    }

    pub fn register(&mut self, id: &str, handler: Box<dyn ProjectTypeHandler>) {
        self.types.insert(id.to_string(), handler);
    }
}
```

**要点**：
- `ProjectType` 从 `enum` 改为 `String`（类型 ID）
- 内置类型通过注册表加载，不再硬编码
- 仍然不对外暴露扩展点，但内部架构已经支持

**优点**：
- 内置类型独立注册，核心代码进一步解耦
- 增加新内置类型不需要改 `enum`
- 为阶段 3 做好准备

#### 阶段 3：插件扩展点（长期，视需求）

```rust
// 暴露给插件的公开 API
pub trait DesignProjectTypeContribution {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn icon(&self) -> Icon;

    fn preview_html(&self) -> &str;
    fn handle_message(&self, msg: &str) -> Option<Action>;

    fn post_process(&self, files: &[PathBuf]) -> Result<Vec<PathBuf>>;
    fn export(&self, snapshot: &Snapshot, target: &ExportTarget) -> Result<()>;
}

// 插件注册
impl ContributionSet {
    pub fn design_project_types(
        &mut self,
        types: Vec<Box<dyn DesignProjectTypeContribution>>,
    ) {
        // 验证并注册
    }
}
```

**要点**：
- 插件可以贡献新的 Design 项目类型
- API 需要文档、验证、沙箱、版本兼容性
- 只在有明确需求时才做（比如社区强烈要求支持某种类型）

### 4.2 决策树

```
当前需要支持新类型？
  ├─ 是，且是核心功能（游戏素材）
  │   → 阶段 1：内部 trait 解耦，作为内置类型
  │
  └─ 否
      └─ 未来可能有更多类型？
          ├─ 是，且预计 5+ 种
          │   → 阶段 2：内部注册表
          │   └─ 社区有贡献需求？
          │       └─ 是 → 阶段 3：插件扩展点
          │
          └─ 否，只有 2–3 种
              → 保持阶段 1，不过度设计
```

---

## 五、具体扩展点设计（阶段 1）

### 5.1 核心抽象

```rust
// src/app/design_mode/project_types/mod.rs

/// 项目类型的处理器（内部 trait，暂不公开）
pub(crate) trait ProjectTypeHandler: Send + Sync {
    /// 预览器配置
    fn preview_config(&self) -> PreviewConfig;

    /// 支持的文件类型（用于文件选择器过滤）
    fn supported_extensions(&self) -> Vec<&'static str>;

    /// 新建项目时的初始化
    fn initialize_project(&self, working_dir: &Path) -> Result<()>;

    /// 后处理管线
    fn post_process(&self, context: &PostProcessContext) -> Result<PostProcessResult>;

    /// 校验
    fn validate(&self, files: &[PathBuf]) -> Vec<ValidationIssue>;

    /// 导出到目标引擎/格式
    fn export(&self, snapshot: &Snapshot, target: &ExportTarget) -> Result<ExportResult>;

    /// 生成 Coding 草稿
    fn generate_coding_draft(&self, snapshot: &Snapshot) -> String;

    /// 处理预览器消息（点选反馈、交互等）
    fn handle_preview_message(&self, msg: PreviewMessage) -> Option<DesignAction>;
}

pub struct PreviewConfig {
    /// 预览器 HTML 路径（相对于应用资源目录）
    pub html_path: &'static str,

    /// 是否需要实时刷新（文件变化时）
    pub auto_reload: bool,

    /// 支持的设备视口
    pub viewports: Vec<Viewport>,
}

pub struct PostProcessContext<'a> {
    pub files: &'a [PathBuf],
    pub style_pack: Option<&'a StylePack>,
    pub working_dir: &'a Path,
}

pub struct PostProcessResult {
    pub processed_files: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

pub struct ValidationIssue {
    pub level: IssueLevel,  // Error | Warning | Info
    pub message: String,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
}

pub enum DesignAction {
    AppendToDraft(String),
    SelectFile(PathBuf),
    OpenExternalTool(String),
}
```

### 5.2 界面原型实现示例

```rust
// src/app/design_mode/project_types/web_prototype.rs

pub(crate) struct WebPrototypeHandler;

impl ProjectTypeHandler for WebPrototypeHandler {
    fn preview_config(&self) -> PreviewConfig {
        PreviewConfig {
            html_path: "design/previews/web_prototype.html",
            auto_reload: true,
            viewports: vec![
                Viewport::Desktop(1280, 720),
                Viewport::Mobile(390, 844),
            ],
        }
    }

    fn supported_extensions(&self) -> Vec<&'static str> {
        vec!["html", "css", "js", "svg", "png", "jpg"]
    }

    fn initialize_project(&self, working_dir: &Path) -> Result<()> {
        // 创建 index.html, style.css 等模板
        std::fs::write(
            working_dir.join("index.html"),
            "<!DOCTYPE html><html>...</html>"
        )?;
        Ok(())
    }

    fn post_process(&self, context: &PostProcessContext) -> Result<PostProcessResult> {
        // HTML/CSS 语法检查、格式化
        Ok(PostProcessResult {
            processed_files: context.files.to_vec(),
            warnings: vec![],
        })
    }

    fn validate(&self, files: &[PathBuf]) -> Vec<ValidationIssue> {
        // 检查 HTML 语法、CSS 有效性、图片资源存在性
        vec![]
    }

    fn export(&self, snapshot: &Snapshot, target: &ExportTarget) -> Result<ExportResult> {
        // 复制文件到目标目录，不需要特殊转换
        Ok(ExportResult { files: snapshot.files.clone() })
    }

    fn generate_coding_draft(&self, snapshot: &Snapshot) -> String {
        format!(
            "实现原型 v{} 的交互功能\n\
             设计稿：{}\n\
             \n\
             下一步：在 src/components/ 中实现真实组件",
            snapshot.id,
            snapshot.entry.display()
        )
    }

    fn handle_preview_message(&self, msg: PreviewMessage) -> Option<DesignAction> {
        match msg {
            PreviewMessage::ElementClicked { tag, text, .. } => {
                Some(DesignAction::AppendToDraft(
                    format!("修改这个 {} 元素：{}", tag, text)
                ))
            }
            _ => None,
        }
    }
}
```

### 5.3 游戏素材实现示例

```rust
// src/app/design_mode/project_types/game_assets.rs

pub(crate) struct GameAssetsHandler {
    pub sprites: bool,
    pub sfx: bool,
    pub maps: bool,
}

impl ProjectTypeHandler for GameAssetsHandler {
    fn preview_config(&self) -> PreviewConfig {
        PreviewConfig {
            html_path: if self.sprites {
                "design/previews/sprite_viewer.html"
            } else if self.sfx {
                "design/previews/sfx_viewer.html"
            } else {
                "design/previews/tilemap_viewer.html"
            },
            auto_reload: true,
            viewports: vec![Viewport::Custom(800, 600)],
        }
    }

    fn supported_extensions(&self) -> Vec<&'static str> {
        let mut exts = vec![];
        if self.sprites { exts.extend(&["png", "aseprite", "json"]); }
        if self.sfx { exts.extend(&["wav", "ogg", "mp3"]); }
        if self.maps { exts.extend(&["tmj", "tsx", "ldtk"]); }
        exts
    }

    fn post_process(&self, context: &PostProcessContext) -> Result<PostProcessResult> {
        let mut processed = vec![];
        let mut warnings = vec![];

        for file in context.files {
            match file.extension().and_then(|e| e.to_str()) {
                Some("png") if self.sprites => {
                    // 去背景、网格对齐、调色板量化
                    let processed_file = post_process_sprite(file, context.style_pack)?;
                    processed.push(processed_file);
                }
                Some("wav") if self.sfx => {
                    // 响度归一化、循环接缝检测
                    let processed_file = post_process_audio(file)?;
                    processed.push(processed_file);
                }
                _ => processed.push(file.clone()),
            }
        }

        Ok(PostProcessResult { processed_files: processed, warnings })
    }

    fn validate(&self, files: &[PathBuf]) -> Vec<ValidationIssue> {
        let mut issues = vec![];

        if self.sprites {
            issues.extend(validate_sprites(files));
        }
        if self.sfx {
            issues.extend(validate_audio(files));
        }
        if self.maps {
            issues.extend(validate_tilemaps(files));
        }

        issues
    }

    fn export(&self, snapshot: &Snapshot, target: &ExportTarget) -> Result<ExportResult> {
        match target.engine {
            Engine::Godot4 => export_godot4(snapshot, self),
            Engine::Unity => export_unity(snapshot, self),
            Engine::Generic => Ok(ExportResult { files: snapshot.files.clone() }),
        }
    }

    fn generate_coding_draft(&self, snapshot: &Snapshot) -> String {
        // 生成 Godot preload() 语句或 Unity 资源引用
        let mut draft = format!("实现游戏素材 v{}\n\n", snapshot.id);

        if self.sprites {
            draft.push_str("精灵资源：\n");
            for file in &snapshot.files {
                if file.extension() == Some("tres") {
                    draft.push_str(&format!(
                        "  var sprite = preload(\"res://{}\")\n",
                        file.display()
                    ));
                }
            }
        }

        draft
    }

    fn handle_preview_message(&self, msg: PreviewMessage) -> Option<DesignAction> {
        match msg {
            PreviewMessage::FrameClicked { index } => {
                Some(DesignAction::AppendToDraft(
                    format!("修改第 {} 帧", index)
                ))
            }
            PreviewMessage::TileClicked { x, y } => {
                Some(DesignAction::AppendToDraft(
                    format!("修改坐标 ({}, {}) 的瓦片", x, y)
                ))
            }
            _ => None,
        }
    }
}
```

---

## 六、潜在的其他设计类型

### 6.1 可能的扩展方向

| 类型 | 预览器 | 产物 | 交接到 Coding | 社区需求 |
|---|---|---|---|---|
| **移动应用原型** | 手机壳 + WebView，支持手势 | HTML/CSS + React Native 组件映射 | 生成 RN 组件骨架 | 中等 |
| **数据可视化** | D3.js / ECharts / Observable 预览 | JSON 数据 + 图表配置 | 生成图表组件代码 | 中等 |
| **API 文档** | Swagger UI / Redoc 预览 | OpenAPI spec + 示例请求 | 生成 API 客户端代码 | 低 |
| **数据库 Schema** | ER 图渲染器 | SQL DDL / Prisma schema | 生成迁移脚本和 ORM 模型 | 中等 |
| **3D 场景** | Three.js / Babylon.js 预览 | GLTF / FBX + 场景配置 | 生成场景加载代码 | 低（早期） |
| **流程图/架构图** | Mermaid / D2 / Excalidraw | 图表配置 JSON | 生成文档或配置文件 | 低 |
| **邮件模板** | 邮件客户端模拟器 | MJML / HTML email | 生成邮件发送代码 | 低 |

### 6.2 判断标准：是否适合加入 Design 模式

**核心问题**：这个类型是否符合 Design 模式的定位？

```
Design 模式的定位：
  "对话驱动的创作 → 多方案对比 → 确认版本 → 交接到 Coding 实现"
```

**判断清单**：
- ✓ 是否需要多个候选方案对比？
- ✓ 是否有明确的"设计完成"时刻（确认版本）？
- ✓ 是否需要交接到 Coding（有实现阶段）？
- ✓ 是否需要可视化预览（不只是文本）？
- ✓ 是否有版本追溯需求（回看历史设计）？

**示例判断**：

| 类型 | 多方案对比 | 确认版本 | 交接 Coding | 可视化预览 | 是否适合 |
|---|---|---|---|---|---|
| 界面原型 | ✓ | ✓ | ✓ | ✓ | ✓ |
| 游戏素材 | ✓ | ✓ | ✓ | ✓ | ✓ |
| 移动应用原型 | ✓ | ✓ | ✓ | ✓ | ✓ |
| 数据可视化 | ✓ | ✓ | ✓ | ✓ | ✓ |
| API 文档 | ✓ | ✓ | ✓（生成客户端） | ✓ | ✓ |
| 数据库 Schema | ✓ | ✓ | ✓（迁移脚本） | ✓（ER 图） | ✓ |
| 3D 场景 | ✓ | ✓ | ✓ | ✓ | ✓（但技术难度高） |
| 流程图 | ✓ | △ | △ | ✓ | △（更适合做文档工具） |
| 邮件模板 | ✓ | ✓ | △ | ✓ | △（场景较窄） |

**不适合的例子**：
- **纯代码生成**（没有可视化预览）→ 应该在 Coding 模式直接生成
- **一次性任务**（没有版本追溯需求）→ 不需要 Design 的版本管理
- **实时协作文档**（没有"确认版本"的概念）→ 不符合 Design 的流程

---

## 七、推荐实施路径

### 阶段 0：当前（已有界面原型）

```rust
// src/design.rs
pub struct DesignProject {
    // ... 现有字段
    // 隐含：所有项目都是界面原型
}
```

**状态**：
- 只有一种类型（界面原型），没有类型字段
- 预览器、导出逻辑硬编码在 `design_mode/` 里

### 阶段 1：内部抽象（游戏素材 P0–P1）

```rust
// src/design.rs
pub struct DesignProject {
    // ... 现有字段

    #[serde(default)]
    pub project_type: ProjectType,  // 新增
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ProjectType {
    #[serde(rename = "web-prototype")]
    WebPrototype,

    #[serde(rename = "game-assets")]
    GameAssets {
        sprites: bool,
        sfx: bool,
        maps: bool,
    },
}

impl Default for ProjectType {
    fn default() -> Self {
        Self::WebPrototype  // 旧项目默认为界面原型
    }
}

// src/app/design_mode/project_types/mod.rs
pub(crate) trait ProjectTypeHandler { ... }

impl ProjectType {
    pub(crate) fn handler(&self) -> Box<dyn ProjectTypeHandler> {
        match self {
            Self::WebPrototype => Box::new(web_prototype::Handler),
            Self::GameAssets { sprites, sfx, maps } => {
                Box::new(game_assets::Handler {
                    sprites: *sprites,
                    sfx: *sfx,
                    maps: *maps
                })
            }
        }
    }
}
```

**要点**：
- `ProjectType` 仍然是 `enum`
- 但内部通过 `trait ProjectTypeHandler` 解耦
- 核心代码通过 `project.project_type.handler()` 调用，不直接 `match`

**验收标准**：
- 界面原型和游戏素材的代码分别在独立模块
- 新增类型时，核心 `design_mode.rs` 不需要改动（只改 `project_types/mod.rs`）

### 阶段 2：内部注册表（如果有第 3、4 种类型）

```rust
// src/app/design_mode/project_types/mod.rs
pub(crate) struct ProjectTypeRegistry {
    types: HashMap<String, fn() -> Box<dyn ProjectTypeHandler>>,
}

impl ProjectTypeRegistry {
    pub(crate) fn new() -> Self {
        let mut registry = Self { types: HashMap::new() };

        registry.register("web-prototype", || Box::new(web_prototype::Handler));
        registry.register("game-assets", || Box::new(game_assets::Handler::default()));
        // 未来新增：
        // registry.register("mobile-prototype", || Box::new(mobile_prototype::Handler));

        registry
    }

    pub(crate) fn get(&self, type_id: &str) -> Option<Box<dyn ProjectTypeHandler>> {
        self.types.get(type_id).map(|f| f())
    }
}

// src/design.rs
pub struct DesignProject {
    #[serde(default = "default_project_type")]
    pub project_type: String,  // "web-prototype" | "game-assets" | ...
}

fn default_project_type() -> String {
    "web-prototype".to_string()
}
```

**要点**：
- `ProjectType` 从 `enum` 改为 `String`
- 类型通过注册表加载，不再硬编码在 `enum` 里
- 仍然是内部 API，不对外暴露

**触发条件**：
- 有 ≥3 种内置类型
- 或者预期短期内会有更多类型

### 阶段 3：插件扩展点（长期，视社区需求）

```rust
// 暴露给插件的公开 API
pub trait DesignProjectTypeContribution: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn icon(&self) -> Icon;

    // ... 与 ProjectTypeHandler 相似，但是稳定的公开 API
}

// 插件注册
impl ContributionSet {
    pub fn register_design_project_type(
        &mut self,
        contribution: Box<dyn DesignProjectTypeContribution>,
    ) -> Result<()> {
        // 验证 ID、名称、权限
        // 注册到全局注册表
        Ok(())
    }
}
```

**触发条件**：
- 有 ≥5 种类型，且仍在快速增长
- 社区强烈要求支持某种类型（比如 Figma 风格的移动原型）
- 团队资源有限，希望社区贡献实验性类型

**验收标准**：
- 插件可以贡献新的 Design 项目类型
- 类型在新建项目时出现在选择列表
- 类型的预览器、导出、校验逻辑由插件提供
- 核心流程（版本管理、交接）仍由核心控制

---

## 八、关键设计决策

### 决策 1：Design 模式应该支持扩展吗？

**推荐**：**是，但分阶段，不一开始就做插件扩展。**

**理由**：
- 游戏素材调研已经证明了扩展的价值
- 其他类型（移动原型、数据可视化、数据库 Schema）也有潜在需求
- 但当前只有 1–2 种类型，做插件扩展点是过度设计
- 先通过内部抽象验证架构，再决定是否开放给插件

**实施**：
- **当前 → P1**：阶段 1（内部 trait 解耦）
- **P1 之后，如果有 ≥3 种类型**：阶段 2（内部注册表）
- **长期，如果社区有贡献需求**：阶段 3（插件扩展点）

### 决策 2：项目类型是核心还是插件？

**推荐**：**内置类型是核心，第三方类型是插件（阶段 3）。**

**理由**：
- 内置类型（界面原型、游戏素材）是产品的核心价值，应该深度优化
- 第三方类型是实验性的，可以通过插件贡献
- 两者通过相同的 `trait` 接入，但内置类型可以访问更深层的 API

**边界**：
```rust
// 核心内置类型可以访问：
impl ProjectTypeHandler for WebPrototypeHandler {
    fn deep_integration(&self, app: &mut ConduitApp, cx: &mut Context) {
        // 内置类型可以深度访问应用状态
    }
}

// 插件类型只能访问：
impl DesignProjectTypeContribution for ThirdPartyHandler {
    fn handle_message(&self, msg: &str) -> Option<Action> {
        // 插件类型通过受限的消息 API
    }
}
```

### 决策 3：预览器应该如何扩展？

**推荐**：**预览器是内置 HTML 页面，通过消息协议与 Rust 通信。**

**理由**：
- 所有类型都复用 WebView2 生命周期（已有投入）
- 预览器是 HTML，易于定制和迭代
- 通过标准的 `postMessage` 协议，Rust 和 HTML 解耦

**扩展方式**：
```
新增类型时：
  1. 编写预览器 HTML（src/app/design_mode/previews/xxx_viewer.html）
  2. 实现 ProjectTypeHandler::handle_preview_message()
  3. 注册类型
```

**插件扩展时**：
- 插件提供预览器 HTML（打包在插件目录）
- 核心验证 HTML 安全性（禁止外部脚本、限制网络请求）
- 加载到隔离的 WebView2 环境

### 决策 4：风格包是否跨类型共享？

**推荐**：**是，但分层。**

**设计**：
```rust
pub struct StylePack {
    pub id: String,
    pub name: String,

    // 通用属性（跨类型）
    pub palette: Option<Palette>,
    pub fonts: Vec<Font>,

    // 类型专用属性（可选）
    pub visual: Option<VisualStyle>,   // 游戏素材、界面原型
    pub audio: Option<AudioStyle>,     // 游戏素材、音频项目
    pub layout: Option<LayoutStyle>,   // 界面原型、移动原型
}
```

**理由**：
- 调色板、字体是跨类型的（界面原型和游戏素材可以共享）
- 像素尺寸、音效波形家族是类型专用的
- 通过可选字段分层，避免强制所有类型实现所有属性

---

## 九、总结与行动建议

### 核心洞察

**游戏素材调研引出的不只是"加一种类型"，而是"Design 模式应该是固定功能还是可扩展框架"的架构问题。**

### 推荐方向

**渐进式扩展性**：
1. **不要一开始就做通用框架**（避免过度设计）
2. **但要为未来的扩展留出空间**（通过内部抽象）
3. **在有明确需求时再开放插件扩展**（数据驱动决策）

### 具体行动

| 阶段 | 时间 | 范围 | 触发条件 |
|---|---|---|---|
| **阶段 1**（推荐立即开始） | P0–P1 | 内部 trait 解耦，游戏素材作为第二种内置类型 | 当前 |
| **阶段 2**（视需求） | P2 或后续 | 内部注册表，支持 3+ 种内置类型 | 有第 3 种类型需求 |
| **阶段 3**（长期） | 未来 | 插件扩展点，社区可贡献新类型 | 社区强烈需求 + 有 ≥5 种类型 |

### 对游戏素材项目的影响

**好消息**：
- 游戏素材不需要等到"扩展性架构"完成才能做
- 阶段 1 的内部抽象足够支持游戏素材
- 实施计划不变（P0 验证需求 → P1 专业工作流）

**额外收益**：
- 游戏素材的实施会验证 `ProjectTypeHandler` 抽象是否合理
- 为未来的其他类型（移动原型、数据可视化）铺路
- 如果抽象设计得好，未来加新类型会很快

### 需要回答的问题

1. **是否认可"渐进式扩展性"的方向？**
   - 阶段 1：内部抽象（当前）
   - 阶段 2：内部注册表（有 ≥3 种类型时）
   - 阶段 3：插件扩展（长期）

2. **游戏素材是否按阶段 1 实施？**
   - 作为第二种内置类型
   - 通过 `ProjectTypeHandler` trait 接入
   - 不暴露插件扩展点

3. **未来 1–2 年内是否会有第 3、4 种类型？**
   - 如果是 → 建议在游戏素材 P1 完成后就进入阶段 2
   - 如果否 → 保持阶段 1，不着急做注册表

4. **是否期望社区贡献设计类型？**
   - 如果是 → 长期目标是阶段 3
   - 如果否 → 保持内部扩展即可

---

**文档状态**：阶段 1C 素材类别配置已接入，完整扩展设计部分实现\
**下一步**：验收实际 CLI 生成的素材画廊，再按需求推进专用预览、后处理和安全导出
