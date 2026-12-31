# 文档

[English](../README.md) · [中文项目首页](../README.zh-CN.md)

使用指南描述当前行为；设计目录维护实现约束和未完成方案。同一主题维护一份当前说明，历史过程材料通过 Git 追溯。

## 使用 Conduit

| 文档 | 内容 |
| --- | --- |
| [使用指南](usage.md) | 配置、对话、快捷键、文件、Git、终端与更新 |
| [Design 模式](design-mode.md) | 原型预览、设计快照和 Coding 交接 |
| [项目工具](project-tools.md) | 任务与 worktree、模板与交接、PR/CI、用量、自动任务、检查点及产物 |
| [运行配置](run-configurations.md) | 项目探测、命令、参数、启动、停止和终端输出 |
| [设置与 AI 工作流](settings.md) | CLI、模型服务、Skills、MCP 和保存边界 |
| [文件与内容预览](files.md) | 文件引用、查找、Markdown 和 Mermaid |
| [Git 工作流](git.md) | 提交范围、暂存、分支、日志、标签与失败恢复 |
| [集成终端](terminal.md) | 工作区路由、输入、进程生命周期及资源限制 |
| [通知中心](notifications.md) | 消息入口、历史、导航与审批操作 |
| [CLI 任务列表](task-lists.md) | 各引擎计划与 Claude Tasks 的展示、同步和恢复 |
| [远程连接](remote.md) | 连接其他主机、允许访问本机、局域网或 Tailscale 配对、手机操作与限制 |

## 开发与发布

| 文档 | 内容 |
| --- | --- |
| [参与贡献](../CONTRIBUTING.zh-CN.md) | 开发环境、提交前检查和文档维护规则 |
| [功能实施计划](roadmap.md) | 未完成模块、建议顺序及验收条件 |
| [仓库维护](repository-maintenance.md) | 目录用途、清理边界、文档生命周期与本次整理记录 |
| [架构](architecture.md) | 产品边界、模块职责与主要数据流 |
| [会话与存储](sessions.md) | 并发、发送确认、正文加载、历史导入及恢复 |
| [CLI 适配器](cli-adapters.md) | 接入契约、进程管理与引擎边界 |
| [CLI 消息与异常](cli-message-review.md) | 消息呈现、错误与取消语义、回归覆盖 |
| [Gemini CLI](gemini.md) | 原生认证、模型选择、权限策略与限制 |
| [Chat 命令](chat-commands.md) | slash 面板、发现来源与执行约束 |
| [模型思考能力](model-reasoning.md) | 型号与档位、匹配优先级及维护方式 |
| [国际化](internationalization.md) | 界面语言、消息键和翻译检查 |
| [应用背景图](background-images.md) | 图源、渲染分层、缓存预算与性能验收 |
| [图标与 emoji 切换动画](ui-motion.md) | 共用轻弹切换组件、时序参数、接入方式与减少动态效果 |
| [测试与验收](testing.md) | 测试选择、隔离环境、人工验收和结果记录 |
| [性能与指标](performance.md) | 有界工作、缓存、用量语义与测量边界 |
| [发布与更新](releasing.md) | 签名、CI、安装包、更新与故障恢复 |
| [更新说明生成](release-notes-prompt.md) | 发布说明写法；配合[模板](../release-notes/TEMPLATE.md)使用 |

## 设计与实现约束

[设计索引](design/README.md)列出每份文档的状态，区分已实现、部分实现和待确认方案。

- [设置界面](design/settings-ui.md)、[聊天正文与子代理 UI](design/chat-content-and-subagents.md)。
- [子代理会话导航与独立交互](design/subagent-conversations.md)：原生历史、父子身份与各引擎控制范围。
- [内容分栏与实时预览](design/content-panes-and-live-preview.md)：分栏、刷新、修改提示和来源能力。
- [桌面像素宠物](design/desktop-pet.md)：像素、动画与窗口约束；[适配与验收记录](pet-notes.md)。
- 生命周期、内存优化、远控完整协议等未完成方案统一从设计索引进入，不作为当前功能承诺。

## 插件、工具与资源

[插件文档](plugins/README.md)区分原生贡献机制与开发态 Shell 运行时，Shell 生产准入尚未完成。

- [原生贡献契约](plugins/contributions.md)、[Shell 开发运行时](plugins/runtime.md)、[验证与准入](plugins/validation.md)。
- [宣传截图示例](../examples/screenshot-demo/README.md)：隔离演示配置、虚构会话与 Orbit 示例应用。
- [Shell 原型工具](../tools/shell-prototype/README.md)、[上游补丁维护](../tools/shell-prototype/patches/README.md)。
- [应用图标](../assets/app-icons/README.md)、[引擎图标](../assets/icons/README.md)、[主题](../assets/themes/README.md)、[宣传截图](../assets/screenshots/README.md)的来源与维护方式。

仅改文档时运行 `python scripts/check-docs.py` 和 `git diff --check`。文档检查覆盖本地文件链接与设计目录产物规则，不发起网络请求，也不代替原生应用验收。原型、截图和逐轮测试输出放入已忽略的 `target/`；维护约定见[参与贡献](../CONTRIBUTING.zh-CN.md)。
