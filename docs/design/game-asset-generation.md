# 游戏素材生成：Design 模式扩展方案

**状态**：调研与设计发散（2026-12-07）\
**定位**：在 Design 模式内新增"游戏素材"项目类型，复用对话、画布、版本、交接流程

---

## 核心洞察（来自工具调研）

### 1. 风格一致性的真相

> "Consistency comes from the pipeline, not from a perfect prompt." —— Sorceress

现有工具保持风格一致，主要靠：
- **先定锚点再派生**：先确认一张基准精灵（锁定为不可变版本），方向、动画、配色变体都从它派生
- **风格包版本化**：参考集、训练模型、调色板、像素尺寸、线宽打包成"风格资产"，放进仓库
- **同批生成**：同一组素材一次生成在同一张图上，再切开，光照、线宽、调色板自动统一
- **固定后处理管线**：对齐网格、减色到项目调色板、去背景、对齐脚底基线，每步可开关对比

### 2. 现有工具的空白地带

PixelLab、Retro Diffusion、Ludo 都有 MCP，但只管"生成文件"。**没有任何一家做到**：
- 审阅多个候选 → 确认不可变版本 → 写入游戏工程正确位置 → 生成引擎导入元数据（`.tres` / `.meta`）→ 准备代码引用草稿

**这正是 Conduit 工作台最能补上的闭环。**

### 3. 生成能力的三层分级

| 层次 | 能力 | 质量上限 | 依赖 |
|---|---|---|---|
| **零依赖本地** | PIL 像素图、pyfxr 音效、WFC 地图 | 8-bit 复古风格、几何简单素材 | Python 标准库 + 轻量包 |
| **CLI 内置** | Codex `$imagegen`（gpt-image-2）、Gemini nanobanana 扩展 | 中等质量插画，像素画需后处理 | 订阅或 API key |
| **专业 MCP** | PixelLab、Retro Diffusion、Scenario、ElevenLabs | 商业可用像素画、音效；风格训练 | 按次计费 |

---

## 一、产品定位与用户价值

### 1.1 目标用户

- **独立游戏开发者**：一人或小团队，需要快速产出风格统一的精灵、音效、地图
- **原型验证阶段**：需要临时素材快速搭建可玩原型，之后可能替换或精修
- **程序员美术**：能用代码或工具生成素材，但缺少版本管理和与代码仓库的集成

### 1.2 核心价值主张

| 现有方案痛点 | Conduit 工作台的解法 |
|---|---|
| 生成 → 下载 → 手动移入工程 → 自己写引擎元数据 | **生成 → 画板审阅 → 确认版本 → 一键写入正确位置 + 元数据** |
| 多个候选在浏览器标签页对比，关了就找不回 | **画布上并排对比，确认的版本永久可追溯** |
| 改了调色板后，要手动重新生成 20 个精灵 | **风格包作为依赖，批量标记"需要重新生成"** |
| 精灵和音效在不同工具，风格不统一 | **统一的"美术与音频圣经"，跨类型保持风格一致** |
| 生成的素材和代码脱节，要手动写 `preload("res://...")`  | **交接到 Coding 时自动准备引用路径草稿** |
| 像素图有抗锯齿、调色板越界、帧间抖动，肉眼看 | **自动校验 + 量化指标，问题帧标红** |

### 1.3 与 Design 模式现有能力的关系

| Design 现有能力 | 游戏素材复用方式 |
|---|---|
| 多画板并排对比 | 精灵的 4 个方向、音效的 3 个变体同时对比 |
| 点选元素反馈 | 点击第 3 帧、点击坐标 (4,7) 的瓦片，位置自动填进草稿 |
| 确认不可变版本（快照含二进制） | 锁定基准精灵 v1，后续动画、方向都从它派生 |
| 版本差异对比 | 比较 v2 调色板变化影响了哪些文件 |
| 交接到 Coding | 写入 `assets/sprites/`，生成 `.tres`，准备 `preload` 草稿 |
| WebView2 预览生命周期 | 精灵、音效、地图各自用内置 HTML 预览器 |

**结论**：约 70% 的基础设施已经存在，主要新增工作是：专用预览器、风格包、后处理管线、引擎格式导出。

---

## 二、体系化设计

### 2.1 项目类型与风格包

#### 新建项目时选择类型

```
┌─ 新建 Design 项目 ────────────────┐
│ 项目名称：[冒险游戏角色]           │
│                                    │
│ 类型：                             │
│  ○ 界面原型                        │
│  ● 游戏素材                        │
│    └─ 子类型：                     │
│       ☑ 精灵 / 2D 美术             │
│       ☑ 音效                       │
│       ☐ 地图 / Tilemap             │
│                                    │
│ 目标引擎：[Godot 4.3] ▼            │
│                                    │
│ [下一步：配置风格包]               │
└────────────────────────────────────┘
```

#### 风格包（Style Pack）数据模型

