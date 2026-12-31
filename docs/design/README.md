# 设计与实现约束

[返回文档首页](../README.md)

这里维护仍有价值的设计决策、协议边界和未完成方案。使用说明放在 `docs/` 对应专题；已实现不等于已完成真实 CLI、手机或 Windows 窗口验收。状态按 2026-12-10 的源码和现有记录整理。

| 文档 | 状态 | 维护内容 |
| --- | --- | --- |
| [设置界面](settings-ui.md) | 已实现 | 当前弹窗、统一控件、保存与焦点边界 |
| [聊天正文与子代理 UI](chat-content-and-subagents.md) | 已实现，原生窗口验收单独执行 | 渲染扩展、事件字段与交互约束 |
| [子代理会话](subagent-conversations.md) | 按引擎提供不同能力 | 历史来源、父子身份、独立草稿与定向控制 |
| [头脑风暴模式](brainstorm-mode.md) | 设计草案，未实现 | 多会话独立提案、材料共享、两级子代理并发、执行交接与版本化验收。另见[实施计划](brainstorm-implementation-plan.md) |
| [内容分栏与实时预览](content-panes-and-live-preview.md) | 已实现，来源能力不同 | 布局、文件变化、可信修改与降级边界 |
| [桌面像素宠物](desktop-pet.md) | 已实现，部分实机场景待验收 | 像素规格、动画、窗口及隐私；适配说明见[实施记录](../pet-notes.md) |
| [运行配置](run-configurations.md) | 首批实现已交付 | 实现入口与后续候选；操作见[运行配置指南](../run-configurations.md) |
| [手机远程控制](mobile-remote-control.md) | Web 试用、PWA 静态资源、原生主机发现与控制、设备管理、配对及工作空间权限、会话管理、有限应用设置、新会话模型默认和本地模型服务管理已实现 | 手机、双机网络、真实 CLI 和可见窗口待实测；CLI 配置编辑和普通用户中继未交付；使用见[远控指南](../remote.md) |
| [生命周期与预览](product-lifecycle-modes.md) | 首阶段已实现，扩展方案保留 | 原生首页、Design 工作台、按需 WebView2、完整设计快照与 Coding 基线；Test 后续设计 |
| [Design 模式扩展性](design-mode-extensibility.md) | 阶段 1C 素材类别配置已接入（2026-12-07） | 界面原型/游戏素材、类别选择、类型版本化、未知类型恢复与后续扩展边界 |
| [Design 媒体与工作流](design-media-workflows.md) | 详细设计，分期实施 | 设计权限、独立图片/视频服务、聊天工具、任务恢复、素材与快照边界 |
| [知识卡片](knowledge-cards.md) | P1～P3 已实现（2026-12-16），真实窗口动效待目视验收 | 回复/选区收藏、会话关联、重复提示、卡片视图与趣味动效 |
| [内存优化评估](memory-optimization.md) | 待确认 | 候选优化和体验取舍，未作为已交付功能 |

`fixtures/chat-content.md` 是 Markdown 手工验收夹具，保留应用支持的工作区文件链接与行号语法。Mermaid 源文件和 OpenAPI 草案是可维护输入，也应保留；OpenAPI 草案不代表当前远控服务已经实现全部端点。

原型 HTML、下载的参考页面、截图、打磨过程、测试报告和单次日志放入已忽略的 `target/design/<主题>/`。长期文档只保留最终约束、实现边界和复验入口；被取代的材料通过 Git 历史追溯，不在此目录并排维护多套“当前方案”。
