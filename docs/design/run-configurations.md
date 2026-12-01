# 运行配置：实现约束与后续范围

状态：首批实现已交付。2026-12-01 按当前源码整理，替代旧稿中“设计中”和“不提供项目运行配置”的描述。操作与支持范围见[运行配置指南](../run-configurations.md)。

## 已实现的边界

功能由宿主内置原生插件 `conduit.run-configs` 提供，随主程序发布。右侧面板、状态项与运行、停止、重启命令通过既有贡献注册表接入；停用时撤销贡献。它不表示外部 Shell 插件已经获得进程执行权限。

| 位置 | 职责 |
| --- | --- |
| `src/run_configs.rs` | 配置模型、路径和参数校验、模板与命令构造 |
| `src/run_configs/detect.rs` | 后台只读探测、预算和候选合并 |
| `src/run_configs/detect/{node,java,python,idea}.rs` | 项目及 IDEA Spring Boot 配置识别 |
| `src/run_configs/ready.rs` | 有界的终端就绪信号匹配 |
| `src/app/plugin_ui/run_configs.rs`、`src/app/plugin_ui/run_configs/editor.rs` | 插件注册、面板、表单、工作区校验与操作 |
| `src/terminal/command.rs`、`src/terminal/runtime.rs` | Windows 命令、环境覆盖及进程生命周期 |

探测只读取工作区内的文件，不运行项目程序。当前预算为单文件 1 MiB、累计 8 MiB、512 次访问、32 个项目、128 个候选及 600 ms；超限返回部分结果。多项目路径与符号链接解析必须保持在工作区内。

模板包括 Command、Maven、Gradle、JavaJar、NodeScript 和 Python。参数按各模板构造；批处理包装额外拒绝不安全字符。Maven 的应用 JVM 参数与 Maven 自身环境选项分别处理；Gradle、Python 虚拟环境等沿用当前命令层的环境覆盖规则。

IDEA 支持已扩展到 `.idea/runConfigurations/*.xml` 及 `.idea/workspace.xml` 中的 Spring Boot 配置。无法唯一对应构建、主类或工作目录的情况按当前解析规则拒绝或标为推测，不能将它写成任意 IDEA 配置的完整导入。

运行操作必须再次核对工作区、插件启用状态和写权限；后台扫描结果不能覆盖其他工作区。日志复用终端，停止、重启和进程树清理沿用终端生命周期。

## 后续候选，尚未作为已交付能力

- JDK、Node、Python 工具链版本选择及统一探测。
- 敏感环境变量的独立加密存储、引用和脱敏导出。
- 调试端口管理、多配置组合启动，以及更多 IDEA 配置类型、`.run/*.run.xml` 和 VS Code `launch.json` 导入。
- `.conduit/run-configs.json` 的团队共享与导入导出。
- Cargo、Go、.NET、docker-compose 等探测器。

这些项目保留需求价值，但旧稿中的伪代码、建议配额和分期不作为当前数据模型或验收结果。具体范围应在实施前重新核对。

## 验证入口

维护 `run_configs`、`run_configs::detect::tests` 与终端相关回归，重点覆盖命令参数、路径越界、批处理字符、探测预算、IDEA 项目关联、工作区切换和停止清理。真实运行还需在隔离项目中核对环境覆盖、中文路径、输出、就绪信号和子进程退出。

通用方法见[测试与验收](../testing.md)。本次整理核对了源码和既有发布说明，未重新执行构建、真实项目启动或完整核心套件。
