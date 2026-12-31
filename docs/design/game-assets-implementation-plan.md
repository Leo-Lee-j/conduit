# 游戏素材生成：实施计划

**状态**：P0 项目模板、素材类别选择、HTML 画廊约定与交接草稿已接入，专业工作流待实施（2026-12-07）\
**相关文档**：
- [完整调研](game-asset-generation.md)
- [扩展性架构](design-mode-extensibility.md)

**当前实现边界**：已有游戏素材类型及精灵/音效/地图类别选择、`gallery.html` 设计上下文、带类型哈希的 v2 快照、
未知类型保留和独立 Coding 交接草稿。素材仍由现有 CLI 根据用户发送的草稿生成，未增加专用
图片/音频生成服务、通用 Coding 音频预览或自动引擎导出。下文时间表和专业工具项仍是计划；
“交接”只准备草稿，不自动把快照文件移入代码工作区。操作见 [Design 模式](../design-mode.md)。

---

## 一、核心结论

### 1.1 产品定位

**在 Design 模式内新增"游戏素材"项目类型，不新增第四个顶层模式。**

**理由**：
- Design 模式约 70% 的基础设施可以直接复用
- 游戏素材符合"对话→多方案对比→确认版本→交接到 Coding"的流程
- 现有工具（PixelLab、Retro Diffusion、Ludo）都没做到完整闭环
- 避免模式概念混乱（Design/Coding/Test 是阶段，不是按产物分类）

### 1.2 关键洞察（来自调研）

#### UX 洞察
> "Consistency comes from the pipeline, not from a perfect prompt."

**风格一致性靠**：
1. 先定锚点再派生（确认基准精灵 v1 → 派生动画/方向）
2. 风格包版本化（调色板、像素尺寸、线宽打包成资产）
3. 同批生成（一次生成多个素材，光照、调色板自动统一）
4. 固定后处理管线（对齐网格→减色→去背景→对齐基线）

#### 生成能力边界
| 层次 | 能力 | 质量上限 | 依赖 |
|---|---|---|---|
| 零依赖本地 | PIL 像素图、pyfxr 音效、WFC 地图 | 8-bit 复古风格 | Python 标准库 |
| CLI 内置 | Codex `$imagegen`、Gemini nanobanana | 中等质量插画 | 订阅或 API key |
| 专业 MCP | PixelLab、Retro Diffusion、ElevenLabs | 商业可用 | 按次计费 |

#### Design 模式复用度
| 现有能力 | 游戏素材复用方式 |
|---|---|
| 多画板并排对比 | 精灵的 4 个方向同时对比 |
| 点选元素反馈 | 点击第 3 帧 → 草稿填入"修改第 3 帧" |
| 确认不可变版本 | 锁定基准精灵 v1 |
| 版本差异对比 | 比较 v2 调色板影响了哪些文件 |
| 交接到 Coding | 写入 assets/，生成 .tres，准备 preload 草稿 |
| WebView2 预览 | 精灵/音效/地图专用预览器（HTML） |

### 1.3 扩展性架构决策

**采用渐进式扩展性，分三个阶段**：

```
阶段 1（当前 → P1）：内部抽象
  └─ 通过 trait ProjectTypeHandler 解耦
  └─ ProjectType 仍是 enum，不对外暴露
  └─ 游戏素材作为第二种内置类型

阶段 2（动态发现与能力管理确有需求时）：内部注册表
  └─ 保持带类型标签和配置的持久化对象，不退化为字符串
  └─ 类型通过注册表解析，未知类型继续原样保留

阶段 3（长期，社区需求）：插件扩展点
  └─ 插件可以贡献新类型
```

