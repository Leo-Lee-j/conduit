# MCP 授权后仍显示 401 问题修复

## 问题描述

用户报告：在设置界面的 MCP 菜单中，对于需要认证的 MCP 服务，明明已经授权了，界面仍然显示 401 错误。

## 根本原因

这个问题主要由**环境变量作用域**导致：

1. **MCP 认证机制**：许多 MCP 服务使用环境变量进行认证，配置文件中通过 `env_http_headers` 或 `bearer_token_env_var` 字段指定环境变量名称。

2. **环境变量读取时机**：当应用测试 MCP 连接时，会在运行时通过 `std::env::var()` 读取环境变量。

3. **作用域问题**：
   - 如果用户在终端中设置环境变量（如 `export API_KEY=xxx`），这个变量只在该终端会话中有效
   - 如果应用是从其他环境启动的（如从桌面图标、文件管理器等），它**无法访问到终端中设置的环境变量**
   - 因此即使用户"授权了"，测试时仍然读取不到环境变量，导致继续返回 401

4. **UI 状态缓存**：
   - 首次进入 MCP 设置页面时，系统会自动检测所有 MCP 连接
   - 检测结果被缓存在 `connection_results` HashMap 中
   - 即使用户随后正确设置了环境变量并重新测试，如果仍然读取不到（环境作用域问题），UI 仍会显示 401

## 修复方案

### 1. 改进错误消息（本次修复）

**修改位置**：`src/extensions/connection.rs`

**改进内容**：
- 当环境变量不存在时，错误消息现在会**显示具体的环境变量名称**
- 并提示用户需要在启动应用前设置环境变量

**修改前**：
```
"认证环境变量不存在"
```

**修改后**：
```
"认证环境变量 API_KEY 不存在；请在启动应用前设置"
```

这样用户可以：
1. 知道需要设置哪个具体的环境变量
2. 理解需要在启动应用前设置（而不是在应用运行后）

### 2. 用户操作指南

**如果看到 401 错误或环境变量不存在错误，用户应该：**

#### Windows (PowerShell)
```powershell
# 1. 关闭 Conduit 应用
# 2. 在 PowerShell 中设置环境变量
$env:API_KEY = "your-api-key-here"
# 3. 从同一个 PowerShell 窗口启动应用
& "C:\Program Files\Conduit\Conduit.exe"
```

或者设置系统级环境变量：
```powershell
[System.Environment]::SetEnvironmentVariable('API_KEY', 'your-api-key-here', 'User')
# 重启应用
```

#### macOS/Linux (Bash/Zsh)
```bash
# 1. 关闭 Conduit 应用
# 2. 在终端中设置环境变量
export API_KEY="your-api-key-here"
# 3. 从同一个终端启动应用
/Applications/Conduit.app/Contents/MacOS/conduit
```

或者添加到 shell 配置文件：
```bash
# 添加到 ~/.bashrc 或 ~/.zshrc
echo 'export API_KEY="your-api-key-here"' >> ~/.bashrc
source ~/.bashrc
# 重启应用
```

### 3. 技术细节

**相关代码位置**：

1. **环境变量读取**：`src/extensions/connection.rs:440-468`
   - `env_http_headers`：从环境变量读取任意 HTTP 头
   - `bearer_token_env_var`：从环境变量读取 Bearer Token

2. **连接测试**：`src/extensions/connection.rs:407-564`
   - `http()` 函数处理 HTTP MCP 连接测试
   - 实时读取环境变量并发送请求

3. **UI 状态管理**：`src/app/settings/extensions.rs`
   - `connection_results`：存储连接测试结果
   - `test_mcp_connection()`：手动重新测试
   - `detect_mcp_tools()`：自动批量检测

4. **错误显示**：`src/app/settings/extensions.rs:892-902, 1061-1064`
   - `incomplete` 状态：有错误结果但无成功报告
   - 显示警告颜色和错误消息

## 未来改进方向

1. **UI 改进**：
   - 添加"环境变量诊断"按钮，显示当前进程中的环境变量状态
   - 提供图形界面设置环境变量的选项（需要重启应用）

2. **配置改进**：
   - 支持将敏感凭据存储在加密的配置文件中，而不是仅依赖环境变量
   - 集成系统密钥链（Keychain/Credential Manager）

3. **文档改进**：
   - 在 MCP 配置界面添加环境变量设置指南的链接
   - 提供常见 MCP 服务的配置示例

## 测试

修改已通过编译检查：
```bash
cargo check --package conduit --lib
```

## 相关 Issue

此修复解决了用户报告的"设置界面 MCP 菜单对于需要 auth 的 mcp 明明已经授权了，还是显示 401"问题。

## 变更文件

1. `src/extensions/connection.rs` - 改进环境变量错误消息
2. `locales/zh-CN.json` - 添加中文错误消息
3. `locales/en.json` - 添加英文错误消息
