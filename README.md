# Remote Window — Windows & Android 跨平台远程桌面控制工具

纯 Rust 编写的 Windows 原生单文件远程桌面控制工具（控制端 + 被控端合一），配套原生 Android Jetpack Compose 客户端，支持高清低延迟画面、WASAPI 实时音频传输、防窥黑屏、免密设备表、会话流量日志及 GitHub Actions 自动打包发布。

## 核心特性

- **Windows 控制端与被控端合一**：单文件 `remote_window.exe`，现代深色 Slate UI（主页 / 设备表 / 会话日志 / 设置）。
- **Android 原生客户端（`android/`）**：Material 3 + Jetpack Compose，支持触控单击/长按右键/拖拽、沉浸全屏、浮动控制栏、虚拟键盘、声音播放、免密设备表与会话日志。
- **高效抓屏与兼容回退**：DXGI Desktop Duplication 桌面复制（含 GDI `BitBlt` 自动回退），支持画质（20–95）、帧率（5–60 FPS）、缩放（50% / 75% / 100%）热切换与 `F11` 全屏自动隐藏工具栏。
- **实时音频传输**：Windows WASAPI Shared-Mode Loopback 捕获 + 静音门控 + 线性插值重采样（Windows 播放 / Android `AudioTrack`）。
- **远端防窥黑屏与锁屏**：
  - **防窥黑屏**：被控端激活全虚拟桌面置顶黑色遮罩并启用 `WDA_EXCLUDEFROMCAPTURE`，物理旁观者仅见黑屏提示，远端控屏画面完全正常；支持本地 `Ctrl+Alt+Shift+U` 紧急解除。
  - **锁定远端**：一键调用 `LockWorkStation()` 锁定远端 Windows 会话。
- **免密信任设备表**：首次通过 32B Challenge + `HMAC-SHA256` 密码验证后自动签发 32B 设备信任令牌，后续从设备表直接免密连接（可在设置中随时撤销信任）。
- **网络监控与会话日志**：实时显示链路类型、RTT 延迟、FPS、丢包率（Loss%）与下行/上传字节数；会话结束后自动汇总记录（可在设置中关闭）。
- **传输抽象（预留公网中继）**：`src/transport/` 支持局域网直连（`GetIpAddrTable` 自动优先物理网卡 IP）并预留公网中继扩展接口。

## 本地编译与测试

### Windows 端

```powershell
# 运行单元测试与端到端会话测试（含协议、音视频与免密令牌验证）
cargo test

# 编译 Release 单文件可执行程序
cargo build --release

# 启动图形界面 / 命令行无界面被控端
.\target\release\remote_window.exe
.\target\release\remote_window.exe --host --port 33990 --password mypass
```

### Android 端

```powershell
# 运行 Android 协议单元测试与构建 Debug / Release APK
gradle -p android :app:testDebugUnitTest :app:assembleDebug :app:assembleRelease --no-daemon
```

## GitHub Actions 自动发布

仓库内包含 [.github/workflows/release.yml](.github/workflows/release.yml)：每次推送到 `main` 或手动触发 `workflow_dispatch` 时，自动计算递增 Patch 版本号，并行编译 Windows `remote_window-vX.Y.Z-windows-x86_64.exe` 与 Android `remote_window-vX.Y.Z-android-release.apk`（及 `debug.apk`），创建 Tag 并发布到 GitHub Releases。