```rust
pub struct StylePack {
    pub id: String,              // "retro-platformer-v2"
    pub name: String,            // "复古平台跳跃风格"
    pub visual: VisualStyle,
    pub audio: AudioStyle,
    pub created_at: u64,
    pub base_assets: Vec<PathBuf>, // 参考图、基准精灵
}

pub struct VisualStyle {
    pub palette: Option<Palette>,   // 调色板：DB32、PICO-8、自定义
    pub pixel_size: Option<(u32, u32)>, // 16x16、32x32
    pub line_width: Option<f32>,
    pub shading_style: String,      // "平涂" / "dithering" / "渐变"
    pub reference_images: Vec<PathBuf>,
    pub lora_model: Option<PathBuf>, // Scenario 训练的 LoRA
}

pub struct AudioStyle {
    pub waveform_family: String,    // "8-bit" / "FM" / "orchestral"
    pub target_lufs: f32,           // −18.0（移动）/ −24.0（主机）
    pub reverb_preset: Option<String>,
}

pub struct Palette {
    pub name: String,
    pub colors: Vec<[u8; 3]>,  // RGB 值
}
```

#### 风格包的生命周期

1. **创建**：新建项目时配置，或从已有素材反向提取（"从现有精灵提取调色板"）
2. **应用**：生成新素材时自动引用当前风格包；后处理强制对齐
3. **修订**：改调色板生成 `style-pack-v2`；依赖它的素材标记"基于旧风格"
4. **传播**：批量重新生成 → 对比新旧 → 选择性确认
5. **复用**：同一工作区的其他游戏项目可以引用同一风格包

---

### 2.2 三类素材的专用预览器

所有预览器都是应用内置的 HTML 页面，通过 WebView2 加载，复用现有预览生命周期。

#### 2.2.1 精灵预览器（Sprite Viewer）

**功能**：
- 播放动画，可调帧率（1–60 FPS）
- 切换方向（上下左右、8 方向）
- 像素图用最近邻放大（`image-rendering: pixelated`）
- 检查透明背景、锚点位置
- 多个候选（A/B/C）并排对比
- 叠加网格、显示帧索引

**点选反馈**：
- 点击某一帧 → 草稿自动填入 `"修改第 3 帧的剑光效果"`
- 点击某个像素 → `"把坐标 (12, 8) 的这个像素改成红色"`

**校验指标**（实时显示）：
- ✓ 透明背景完整
- ⚠ 第 4 帧身高比第 1 帧高 2 像素（会抖动）
- ✗ 检测到 3 种调色板外的颜色
- ⚠ 帧 2→3 的脚底锚点偏移 1px

**导出**：
- Aseprite JSON (json-array + frameTags)
- Godot SpriteFrames `.tres`
- Unity sprite sheet + `.meta` 切片
- TexturePacker JSON hash

#### 2.2.2 音效预览器（SFX Viewer）

**功能**：
- 波形可视化（用 Web Audio API 或预生成 PNG）
- 播放 / 循环 / 停止
- 显示时长、采样率、响度（LUFS / peak dBFS）
- A/B/C 方案并排对比
- 淡入淡出效果预览

**点选反馈**：
- 点击波形 0.3–0.5 秒区间 → `"把中间这段爆炸声延长一倍"`

**校验指标**：
- ✓ 响度 −18.2 LUFS（目标 −18 ±2）
- ⚠ 循环音效在接缝处检测到 0.02 秒静音
- ✓ 采样率 44.1kHz，格式 WAV PCM 16-bit

**导出**：
- WAV（工作母版）
- OGG Vorbis（游戏分发）
- 循环点元数据（Godot AudioStreamOggVorbis 的 `loop_offset`）

#### 2.2.3 地图预览器（Tilemap Viewer）

**功能**：
- 渲染图层和碰撞层
- 平移、缩放（鼠标滚轮）
- 切换图层可见性
- 高亮不可达区域、孤立平台
- 显示刷怪点、出口

**点选反馈**：
- 点击坐标 (4, 7) 的瓦片 → `"把这块地面换成草地"`
- 框选一片区域 → `"在这个区域增加装饰物"`

**校验指标**：
- ✓ 出生点到出口可达
- ⚠ 检测到 3 块孤立平台
- ✗ 图块集缺少 Corner 集的第 7 块（右下凸角）

**导出**：
- Tiled TMJ/TSJ（含 Wang set）
- LDtk `.ldtk`（IntGrid + 自动规则）
- Godot TileMapLayer 场景片段
- 纯数据 JSON（给程序化关卡用）

---

### 2.3 生成能力的分层策略

#### 默认路线：零依赖本地生成（开箱即用）

**对话示例**：
```
用户：生成一个 16x16 的红色药瓶精灵

AI：我会用 PIL 绘制一个像素风格的药瓶。
[写入 scripts/gen_potion.py]
[执行] python scripts/gen_potion.py
[输出] working/sprites/potion_red.png

[画板自动显示，用户看到一个几何风格的红瓶子]
```

**适用场景**：
- 简单图标、UI 元素
- 几何风格素材（方块、圆形、箭头）
- 8-bit 复古音效
- 程序化地图（噪声 + WFC）

**技术栈**：
- 图像：Pillow、SVG → PNG
- 音效：pyfxr、jsfxr（Node 脚本）
- 地图：自己实现 simple-tiled WFC 或调用 Python WFC 库

**质量上限**：复古 8-bit 风格；有机形状和角色通常很粗糙

#### 增强路线：CLI 内置能力