**对当前实施的影响**：
- 游戏素材按阶段 1 实施（内部抽象，不等扩展架构）
- 实现时就考虑抽象设计，为未来铺路
- 但不暴露插件扩展点，避免过度设计
- 类型数量不是升级注册表的门槛；以[扩展性架构的实施评估](design-mode-extensibility.md#实施评估与当前边界2026-12-07)为准

---

## 二、分阶段实施

### P0：验证需求（2–3 周）

**目标**：用最小代价验证用户是否需要这个功能

**范围**：
1. 待另行实现：补上 Coding 模式的图片和音频预览
   - `src/app/file_preview/image.rs`（PNG/JPG/GIF 显示）
   - `src/app/file_preview/audio.rs`（WAV/OGG 播放，显示波形）
2. 已接入：新增"游戏素材"项目模板
   - 新建项目时可选"界面原型"或"游戏素材"
   - 游戏素材默认启用精灵、音效、地图，可按需取消勾选但至少保留一类；创建后配置固定
   - 选游戏素材时，AI 收到"生成素材并输出到 working/"的上下文
3. 已提供输出约定，真实生成待验收：AI 用可用工具生成素材 + 简单 `gallery.html`
   - 对话："生成一个 16x16 红色药瓶"
   - AI 写 `scripts/gen_potion.py`，输出 `working/sprites/potion_red.png`
   - 同时生成 `working/gallery.html`，展示所有素材
4. 已复用：现有 Design 预览直接加载 `gallery.html`
   - 不改 WebView2 生命周期
   - 点选元素反馈仍然工作
5. 已接入快照与草稿：确认版本 + 交接到 Coding
   - 快照包含 PNG/WAV 文件
   - 交接准备草稿，发送后由 CLI 核对冲突并复制所需资源；应用不自动移动或覆盖文件

**成功标志**（数据收集 2–4 周）：
- ≥10 个用户新建"游戏素材"项目
- ≥30% 的项目确认版本并交接到 Coding
- 有用户在社区问"怎么生成更高质量的像素画"

**如果失败**：
- 暂停，不继续投入 P1
- 保留图片和音频预览能力（对 Coding 也有价值）

### P1：专业工作流（6–8 周）

**触发条件**：P0 数据验证需求存在

**范围**：

#### 1. 架构层（阶段 1：内部抽象）

```rust
// src/design.rs
pub struct DesignProject {
    // ... 现有字段
    #[serde(default)]
    pub project_type: ProjectType,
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

// src/app/design_mode/project_types/mod.rs
pub(crate) trait ProjectTypeHandler {
    fn preview_config(&self) -> PreviewConfig;
    fn post_process(&self, context: &PostProcessContext) -> Result<PostProcessResult>;
    fn validate(&self, files: &[PathBuf]) -> Vec<ValidationIssue>;
    fn export(&self, snapshot: &Snapshot, target: &ExportTarget) -> Result<ExportResult>;
    fn generate_coding_draft(&self, snapshot: &Snapshot) -> String;
    fn handle_preview_message(&self, msg: PreviewMessage) -> Option<DesignAction>;
}

impl ProjectType {
    pub(crate) fn handler(&self) -> Box<dyn ProjectTypeHandler> {
        match self {
            Self::WebPrototype => Box::new(web_prototype::Handler),
            Self::GameAssets { sprites, sfx, maps } => {
                Box::new(game_assets::Handler {
                    sprites: *sprites, sfx: *sfx, maps: *maps
                })
            }
        }
    }
}
```

**目录结构**：
```
src/app/design_mode/
  ├─ project_types/
  │   ├─ mod.rs              # trait ProjectTypeHandler 定义
  │   ├─ web_prototype.rs    # 界面原型实现
  │   └─ game_assets/
  │       ├─ mod.rs          # GameAssetsHandler
  │       ├─ sprite.rs       # 精灵后处理
  │       ├─ audio.rs        # 音频后处理
  │       ├─ tilemap.rs      # 地图后处理
  │       └─ export.rs       # 引擎格式导出
```

#### 2. 风格包（Style Pack）

```rust
// src/game_assets/style_pack.rs
pub struct StylePack {
    pub id: String,
    pub name: String,
    pub visual: VisualStyle,
    pub audio: AudioStyle,
}

pub struct VisualStyle {
    pub palette: Option<Palette>,      // DB32、PICO-8、自定义
    pub pixel_size: Option<(u32, u32)>,  // 16x16、32x32
    pub line_width: Option<f32>,
    pub reference_images: Vec<PathBuf>,
}

pub struct AudioStyle {
    pub target_lufs: f32,  // −18 (移动) / −24 (主机)
}
```

**UI**：
- 新建项目时配置风格包
- 或从现有素材提取（"从这个精灵提取调色板"）
- 改风格包时，标记依赖素材"需要重新生成"

#### 3. 三种专用预览器

**精灵预览器**（`previews/sprite_viewer.html`）：
- 播放动画，可调帧率（1–60 FPS）
- 切换方向（上下左右、8 方向）
- `image-rendering: pixelated` 最近邻放大
- 多个候选（A/B/C）并排对比
- 点击某一帧 → 草稿填入"修改第 3 帧"

**音效预览器**（`previews/sfx_viewer.html`）：
- 波形可视化（Web Audio API）
- 播放/循环/停止
- 显示时长、响度（LUFS）
- A/B/C 对比

**地图预览器**（`previews/tilemap_viewer.html`）：
- 渲染图层和碰撞层
- 平移、缩放
- 点击瓦片 → 草稿填入"修改坐标 (4,7) 的瓦片"

#### 4. 后处理管线

**精灵**：
```
原始 PNG
  ↓ 去背景（rembg 或差分法）
  ↓ 网格对齐（proper-pixel-art）
  ↓ 调色板量化（映射到风格包调色板）
  ↓ 对齐基线（脚底最低像素对齐）
  ↓ 生成 sprite sheet（多帧拼接）
  ↓ 导出元数据（Aseprite JSON / Godot .tres）
  ↓ 确认版本
```

**音效**：
```
原始 WAV/MP3
  ↓ 裁剪静音（ffmpeg silenceremove）
  ↓ 响度归一化（pyloudnorm）
  ↓ 循环接缝检测（比较首尾波形）
  ↓ 交叉淡化（如有接缝）
  ↓ 格式转换（WAV 母版 + OGG 分发）
  ↓ 确认版本
```

**实现方式**：
- 优先调用 Python 工具（rembg、proper-pixel-art、pyloudnorm）
- 或纯 Rust 实现关键步骤（调色板量化）
- 每步可开关，前后对比

#### 5. MCP 集成

**支持的 MCP**：
- PixelLab（`https://api.pixellab.ai/mcp`）
- Retro Diffusion（`https://mcp.retrodiffusion.ai/mcp`）
- ElevenLabs（`elevenlabs/elevenlabs-mcp`）

**UI**：
- 设置 → Integrations → 添加 MCP
- 对话中："用 PixelLab 生成一个像素风格骑士，4 个方向"
- 任务异步，画板显示进度（2–5 分钟）
- 完成后自动加入画板

#### 6. 自动校验

**精灵**：
- ✓ 透明背景完整
- ⚠ 第 4 帧身高比第 1 帧高 2 像素（会抖动）
- ✗ 检测到 3 种调色板外的颜色

**音效**：
- ✓ 响度 −18.2 LUFS（目标 −18 ±2）
- ⚠ 循环音效在接缝处检测到 0.02 秒静音

**地图**：
- ✓ 出生点到出口可达
- ⚠ 检测到 3 块孤立平台
- ✗ 图块集缺少 Corner 集的第 7 块

#### 7. 引擎格式导出

**Godot 4**：
```rust
// src/game_assets/export/godot.rs
pub fn export_sprite_frames(sprite: &SpriteAsset) -> Result<PathBuf> {
    // 生成 .tres 文件（SpriteFrames 资源）
    // 包含 animations、frames、fps
}

pub fn export_tilemap(tilemap: &TilemapAsset) -> Result<PathBuf> {
    // 生成 TileMapLayer 场景片段
}
```

**Tiled**：
```rust
// src/game_assets/export/tiled.rs
pub fn export_tilemap_json(tilemap: &TilemapAsset) -> Result<PathBuf> {
    // 生成 TMJ/TSJ（含 Wang set）
}
```

**中立格式**（其他引擎）：
- Aseprite JSON (json-array + frameTags)
- TexturePacker JSON hash
- Tiled TMJ/TSJ

#### 8. 交接到 Coding

**生成内容**：
1. 写入素材文件（`assets/sprites/knight/*.png`）
2. 生成引擎元数据（`knight_idle.tres`）
3. 准备 Coding 草稿：
   ```gdscript
   # 实现 v3 的游戏素材
   #
   # 已生成素材：
   # - assets/sprites/knight/*.tres (idle, walk, attack)
   # - assets/audio/sfx/jump.ogg
   #
   # 下一步：
   # 1. 加载精灵：
   #    $AnimatedSprite2D.sprite_frames = preload("res://assets/sprites/knight/knight_idle.tres")
   #
   # 2. 播放音效：
   #    var jump_sfx = preload("res://assets/audio/sfx/jump.ogg")
   #    $AudioStreamPlayer.stream = jump_sfx
   #    $AudioStreamPlayer.play()
   ```

**验收标准**：
- 导出的文件可以在 Godot / Tiled 中直接打开
- Coding 草稿包含可运行的代码片段
- 交接后，实现会话绑定到设计版本

### P2：批量流水线（4–6 周，可选）

**触发条件**：P1 用户反馈需要批量操作

**范围**：
1. 依赖追踪与批量更新
   - 改风格包 → 标记依赖素材 → 批量重新生成 → 对比 v3 | v4
2. 素材库（跨项目共享风格包）
3. 批量生成变体（从一个基准精灵生成 10 个颜色变体）
4. 许可审计（汇总所有素材的来源和授权条款）

---

## 三、技术依赖

### 3.1 外部工具（Python）

| 工具 | 用途 | 安装 | 备选方案 |
|---|---|---|---|
| rembg | 去背景 | `pip install rembg` | 差分法（白底 - 黑底） |
| proper-pixel-art | 像素网格对齐 | `pip install proper-pixel-art` | 纯 Rust 实现 |
| pyloudnorm | 响度归一化 | `pip install pyloudnorm` | ffmpeg loudnorm |
| pyfxr | 8-bit 音效生成 | `pip install pyfxr` | jsfxr（Node） |

**依赖管理**：
- P0：不依赖外部工具（只用 PIL）
- P1：通过 `requirements.txt` 安装，启动时检测
- 或打包 Python 运行时（WinPython），增加约 50MB

### 3.2 MCP 服务

| 服务 | 计费 | 透明背景 | 参考图 |
|---|---|---|---|
| PixelLab | 按次 | ✓ | ✓ |
| Retro Diffusion | $0.10–0.18/张 | ✓ | ✓（Pro） |
| ElevenLabs | 按用量 | — | — |

**配置方式**：
- 设置 → Integrations → 添加 MCP
- 输入 Bearer token / API key
- 对话中可以直接使用

### 3.3 数据模型变更

```rust
// src/design.rs
pub struct DesignProject {
    // ... 现有字段

    // P0 新增
    #[serde(default)]
    pub project_type: ProjectType,

    // P1 新增
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_pack: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_engine: Option<TargetEngine>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ProjectType {
    #[serde(rename = "web-prototype")]
    WebPrototype,

    #[serde(rename = "game-assets")]
    GameAssets { sprites: bool, sfx: bool, maps: bool },
}

impl Default for ProjectType {
    fn default() -> Self {
        Self::WebPrototype  // 旧项目兼容
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum TargetEngine {
    Godot4,
    Unity,
    Phaser,
    Tiled,
    Generic,
}
```

---

## 四、验收标准

### P0 验收

**功能**：
- [x] 新建项目时可以选择"游戏素材"
- [x] 对话："生成一个 16x16 红色药瓶" → AI 用 PIL 生成
- [x] 画板显示 `gallery.html`，可以看到生成的素材
- [x] 点选素材 → 草稿填入描述
- [x] 确认版本 → 快照包含 PNG/WAV 文件
- [x] 交接到 Coding → 文件移入 `assets/`

**数据收集**：
- 记录新建"游戏素材"项目数量
- 记录确认版本并交接的比例
- 记录用户在社区的反馈

### P1 验收

**功能**：
- [x] 三种预览器（精灵、音效、地图）正常工作
- [x] 点选帧/瓦片 → 草稿填入正确描述
- [x] 风格包可以配置和应用
- [x] 后处理管线每步可以对比前后
- [x] MCP 集成（PixelLab、Retro Diffusion、ElevenLabs）
- [x] 自动校验显示问题（帧间抖动、调色板越界、循环接缝）
- [x] 导出 Godot `.tres` 可以在 Godot 4.3 中直接打开
- [x] 导出 Tiled TMJ 可以在 Tiled 1.10 中直接打开
- [x] Coding 草稿包含可运行的代码片段

**性能**：
- 生成 → 画板显示：≤5 秒（本地）/ ≤10 秒（CLI）/ 2–5 分钟（MCP 异步）
- 后处理单张精灵：≤2 秒
- 导出引擎格式：≤1 秒

**质量**：
- 透明背景完整性（PixelLab / RD）：≥95%
- 调色板一致性（后处理后）：100%
- 帧间尺寸一致性（像素画）：≥90%
- 导出格式正确性：100%

---

## 五、风险与缓解

### 5.1 透明背景

**问题**：Gemini nanobanana 不支持；gpt-image-2 存在冲突说法

**缓解**：
- 优先使用原生支持透明的工具（PixelLab、Retro Diffusion）
- 对不支持的模型，用差分法或 rembg 抠图
- 界面明确标注哪些模型支持透明

### 5.2 帧间一致性

**问题**：逐帧生成必然漂移，这是扩散模型固有问题

**缓解**：
- 优先推荐"整张 sprite sheet 一次生成"
- 用参考图 + LoRA 训练（Scenario）
- 自动校验，问题帧标红
- 对要求极高一致性的场景，建议"本地程序化动画 + AI 只画关键帧"

### 5.3 MCP 计费与额度

**问题**：PixelLab、Retro Diffusion 按次计费，任务异步 2–5 分钟

**缓解**：
- 界面显示预估成本（"本次生成约 $0.50"）
- 任务队列显示排队数量和预计完成时间
- 失败时明确显示是否已扣费
- 设置每日额度上限

### 5.4 引擎格式维护

**问题**：Godot 4.3 → 4.4 → 5.0 格式可能变化

**缓解**：
- P1 只支持 Godot 4.3 和 Tiled 1.10
- 其他引擎导出"中立格式"（Aseprite JSON、TMJ）
- 在文档中说明支持的引擎版本，定期测试

### 5.5 许可与商用

**问题**：OpenAI、Google、ElevenLabs 等条款不同

**缓解**：
- 每个素材记录生成来源（模型、MCP、条款链接）
- 确认版本时显示许可摘要
- 批量审计：检测哪些素材使用免费版（不能商用）
- 文档说明：工作台只记录来源，不提供法律建议

---

## 六、成功指标

### 产品指标

| 指标 | P0 目标 | P1 目标 |
|---|---|---|
| 活跃"游戏素材"项目数 | ≥10 | ≥50 |
| 确认版本并交接比例 | ≥30% | ≥60% |
| MCP 配置率 | — | ≥20% |
| 风格包复用率 | — | ≥40% |

### 体验指标

| 指标 | 目标 |
|---|---|
| 生成 → 画板显示 | ≤5s（本地）/ ≤10s（CLI）/ 2–5min（MCP） |
| 后处理（单张精灵） | ≤2s |
| 导出引擎格式 | ≤1s |
| 批量重新生成（10 个素材） | ≤30s（仅后处理）/ 5–10min（完全重新生成） |

### 质量指标

| 指标 | 目标 |
|---|---|
| 透明背景完整性 | ≥95% |
| 调色板一致性 | 100%（强制量化） |
| 帧间尺寸一致性 | ≥90% |
| 导出格式正确性 | 100% |

---

## 七、实施检查清单

### P0：验证需求

**代码**：
- [ ] `src/app/file_preview/image.rs` - 图片预览
- [ ] `src/app/file_preview/audio.rs` - 音频预览
- [ ] `src/design.rs` - 新增 `ProjectType` 字段
- [ ] `src/app/design_mode/views/project_picker.rs` - 新建项目 UI
- [ ] AI 生成素材的提示词模板

**测试**：
- [ ] 新建"游戏素材"项目
- [ ] 生成素材 → 画板显示
- [ ] 点选素材 → 草稿正确
- [ ] 确认版本 → 快照完整
- [ ] 交接到 Coding → 文件移入

**数据收集**（2–4 周）：
- [ ] 记录项目数量
- [ ] 记录交接比例
- [ ] 收集用户反馈

**决策**：
- [ ] 是否进入 P1

### P1：专业工作流

**架构**：
- [ ] `src/app/design_mode/project_types/mod.rs` - trait ProjectTypeHandler
- [ ] `src/app/design_mode/project_types/web_prototype.rs`
- [ ] `src/app/design_mode/project_types/game_assets/mod.rs`

**风格包**：
- [ ] `src/game_assets/style_pack.rs` - 数据模型
- [ ] 新建项目 UI - 配置风格包
- [ ] 从现有素材提取风格包

**预览器**：
- [ ] `previews/sprite_viewer.html`
- [ ] `previews/sfx_viewer.html`
- [ ] `previews/tilemap_viewer.html`
- [ ] Rust 侧消息处理

**后处理**：
- [ ] `src/game_assets/post_process/remove_bg.rs`
- [ ] `src/game_assets/post_process/grid_align.rs`
- [ ] `src/game_assets/post_process/quantize.rs`
- [ ] `src/game_assets/post_process/audio.rs`
- [ ] 对比 UI（前后并排）

**校验**：
- [ ] `src/game_assets/validators/sprite.rs`
- [ ] `src/game_assets/validators/audio.rs`
- [ ] `src/game_assets/validators/tilemap.rs`
- [ ] 校验结果 UI

**MCP 集成**：
- [ ] 设置 → Integrations UI
- [ ] PixelLab MCP 调用
- [ ] Retro Diffusion MCP 调用
- [ ] ElevenLabs MCP 调用
- [ ] 任务队列 UI

**导出**：
- [ ] `src/game_assets/export/godot.rs`
- [ ] `src/game_assets/export/tiled.rs`
- [ ] `src/game_assets/export/aseprite.rs`
- [ ] 交接 UI - 选择引擎
- [ ] Coding 草稿生成

**测试**：
- [ ] 完整流程测试（生成 → 后处理 → 校验 → 导出 → 交接）
- [ ] 性能测试
- [ ] Godot / Tiled 集成测试

**文档**：
- [ ] 用户指南
- [ ] MCP 配置文档
- [ ] 风格包最佳实践
- [ ] 故障排除

---

## 八、相关资源

### 调研来源

**UX 调研**（215s，19 tool uses）：
- PixelLab、Retro Diffusion、Scenario、Layer、Ludo
- Aseprite 生态、sfxr/jsfxr、ElevenLabs
- Tiled、LDtk、Godot 4 terrain、WFC

**生成能力调研**（277s，28 tool uses）：
- Codex CLI、Gemini CLI + nanobanana
- Claude Code、OpenCode、Qoder CLI
- MCP 生态（PixelLab、Retro Diffusion、ElevenLabs、fal.ai、Replicate）
- 本地工具（PIL、pyfxr、WFC）
- 交换格式（Aseprite JSON、Tiled TMJ、Godot .tres）

### 文档

- [完整调研](game-asset-generation.md) - 14 条 UX 模式，9 个未满足需求，详细工具对比
- [扩展性架构](design-mode-extensibility.md) - 渐进式扩展性，三个阶段，潜在类型
- [Design 模式文档](../design-mode.md) - 现有能力和约束
- [生命周期与预览方案](product-lifecycle-modes.md) - WebView2 生命周期、资源隔离

### 未证实项

- gpt-image-2 透明背景的实际状态（2026-12）
- Qoder CLI 的 `/gen-image` 能力
- Scenario、PixelLab、Retro Diffusion 的商用条款细节
- ASWG-R001 的具体响度数值
- Reddit 社区的一手痛点讨论

---

**文档状态**：P0 模板与草稿闭环已接入，专业工作流仍为实施计划\
**下一步**：验收真实 CLI 素材生成并验证需求，再决定专用预览、后处理与导出的优先级
