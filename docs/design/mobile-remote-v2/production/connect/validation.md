# 远控状态与一键连接验收

日期：2026-11-27。延续已选定的 C 紧凑布局。

## 可执行文件

- `D:/m/conduit/target/debug/conduit-remote-connect.exe`，0.3.24 本地开发构建，79,080,960 字节。
- SHA256：`EF0747547EA512F3504643ACA1D072524619BDC82678D4D41E61274FB41D9C74`。
- 构建命令：`cargo rustc --locked --bin conduit -- --emit=dep-info,link=D:/m/conduit/target/debug/conduit-remote-connect.exe`，通过，耗时 2 分 07 秒。
- `target/remote-connect-smoke.ps1` 隔离启动通过，存活 4 秒且没有 crash.log，仅结束本次测试进程。测试数据目录：`target/remote-connect-smoke-17162247f3f641cb997288311fe79478`。
- 安装版 PID 4144 仍在运行；未切换现有应用、未安装、未提交或发布。本地开发构建默认使用 `Conduit-dev` 数据目录。新功能需运行本文件，再开启远控并配对，旧进程提供的页面不会自动更新。

## 修复内容

- 原先只检查提供远控的 Conduit 进程，导入的同一 Codex 原生会话在其他进程运行时会误报空闲。现在后台只读观察原生回合日志，显示外部运行中或外部状态待确认，本实例运行状态优先。
- 未确认外部会话结束时阻止手机重复发送和切换模型；检测到结束后恢复空闲。手机显示连接实例，桌面弹窗显示版本与 PID。
- 远控弹窗自动检测 Tailscale，提供一键配置、首次授权页自动打开、重新打开授权页、取消、重新检测和手动地址入口；成功后自动复制配对链接。
- 复用相同 Serve 配置，遇到其他服务、前台代理或公网 Funnel 占用 443 时停止设置；不调用 Serve reset。取消与成功同时到达时，取消优先，不启动远控监听。
- 原有感叹号 tooltip 已更新为自动设置教程，中英文文案同步。

## 验证结果

- `node --test web/remote/app.test.cjs`：25/25 通过。
- `node target/remote-compact-qa.cjs connect`：通过。覆盖发送、模型切换、草稿、工作空间、断线恢复、外部运行中／待确认／结束，以及连接实例标识。320×568、390×844、1280×900 和 390×380 视口无页面横向溢出。截图与 `report.json` 使用模拟接口数据。
- `conduit-remote-connect-tests-v2.exe remote:: --test-threads=1`：30 通过、0 失败、1 个子进程专用测试夹具默认忽略；该夹具由取消／超时测试实际启动。包含原生状态解析、文件追加与残缺记录、API 写入拦截、本实例优先、弹窗交互、Serve 配置流程和进程取消／超时。
- 直接使用生产模块进行只读诊断：会话 `01a21c5d-8f33-70f1-9d7e-5c73abcecd20` 返回 `external_running`。本机 Tailscale 域名检测正常；没有执行真实 Serve 配置变更。
- `python scripts/check-i18n.py`：2 种语言、每种 3692 条消息通过。改动 Rust 文件的 rustfmt 检查及相关文件 diff 空白检查通过。

## 范围

外部观察目前针对本地 Codex 原生日志，约两秒刷新。长时间无新事件、日志缺失或不完整时显示待确认，不推断为空闲。另一实例的停止、审批和实时回复流仍需原窗口处理；当前网页显示本实例保存的内容。

一次配对覆盖提供服务的当前实例中的所有工作空间。首次 Tailscale Serve 网页授权仍需用户完成；本轮以模拟命令验证授权流程，没有改动真实 tailnet 设置。真实手机、Safari、蜂窝网络与真实首次授权尚未端到端验收。