**Codex CLI `$imagegen`**：
- 检测到用户有 ChatGPT 订阅时，界面提示"可使用 Codex 内置图像生成"
- 对话中可以直接 `生成一个森林背景`
- 产物默认在 `~/.codex/generated_images/`，自动移入当前项目 `working/`

**Gemini CLI + nanobanana**：
- 检测到 `NANOBANANA_API_KEY` 时启用
- 支持 `/pattern --type=seamless` 生成无缝图块
- **问题**：不支持透明背景，需要后处理抠图

**使用体验**：
```
用户：生成一个卡通风格的骑士角色，要透明背景

AI：我会用 Codex 的 gpt-image-2 生成。
[调用 $imagegen --prompt "cartoon knight character,
  standing pose, transparent background" --model gpt-image-2]
[输出] working/sprites/knight_01.png

[后处理] 检测透明背景完整性...
✓ 透明背景完整
⚠ 检测到 2 个调色板外的颜色（自动量化？）

[画板显示，用户可以点选 "把盔甲改成蓝色"]
```

#### 专业路线：游戏素材专用 MCP

**PixelLab MCP**（`https://api.pixellab.ai/mcp`）：
- 界面提示"PixelLab 可生成商业级像素画，需配置 API token"
- 配置后，对话中可以直接使用
- 支持参考图、4/8 方向角色、动画、Wang tileset（16/25 块）
- 任务异步，2–5 分钟，画板显示进度

**Retro Diffusion MCP**（`https://mcp.retrodiffusion.ai/mcp`）：
- 90+ 种像素风格，直接在真实 1× 网格生成
- 支持 `input_palette`（上传项目调色板）
- 支持无缝平铺 `tile_x/tile_y`

**Scenario**：
- 训练自定义 LoRA 锁定角色和风格
- 适合批量生成几十上百个素材，前期需要 10–50 张参考图

**ElevenLabs SFX**：
- 文本生成音效，每次 4 个变体
- 支持 `loop` 参数
- **问题**：循环音效只出 MP3，可能有接缝，需要后处理检测和修复

**使用体验**：
```
用户：用 PixelLab 生成一个像素风格的骑士，要 4 个方向

AI：我会调用 PixelLab MCP 生成 4 方向角色。
[调用 pixellab_generate_character]
任务已提交，预计 3 分钟...

[3 分钟后]
✓ 生成完成
[画板显示 4 个方向，用户可以旋转查看]
[点选] 用户点击"向右"这个精灵 → 草稿填入 "把这个方向的剑换成斧头"
```

---

### 2.4 统一的后处理管线

**所有生成路线的产物，都经过同一套后处理**，每步可开关、可对比前后：

```
原始输出
  ↓
1. [去背景] rembg 或差分法（白底 - 黑底）
  ↓
2. [网格对齐] proper-pixel-art 检测网格 + 众数采样
  ↓
3. [调色板量化] 映射到风格包的调色板（PIL quantize / k-means）
  ↓
4. [对齐基线] 检测脚底最低像素，对齐到统一 y 坐标
  ↓
5. [生成 sprite sheet] 多帧/多方向拼成一张图
  ↓
6. [导出元数据] Aseprite JSON / Godot .tres / Unity .meta
  ↓
确认版本（不可变快照）
```

**音效后处理**：
```
原始 MP3/WAV
  ↓
1. [裁剪静音] ffmpeg silenceremove
  ↓
2. [响度归一化] pyloudnorm 到目标 LUFS
  ↓
3. [循环接缝检测] 比较首尾 50ms 波形相似度
  ↓  [如有接缝]
4. [交叉淡化] 10–20ms crossfade
  ↓
5. [格式转换] WAV 母版 + OGG 分发版
  ↓
确认版本
```

**对比界面**：
- 每一步都在画板上显示"处理前 | 处理后"
- 用户可以点击"跳过调色板量化"或"使用更宽松的量化阈值"
- 滑动条调整参数，实时预览

---

### 2.5 交接到 Coding 的完整流程

#### 步骤 1：确认版本（沿用现有逻辑）

用户在作品工具栏点击"确认版本"，捕获：
- 所有素材文件（PNG、WAV、JSON）
- 风格包引用（`style-pack-v2`）
- 后处理配置（"已量化到 DB32 调色板"）
- 任务目标和验收项

生成不可变快照 `design/revisions/v3/`。

#### 步骤 2：选择目标引擎与导出位置

```
┌─ 开始实现：游戏素材 v3 ────────────┐
│                                    │
│ 目标工作区：/path/to/game-project  │
│ 目标引擎：Godot 4.3                │
│                                    │
│ 导出位置：                         │
│  精灵 → assets/sprites/            │
│  音效 → assets/audio/sfx/          │
│  地图 → assets/levels/             │
│                                    │
│ 生成内容：                         │
│  ☑ 写入素材文件                    │
│  ☑ 生成引擎元数据（.tres）         │
│  ☑ 准备 Coding 草稿（代码引用）    │
│                                    │
│ [确认并切换到 Coding]              │
└────────────────────────────────────┘
```

#### 步骤 3：写入文件 + 生成元数据

