# Remote Window 使用与调试指南

## 1. 防火墙与端口放行

Protocol v4 使用 **单端口 UDP `33990`**（双向传输握手、输入、控制、音视频流及在线探活），不再依赖 TCP 传输。

若跨设备连接超时，请在**被控端**管理员 PowerShell 放行 UDP 入站端口：
```powershell
New-NetFirewallRule -DisplayName "RemoteWindow UDP 33990" -Direction Inbound -Protocol UDP -LocalPort 33990 -Action Allow
```

## 2. 运行模式与编译

### 2.1 WinUI 3 桌面端（推荐）
- 发布产物目录包含 `RemoteWindow.WinUI.exe` 与同级目录核心库 `remote_window.dll`。
- 启动后顶部导航分为 **主页 / 设备表 / 会话日志 / 设置**，开启“本机共享”即可作为 UDP 被控端。

### 2.2 命令行无头共享与后备 GUI (`remote_window.exe`)
```powershell
# 命令行无界面启动被控端共享
.\remote_window.exe --host --port 33990 --password mypass
```

## 3. 全屏单鼠标与快捷键操作说明

| 快捷键 / 手势 | 功能说明 |
| :--- | :--- |
| **`F11`** | 进入 / 退出全屏模式（全屏无任何固定常驻悬浮条） |
| **`Ctrl + Alt + Shift + M`** | 在全屏下呼出 / 隐藏顶部管理栏（呼出时自动释放本机光标锁定） |
| **`Ctrl + Alt + Shift + Z`** | 切换鼠标模式：**游戏相对锁鼠**（`WM_INPUT` + `ClipCursor` + 隐藏本地指针）↔ **桌面绝对鼠标** |
| **顶部边缘悬停（`y <= 8px`）** | 在桌面绝对鼠标全屏模式下，光标靠近屏幕上边缘自动滑出管理栏 |
| **`Ctrl + Alt + Shift + U`** | 在**被控端本机**紧急退出防窥黑屏遮罩 |
| **`Alt + Tab` / 窗口失焦** | 客户端自动释放 `ClipCursor`、恢复系统光标并向远端发送 `ReleaseAllKeys` |

## 4. 日志、调试与自动化测试

- **运行全部 Rust 单元测试与 UDP v4 弱网端到端测试**（含 `8%` 人为丢包下的 FEC 纠错、ADPCM 音频与免密令牌重连）：
  ```powershell
  cargo test
  ```
- **运行 Android 协议与 FEC 单元测试**：
  ```powershell
  gradle -p android :app:testDebugUnitTest --no-daemon
  ```
- **查看桌面端日志与配置路径**：
  - 配置文件：`%APPDATA%\remote_window\settings.json`
  - 会话统计日志：`%APPDATA%\remote_window\logs\sessions.jsonl`
- **调试运行期日志**：设置环境变量 `RUST_LOG=debug` 后在终端启动 `RemoteWindow.WinUI.exe` 或 `remote_window.exe` 可观测链路分类、AIMD 质量调节与 FEC 恢复统计。
