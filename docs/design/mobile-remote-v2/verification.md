# 实际验证结果

日期：2026-11-27。结果：三方向可离线操作；初稿阶段完成，等待用户选择。没有修改生产文件，没有 commit。

## 交付入口

- `index.html`：可双击离线打开的三版对比页，手机和桌面都适配。
- `comparison.png`：1266×1030，A/B/C 三个 390×844 原始手机初屏并排；明确标注原型、全部示例、未应用生产。
- `dir-1.html` / `dir-1.png`：A，目录优先。
- `dir-2.html` / `dir-2.png`：B，运行优先。
- `dir-3.html` / `dir-3.png`：C，聊天优先。
- `qa/final/dir-N-states.png`：聊天、模型禁用、离线、配对四屏，保留各屏 390px 原始宽度。
- `qa/final/dir-N-board.png`：各版四窗口完整展示板。
- `qa/dir-N-before-after.png`：第一轮与最终版的首屏对照。

展示编号 A/B/C 对应六方向卡 A/C/D。备选是原六卡 B 接续抽屉、E 单手控制台、F 状态索引。

## 可重跑工具

Node 模块：`D:/m/conduit/docs/design/mobile-remote-v2/.tools/node_modules/playwright-core`。
浏览器：`C:/Program Files/Google/Chrome/Application/chrome.exe`。已使用本机浏览器，不下载浏览器。

```powershell
node docs/design/mobile-remote-v2/build.cjs
node docs/design/mobile-remote-v2/qa.cjs final
node docs/design/mobile-remote-v2/lint.cjs
node docs/design/mobile-remote-v2/capture-index.cjs
```

QA 的网络模式为 offline；所有 CSS/JS 与 Conduit PNG 内嵌，没有 CDN。展示板 iframe 使用同目录的独立 HTML，全部可通过 file:// 打开。

## 自动检查

`qa/final/report.json`：**92 项断言全部通过**，pageerror 0，HTTP(S) 请求 0。

覆盖：

- 三版切换空间、打开会话、跨空间会话抽屉、草稿隔离。
- 当前引擎配置范围文字、运行中模型禁用、停止/完成后选下一轮模型、消息发送反馈。
- activity 与 elapsed、状态切换、已同步/待同步/离线模拟。
- 离线与待同步不显示旧空闲或完成，发送/模型禁用。
- 配对授权包含现有及之后新增空间；模拟配对后返回对应主屏。
- 390×844 首屏与模型弹层，375×812、320×740 的目录/队列/聊天/配对，触控目标 ≥44×44px，标签 ≥12px，无横向溢出。
- 三版桌面各 4 个独立 iframe；对比入口打开原型与返回成功。

`qa/lint-report.json`：自定义 Node lint 通过。

- 内联脚本语法通过，真实 logo 内嵌，无外部资源依赖、无破图。
- 正文最低 14px；聊天正文 16px。可见非禁用文本最低对比度 **4.86:1**。
- 三版 5 类界面共 15 个状态与 12 个展示板 iframe 的内容宽度检查通过。
- index 引用的交付文件均存在。

`qa/final/index-report.json`：1440×1100 与 390×844 无溢出、无破图，入口往返成功，pageerror 0。

## 技能 lint 的真实限制

执行了 huashu-design `design_lint.py check` 和 `compare --brand --ignore-layout`，脚本明确输出「没装 Python 版 playwright，体检跳过」。**没有把这个 exit 0 当成 lint 通过**。以 Node 浏览器审计补齐尺寸、对比、资源、错误、点击和离线检查；模板装饰与三版骨架差异由看图人工复核。

`ledger check` 使用目录内 HUASHU_DESIGN_HOME，返回空账本。主线程此前已完成偏好/账本/能力探测，本侧没有再读取完整历史，所以不声称与全局历史比较通过。没有把未选择方向写为最终外观记录。

参考核对与素材来源见 product-facts.md；六张方向卡见 directions.md；每版至少一轮看图打磨见 polish-log.md；direction-approved.md 保持 PENDING。

## 未覆盖

无真实后端、真实鉴权/配对、真实模型目录、真实网络增量流；所有示例均明确标注。真实手机软键盘遮挡、浏览器地址栏与安全区行为需要选定方向后做设备集成验证。本报告只证明原型交互及布局，不替代主线程的生产测试。