**精灵（Godot）**：
```
assets/sprites/knight/
  ├─ knight_idle.png          # sprite sheet
  ├─ knight_idle.tres         # SpriteFrames 资源
  │   └─ animations: { "idle": { frames: [...], fps: 8 } }
  ├─ knight_walk.png
  └─ knight_walk.tres
```

**音效（Godot）**：
```
assets/audio/sfx/
  ├─ jump.wav                 # 母版（不入版本控制）
  ├─ jump.ogg                 # 分发版
  └─ jump.ogg.import          # Godot 导入设置
      └─ loop=false, loop_offset=0
```

**地图（Tiled + Godot）**：
```
assets/levels/
  ├─ forest_tileset.png
  ├─ forest_tileset.tsj       # Tiled tileset JSON
  ├─ level_01.tmj             # Tiled map JSON
  └─ level_01_godot.tscn      # Godot 场景（通过插件转换）
```

#### 步骤 4：准备 Coding 草稿

```gdscript
# 实现 v3 的游戏素材
#
# 已生成素材：
# - assets/sprites/knight/*.tres (idle, walk, attack)
# - assets/audio/sfx/jump.ogg
# - assets/levels/level_01.tmj
#
# 下一步：
# 1. 在 Player.gd 中加载骑士精灵：
#    $AnimatedSprite2D.sprite_frames = preload("res://assets/sprites/knight/knight_idle.tres")
#
# 2. 播放跳跃音效：
#    var jump_sfx = preload("res://assets/audio/sfx/jump.ogg")
#    $AudioStreamPlayer.stream = jump_sfx
#    $AudioStreamPlayer.play()
#
# 3. 加载关卡地图：参考 Godot Tiled importer 文档
#
# 请继续实现角色控制器和音效触发逻辑。
```

用户手动发送才启动 CLI 执行。

---

### 2.6 依赖追踪与批量更新

#### 场景：改了调色板后批量传播

```
用户修改了 style-pack-v2 的调色板（把蓝色 #3366CC 改成 #2255BB）

应用检测到 12 个素材依赖这个风格包：
  - knight_idle.png (v3)
  - knight_walk.png (v3)
  - potion_red.png (v2)
  - ... (共 12 个)

界面显示：
┌─ 风格包更新：批量重新生成 ─────────┐
│                                    │
│ 检测到 12 个素材依赖旧风格包。     │
│                                    │
│ ☑ knight_idle.png                 │
│ ☑ knight_walk.png                 │
│ ☐ potion_red.png (保留旧版本)      │
│ ... (用户可以选择性勾选)           │
│                                    │
│ 重新生成方式：                     │
│  ● 仅重新应用后处理（快）          │
│  ○ 完全重新生成（慢，消耗额度）    │
│                                    │
│ [开始批量处理]                     │
└────────────────────────────────────┘
```

**处理后**：
- 每个素材生成 `knight_idle_v4.png`（新版本）
- 画布显示 v3 | v4 对比
- 用户逐个确认或全部确认
- 确认后，v4 成为新的"工作副本"，v3 仍可回溯

---

## 三、易用性设计

### 3.1 渐进式引导

#### 新用户首次使用（零配置路线）

```
1. 新建项目 → 选择"游戏素材 - 精灵"
2. 对话："生成一个 16x16 的红色药瓶"
3. AI 自动用 PIL 生成 → 画板显示
4. 用户点选药瓶 → "把瓶盖改成蓝色"
5. 生成多个候选 → 用户选中一个 → 确认 v1
6. 交接到 Coding → 文件自动写入 assets/
```

**体验要点**：
- 不需要配置任何 API key
- 不需要理解"风格包"概念
- 看到生成结果后，自然引导到"如果要更高质量，可以配置 PixelLab"

#### 进阶用户（MCP 路线）

```
1. 设置 → Integrations → 添加 PixelLab MCP
2. 输入 Bearer token
3. 对话中直接："用 PixelLab 生成一个像素风格骑士，4 个方向"
4. 任务提交 → 画板显示进度 → 3 分钟后完成
5. 画布上并排显示 4 个方向 → 点选"向右"→ 修改细节
6. 确认 v1（锁定为基准精灵）→ 派生动画：
   "基于这个骑士生成 idle、walk、attack 三个动画"
7. 三个动画都在同一画布上对比 → 确认 v2
8. 配置风格包："从当前骑士提取调色板和像素尺寸"
   → 生成 style-pack-v1
9. 生成其他角色："用相同风格生成一个法师"
   → 自动应用 style-pack-v1 → 调色板、像素尺寸统一
```

### 3.2 结构化选项 + 自然语言并用

**不要只依赖纯文本提示词**，提供：
- 动作预设库（idle、walk、run、jump、attack、hurt、die）
- 音效类型按钮（拾取、激光、爆炸、跳跃、UI 点击）
- 视角预设（俯视、侧视、等距、第一人称）

**交互示例**：
```
┌─ 生成精灵动画 ────────────────────┐
│ 基准精灵：knight_idle.png (v1)    │
│                                    │
│ 动作：[▼ 选择预设]                 │
│  ☑ idle (已有)                     │
│  ☑ walk                            │
│  ☑ attack                          │
│  ☐ jump                            │
│  ☐ hurt                            │
│                                    │
│ 或自定义：[施法动作，手举起]       │
│                                    │
│ 帧数：[6] 帧                       │
│ 方向：● 单方向  ○ 4方向  ○ 8方向  │
│                                    │
│ [生成]                             │
└────────────────────────────────────┘
```

