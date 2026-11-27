# C 紧凑版验收记录

2026-11-27。用户已选择 C 并要求开发工具提高信息密度，已接入实际远控网页。

## 交付

- 可执行文件：`D:/m/conduit/target/debug/conduit-remote-compact.exe`
- 版本仍为 0.3.24，本地开发构建；未创建发布标签、未提交或安装。
- 文件大小：78,884,864 字节。
- SHA256：`E5F7BA458DF1996025966B0B469D8985FD897CAC25660CDEAB3423035132B573`
- 选型与实际页面对照：`c-compact-comparison.png`；生产页面打磨对照：`polish-comparison.png`。
- 最终截图和浏览器报告：`final/`。使用真实 HTML/CSS/JS，数据来自本地模拟接口。

## 本轮验证

- `node --test web/remote/app.test.cjs`：23/23 通过。
- `node target/remote-compact-qa.cjs final`：通过；覆盖工作空间标签、会话抽屉、会话独立草稿、刷新恢复、模型保存及恢复默认模型、创建和发送、审批、运行完成、断线恢复、长代码滚动及多行输入。
- 视口：320×568、390×844、1280×900、390×380。无页面横向溢出，输入区均在视口内，可见按钮高度至少 44px。
- `git diff --check -- web/remote docs/design/mobile-remote-preview.md`：通过。
- `cargo rustc --locked --bin conduit -- --emit=dep-info,link=D:/m/conduit/target/debug/conduit-remote-compact.exe`：通过，2 分 19 秒。已有用量模块的两个编译错误阻塞构建，因此仅补充 `tokens` 的 u64 类型和表头参数的静态生命周期。该模块已有未使用 import 的警告仍在，未扩展清理范围。
- 独立启动测试：`target/remote-compact-smoke.ps1`，进程存活 4 秒且无 crash.log。数据目录为本次生成的 `target/remote-compact-smoke-f6230c0ccdb24f21820a6c6c4257498b`，仅结束这一测试进程。
- 原安装版进程 PID 4144 保持运行，路径 `D:/Users/leo.li5/AppData/Local/Programs/Conduit/conduit-0.3.24.exe`。

上一阶段已通过的原生远控测试仍记录于 `target/remote-all-validation.md`；本轮主要修改网页交互和样式，没有重复声称执行该原生套件。

## 使用与范围

开发构建默认使用 `%LOCALAPPDATA%/Conduit-dev`，并不会自动读取安装版的工作空间配置。可在开发版打开需要的工作空间，点击手机图标开启远控并使用该实例生成的配对链接。

一次配对覆盖提供远控服务的同一个 Conduit 实例中的所有当前与新增工作空间；独立运行的另一实例不属于此次配对。模型使用当前引擎的已配置目录，空闲时修改并从下一条消息生效。

旧窗口和旧进程提供的页面不会因生成新文件自动变化。未自动切换或关闭安装版。

尚未验证真实手机 Safari、手机软键盘、安全区或蜂窝网络；缩短浏览器视口与本地模拟接口验证不能替代上述实机验证。
