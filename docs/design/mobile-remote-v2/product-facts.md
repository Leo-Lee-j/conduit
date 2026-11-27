# 事实、来源与假设

核对日期 2026-11-27。未声明已上线功能与真实运行状态。

|项目|证据|判定|
|---|---|---|
|Conduit 是本仓库的桌面产品，存在手机 Web 远控入口|先执行 `codegraph explore "web/remote/index.html web/remote/app.css web/remote/app.js remote UI assets icon workspace session model"`，再读取 `web/remote/index.html` 与 `app.css`|本地事实|
|Web 为 vanilla HTML/CSS/JS，有配对、会话列表、聊天、停止、新会话和管理界面|同上|读取时已有功能；主线程可能同步变更|
|现有深色 token 与字号|`web/remote/app.css` 的 :root|用于品牌基线，不把原有 40px 控件作为触控目标|
|真实 Conduit 图标|`assets/app-icons/128x128.png`，README 说明源图为用户提供|已亲眼查看，白色 C + 青色横线 + 墨黑底|
|一次配对全部空间、模型切换、实时状态|本次用户需求|目标能力，不能当作本 sidecar 已实现的生产功能|
|Things 3 iPhone 官方商店截图|https://apps.apple.com/us/app/things-3/id904237743；Apple Lookup 返回 Cultured Code GmbH & Co. KG|下载并查看 `refs/Things-3.jpg`，仅参考机制|
|Bear iPhone 官方商店截图|https://apps.apple.com/us/app/bear-markdown-notes-journal/id1016366447；Apple Lookup 返回 Shiny Frog Ltd.|下载并查看 `refs/Bear-Markdown-Notes-Journal.jpg`，仅参考机制|

首先尝试 web.run 搜索及打开官方站，工具未返回正文或可引用结果。因此没有用空结果冒充核实；改用技能 `appstore_shots.py` 通过公开 Apple Lookup API 核实名字、开发者和官方截图，下载成功。截图版权属于各开发者，仅供本地设计研究，不嵌入 Conduit 原型，不用于公开提交。

示例数据完全人为编排，与本机工作空间、任务状态和模型目录无关。状态数及聊天都是原型数据；不能据此宣称实时服务正常。模型标签是虚构的能力分类，不代表厂商品牌或具体版本。

后续主线程明确的功能契约已更新到原型：配对授权包括当前及未来新增空间；模型只列当前引擎的已配置服务/模型，下一轮生效，运行中禁用；离线/待同步不显示旧空闲；运行显示 activity 与 elapsed。此处属于用户提供的规格，无需外部来源推测。Codex 仅作为现有引擎文本，不作任何新版本/能力断言。