用户也可以完全用对话：`"生成 walk 和 attack 动画，各 6 帧"`。

### 3.3 自动校验 + 可理解的错误

**不要只显示"生成失败"**，要具体说明：

```
✗ 生成失败：透明背景不完整
  → 建议：Gemini nanobanana 不支持透明背景，
     切换到 Codex gpt-image-2 或 PixelLab

⚠ 检测到问题：第 4 帧身高 18px，其他帧 16px
  → 影响：播放时会抖动 2 像素
  → 建议：重新生成第 4 帧，或手动裁剪到 16px

⚠ 调色板越界：检测到 3 种调色板外的颜色
  → 建议：启用后处理"量化到 DB32 调色板"
```

**校验规则库**：
- 精灵：帧间尺寸一致性、调色板一致性、透明背景完整性、锚点对齐
- 音效：响度范围、循环接缝、采样率、时长限制
- 地图：可达性、图块集完整性（Corner/Edge set）、碰撞层合法性

---

## 四、技术实施方案

### 4.1 数据模型扩展

#### `DesignProject` 新增字段

```rust
pub struct DesignProject {
    // ... 现有字段

    /// 新增：项目类型
    #[serde(default)]
    pub project_type: ProjectType,

    /// 新增：风格包引用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_pack: Option<String>, // "style-pack-v2"

    /// 新增：目标引擎
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_engine: Option<TargetEngine>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProjectType {
    WebPrototype,     // 现有的界面原型
    GameAssets {      // 新增：游戏素材
        sprites: bool,
        sfx: bool,
        maps: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TargetEngine {
    Godot4,
    Unity,
    Phaser,
    Generic,
}
```

#### 新增 `src/game_assets/` 模块

```
src/game_assets/
  ├─ mod.rs
  ├─ style_pack.rs      # 风格包数据模型和序列化
  ├─ post_process/      # 后处理管线
  │   ├─ mod.rs
  │   ├─ remove_bg.rs   # rembg 或差分法
  │   ├─ grid_align.rs  # proper-pixel-art 集成
  │   ├─ quantize.rs    # 调色板量化
  │   └─ audio.rs       # 音频处理（ffmpeg + pyloudnorm）
  ├─ validators/        # 校验规则
  │   ├─ sprite.rs
  │   ├─ audio.rs
  │   └─ tilemap.rs
  ├─ export/            # 引擎格式导出
  │   ├─ godot.rs       # .tres 生成
  │   ├─ unity.rs       # .meta 生成
  │   ├─ tiled.rs       # TMJ/TSJ
  │   └─ aseprite.rs    # JSON export
  └─ previews/          # 内置预览器（HTML）
      ├─ sprite_viewer.html
      ├─ sfx_viewer.html
      └─ tilemap_viewer.html
```

### 4.2 预览器实现（WebView2）

#### 复用现有生命周期

游戏素材预览器遵循 `docs/design/product-lifecycle-modes.md` 6.2 的约束：
- 从 Design 切回 Coding 或首页时立即关闭 WebView2
- 预览器是应用内置 HTML，不启动外部开发服务器
- 只在 Design 模式下创建预览资源

#### 预览器 HTML 结构

```html
<!-- src/game_assets/previews/sprite_viewer.html -->
<!DOCTYPE html>
<html>
<head>
  <style>
    canvas { image-rendering: pixelated; }
    .frame-strip { display: flex; gap: 8px; }
    .validator { color: orange; }
    .validator.error { color: red; }
  </style>
</head>
<body>
  <div class="controls">
    <button id="play">▶</button>
    <button id="pause">⏸</button>
    <input type="range" id="fps" min="1" max="60" value="8">
    <span id="fps-value">8 FPS</span>
  </div>

  <canvas id="preview"></canvas>

  <div class="frame-strip" id="frames"></div>

  <div class="validators">
    <div class="validator" id="size-check">✓ 所有帧尺寸一致 (16x16)</div>
    <div class="validator error" id="palette-check">
      ✗ 检测到 3 种调色板外的颜色
    </div>
  </div>

  <script>
    // 接收来自 Rust 的消息
    window.addEventListener('message', (event) => {
      if (event.data.type === 'load_sprite') {
        loadSprite(event.data.frames, event.data.palette);
      } else if (event.data.type === 'click_frame') {
        // 用户点击某一帧，回传给 Rust
        window.chrome.webview.postMessage({
          type: 'element_feedback',
          frame: event.data.frame,
          text: `修改第 ${event.data.frame} 帧`
        });
      }
    });

    function loadSprite(frames, palette) {
      // 加载精灵帧，播放动画，校验调色板
    }
  </script>
</body>
</html>
```

**Rust 侧集成**：
```rust
// src/app/design_mode/preview/game_assets.rs
impl GameAssetPreview {
    pub fn load_sprite(&mut self, sprite: &SpriteAsset, cx: &mut Context) {
        let frames = sprite.frames.iter()
            .map(|f| base64::encode(&f.data))
            .collect::<Vec<_>>();

        let message = serde_json::json!({
            "type": "load_sprite",
            "frames": frames,
            "palette": sprite.style_pack.palette.colors,
        });

        self.webview.send_message(&message, cx);
    }

    pub fn handle_feedback(&mut self, message: &str, cx: &mut Context) {
        // 解析 "element_feedback" 消息，填入对话草稿
        if let Ok(feedback) = serde_json::from_str::<ElementFeedback>(message) {
            self.app.append_to_draft(&feedback.text, cx);
        }
    }
}
```

### 4.3 后处理管线实现

#### 调用外部工具（Python 脚本）

```rust
// src/game_assets/post_process/remove_bg.rs
pub fn remove_background(input: &Path, output: &Path) -> Result<(), String> {
    let result = std::process::Command::new("python")
        .arg("-m")
        .arg("rembg")
        .arg("i")
        .arg(input)
        .arg(output)
        .output()
        .map_err(|e| format!("Failed to run rembg: {}", e))?;

    if !result.status.success() {
        return Err(format!("rembg failed: {}",
            String::from_utf8_lossy(&result.stderr)));
    }

    Ok(())
}
```

**依赖管理**：
- `rembg`、`proper-pixel-art`、`pyloudnorm` 通过 `requirements.txt` 安装
- 应用启动时检测 Python 环境，缺失时提示用户安装
- 或者打包 Python 运行时（WinPython / pyoxidizer），增加约 50MB

#### 纯 Rust 实现（备选）

```rust
// src/game_assets/post_process/quantize.rs
use image::{DynamicImage, Rgba};

pub fn quantize_to_palette(
    img: &DynamicImage,
    palette: &[[u8; 3]],
) -> DynamicImage {
    let rgba = img.to_rgba8();
    let mut output = rgba.clone();

    for (x, y, pixel) in rgba.enumerate_pixels() {
        let closest = find_closest_color(pixel, palette);
        output.put_pixel(x, y, closest);
    }

    DynamicImage::ImageRgba8(output)
}

fn find_closest_color(pixel: &Rgba<u8>, palette: &[[u8; 3]]) -> Rgba<u8> {
    // Euclidean distance in RGB space
    palette.iter()
        .min_by_key(|&&[r, g, b]| {
            let dr = (pixel[0] as i32 - r as i32).pow(2);
            let dg = (pixel[1] as i32 - g as i32).pow(2);
            let db = (pixel[2] as i32 - b as i32).pow(2);
            dr + dg + db
        })
        .map(|&[r, g, b]| Rgba([r, g, b, pixel[3]]))
        .unwrap()
}
```

**权衡**：
- 纯 Rust：无需 Python 依赖，但需要自己实现所有算法
- Python 工具：成熟度高，但增加外部依赖

**建议**：P0 用 Python 工具快速验证，P1 视需求重写为 Rust。

### 4.4 引擎格式导出

#### Godot SpriteFrames `.tres`

```rust
// src/game_assets/export/godot.rs
pub fn export_sprite_frames(
    sprite: &SpriteAsset,
    output_path: &Path,
) -> Result<(), String> {
    let mut tres = String::new();
    tres.push_str("[gd_resource type=\"SpriteFrames\" format=3]\n\n");

    // Atlas texture
    tres.push_str(&format!(
        "[ext_resource type=\"Texture2D\" path=\"{}\" id=\"1\"]\n\n",
        sprite.sprite_sheet_path.display()
    ));

    // Animation definitions
    tres.push_str("[resource]\n");
    tres.push_str("animations = [{\n");
    tres.push_str(&format!("  \"name\": \"{}\",\n", sprite.animation_name));
    tres.push_str(&format!("  \"speed\": {},\n", sprite.fps));
    tres.push_str("  \"loop\": true,\n");
    tres.push_str("  \"frames\": [{\n");

    for (i, frame) in sprite.frames.iter().enumerate() {
        tres.push_str(&format!(
            "    \"texture\": ExtResource(1),\n\
             \"region\": Rect2({}, {}, {}, {})\n",
            frame.x, frame.y, frame.width, frame.height
        ));
        if i < sprite.frames.len() - 1 {
            tres.push_str("  }, {\n");
        }
    }

    tres.push_str("  }]\n");
    tres.push_str("}]\n");

    std::fs::write(output_path, tres)
        .map_err(|e| format!("Failed to write .tres: {}", e))?;

    Ok(())
}
```

#### Tiled TMJ（JSON）

```rust
// src/game_assets/export/tiled.rs
pub fn export_tilemap_json(
    tilemap: &TilemapAsset,
    output_path: &Path,
) -> Result<(), String> {
    let json = serde_json::json!({
        "type": "map",
        "version": "1.10",
        "tiledversion": "1.10.2",
        "width": tilemap.width,
        "height": tilemap.height,
        "tilewidth": tilemap.tile_width,
        "tileheight": tilemap.tile_height,
        "orientation": "orthogonal",
        "renderorder": "right-down",
        "tilesets": [{
            "firstgid": 1,
            "source": tilemap.tileset_path.display().to_string()
        }],
        "layers": tilemap.layers.iter().map(|layer| {
            serde_json::json!({
                "name": layer.name,
                "type": "tilelayer",
                "visible": true,
                "opacity": 1,
                "data": layer.tiles
            })
        }).collect::<Vec<_>>()
    });

    std::fs::write(output_path, serde_json::to_string_pretty(&json).unwrap())
        .map_err(|e| format!("Failed to write TMJ: {}", e))?;

    Ok(())
}
```

---

## 五、分阶段实施

### P0：验证需求（2–3 周,成本低）

**目标**：用最小代价验证用户是否真的需要这个功能。

**范围**：
1. 补上 Coding 模式的图片和音频预览（`src/app/file_preview/image.rs`、`audio.rs`）
2. 新增"游戏素材"项目模板，AI 生成素材时同时输出一个 `gallery.html`
3. 现有 Design 模式不改代码，直接用 WebView2 展示 `gallery.html`
4. 对话中可以说 `"生成一个 16x16 红色药瓶"`，AI 用 PIL 脚本生成

**验收标准**：
- 生成的素材能在画板上显示
- 用户可以点选元素
- 可以确认版本（快照包含 PNG/WAV 文件）
- 交接到 Coding 时文件自动移入 `assets/`

**数据来源**：
- 有多少用户新建"游戏素材"项目？
- 生成了多少个素材？
- 有没有人确认版本并交接到 Coding？
- 有没有人在论坛/Discord 问"能不能生成更高质量的像素画"？

**决策**：
- ✓ 如果有明确需求 → 进入 P1
- ✗ 如果无人使用 → 暂停，不继续投入

### P1：专业工作流（6–8 周）

**目标**：补齐专业用户需要的完整能力。

**范围**：
1. 三种专用预览器（精灵、音效、地图）
2. 风格包数据模型和 UI
3. 后处理管线（去背景、网格对齐、调色板量化、音频归一化）
4. MCP 集成（PixelLab、Retro Diffusion、ElevenLabs）
5. 自动校验规则（帧间一致性、调色板越界、循环接缝）
6. 引擎格式导出（Godot `.tres`、Tiled TMJ、Aseprite JSON）
7. Coding 草稿自动生成引用路径（`preload("res://...")`）

**验收标准**：
- 用户可以配置 MCP，生成商业级像素画
- 风格包可以在多个素材间复用
- 后处理可以对比前后、调整参数
- 导出的 `.tres` / TMJ 可以在 Godot / Tiled 中直接打开
- 交接到 Coding 的草稿包含可运行的代码片段

### P2：批量流水线与跨项目复用（4–6 周）

**目标**：支持大规模素材生产。

**范围**：
1. 依赖追踪与批量更新（改风格包 → 标记依赖素材 → 批量重新生成）
2. 素材库（跨项目共享风格包和基准素材）
3. 批量生成变体（从一个基准精灵生成 10 个颜色变体）
4. 自动化校验 CI（在 Git pre-commit 检查调色板越界、循环接缝）
5. 许可审计（汇总所有素材的来源和授权条款）

**验收标准**：
- 改调色板后，可以一键重新生成所有依赖素材并对比
- 多个游戏项目可以共享"复古平台跳跃"风格包
- Git commit 前自动检查素材问题

---

## 六、风险与未解决问题

### 6.1 透明背景的技术风险

**问题**：
- Gemini nanobanana 不支持透明背景
- gpt-image-2 的透明支持存在冲突说法（Codex SKILL.md 要求，但 Cloudflare 文档拒绝该参数）
- 大部分扩散模型不支持 alpha 通道

**缓解方案**：
- 优先使用原生支持透明的工具（PixelLab、Retro Diffusion）
- 对不支持的模型，用差分法（白底 - 黑底）或 rembg 抠图
- 界面明确标注哪些模型支持透明，哪些需要后处理

**验收标准**：
- 用户知道选择哪个模型能获得真透明
- 后处理抠图的边缘质量可接受（无明显溢色）

### 6.2 帧间一致性的质量上限

**问题**：
- 逐帧生成必然漂移，这是扩散模型的固有问题
- 专业动画工具（PixelLab skeleton、Ludo 动作预设）能缓解但不能完全解决

**缓解方案**：
- 优先推荐"整张 sprite sheet 一次生成"（Retro Diffusion spritesheet 风格）
- 用参考图 + LoRA 训练（Scenario）
- 对生成后的 sprite sheet 做自动校验，问题帧标红
- 对于要求极高一致性的场景，建议"本地程序化动画 + AI 只画关键帧"

**质量预期**：
- 复古 8-bit 风格：程序化生成，完美一致
- 像素画（16x16–64x64）：PixelLab / RD 专业工具，可接受
- 高分辨率插画（512x512+）：当前 AI 能力上限，可能需要手动修

### 6.3 MCP 计费与额度管理

**问题**：
- PixelLab、Retro Diffusion、ElevenLabs 按次计费
- 任务异步，2–5 分钟，用户可能忘记任务还在跑
- 生成失败时是否扣费，各家策略不同

**缓解方案**：
- 界面显示预估成本（`"本次生成约消耗 $0.50"`）
- 任务队列显示当前排队数量和预计完成时间
- 失败时明确显示是否已扣费
- 设置每日额度上限（`"今日已生成 20 次，剩余 80 次"`）

### 6.4 引擎格式的维护成本

**问题**：
- Godot 4.3 → 4.4 → 5.0 格式可能变化
- Unity、Phaser、Defold 各有格式差异
- Tiled 和 LDtk 都在活跃开发

**缓解方案**：
- P1 只支持 Godot 4.3 和 Tiled 1.10
- 其他引擎导出"中立格式"（Aseprite JSON、TMJ），让用户自己转换
- 在文档中说明支持的引擎版本，定期测试

### 6.5 许可与商用合规

**问题**：
- OpenAI、Google、ElevenLabs、Scenario 等各家条款不同
- 免费版通常不能商用（ElevenLabs、Tripo）
- 有些要求署名（Meshy CC BY 4.0）
- AI 生成内容的版权登记在不同地区有差异

**缓解方案**：
- 每个素材记录生成来源（模型、MCP、条款链接）
- 确认版本时显示许可摘要（`"商用：✓ | 署名：✗ | 条款：链接"`）
- 批量审计：`"检测到 3 个素材使用 ElevenLabs 免费版，不能商用"`
- 在文档中说明：**工作台只记录来源，不提供法律建议，请用户自行核实条款**

---

## 七、成功指标

### 产品指标

| 指标 | P0 目标 | P1 目标 | 备注 |
|---|---|---|---|
| 活跃"游戏素材"项目数 | ≥10 | ≥50 | 验证需求存在 |
| 确认版本并交接到 Coding 的比例 | ≥30% | ≥60% | 验证闭环价值 |
| MCP 配置率（P1） | — | ≥20% | 验证专业用户需求 |
| 风格包复用率（P1） | — | ≥40% | 验证风格一致性价值 |

### 体验指标

| 指标 | 目标 | 备注 |
|---|---|---|
| 生成 → 画板显示 | ≤5 秒（本地）<br>≤10 秒（CLI 内置）<br>2–5 分钟（MCP 异步） | 用户可以接受 MCP 延迟 |
| 后处理管线（单张精灵） | ≤2 秒 | 包含去背景、网格对齐、量化 |
| 导出引擎格式 | ≤1 秒 | 生成 `.tres` / TMJ |
| 批量重新生成（10 个素材） | ≤30 秒（仅后处理）<br>5–10 分钟（完全重新生成） | 用户可以看到进度 |

### 质量指标

| 指标 | 目标 | 备注 |
|---|---|---|
| 透明背景完整性（PixelLab / RD） | ≥95% | 偶尔需要手动修 |
| 调色板一致性（后处理后） | 100% | 强制量化 |
| 帧间尺寸一致性（像素画） | ≥90% | 自动校验 + 警告 |
| 导出格式正确性 | 100% | 在目标引擎中可以直接打开 |

---

## 八、总结与决策建议

### 核心结论

1. **沿用 Design 模式是正确的**：约 70% 的基础设施已经存在，主要新增工作是预览器、风格包、后处理、导出
2. **生成能力分层策略可行**：零依赖本地（开箱即用）→ CLI 内置（中等质量）→ 专业 MCP（商业可用）
3. **闭环是最大价值**：现有工具都没做到"审阅 → 版本 → 引擎导出 → 代码引用"，这是 Conduit 的机会
4. **风格一致性靠流程，不靠提示词**：风格包、先定锚点再派生、同批生成、固定后处理管线
5. **透明背景和帧间一致性是已知难题**：需要明确设置用户预期，不能承诺完美

### 是否推进？

**推荐：先做 P0（2–3 周），用数据决定是否进入 P1。**

**P0 成功的标志**：
- ≥10 个用户新建"游戏素材"项目
- ≥30% 的项目确认版本并交接到 Coding
- 有用户在社区问"怎么生成更高质量的像素画"

**如果 P0 失败**：
- 暂停，不继续投入 P1
- 保留已经补上的"图片和音频预览"能力（这对 Coding 模式也有价值）

**如果 P0 成功**：
- 进入 P1（6–8 周），补齐专业工作流
- P2（批量流水线）视 P1 反馈决定

---

## 附录：参考资料

### 调研来源

- **UX 调研**：PixelLab、Retro Diffusion、Scenario、Layer、Ludo、Aseprite 生态、sfxr/jsfxr、ElevenLabs、Tiled、LDtk、Godot 4 terrain、WFC
- **生成能力调研**：Codex CLI、Gemini CLI + nanobanana、Claude Code、OpenCode、Qoder CLI、PixelLab MCP、Retro Diffusion MCP、Scenario、ElevenLabs MCP、fal.ai、Replicate
- **现有代码**：`src/design.rs`、`src/design/capture.rs`、`src/app/design_mode/`、`docs/design-mode.md`、`docs/design/product-lifecycle-modes.md`

### 未核实项

- gpt-image-2 透明背景的实际状态（2026-12）
- Qoder CLI 的 `/gen-image` 能力
- Scenario、PixelLab、Retro Diffusion 的商用条款细节
- ASWG-R001 的具体响度数值
- Reddit 社区的一手痛点讨论（搜索未果）

---

**文档状态**：调研与设计发散\
**下一步**：等待产品决策是否进入 P0 实施
