# Remote Window — Windows (WinUI 3 + Rust) & Android 跨平台远程桌面控制工具

基于 Moonlight 低延迟流控理念重构的跨平台远程桌面与游戏控制工具：原生 **WinUI 3 (Windows App SDK)** 桌面客户端 + **Rust 高性能音视频/网络核心**（`remote_window.dll` / `remote_window.exe`）+ **Android Jetpack Compose 客户端**。

## 核心架构与特性

### 1. Moonlight 风格 UDP v4 传输协议（端口 `33990/UDP`）
- **告别 TCP 队头阻塞与高恢复代价**：全双工单端口 UDP 传输，拥塞发生后不触发内核慢启动重传卡顿，毫秒级步降与快速恢复。
- **P0 鼠标快通道与相对移动冗余**：
  - 鼠标绝对坐标（`MouseAbs`，仅 14 字节包长）与游戏相对位移（`MouseRel`）绕过视频/控制队列立即发送；
  - `MouseRel` 每个数据报冗余携带最近最多 **4 条** `(move_seq, dx, dy)` 增量，单包丢失 0-RTT 自动补偿不卡视角。
- **弱网环境专项优化**：
  - **自适应 XOR 分块前向纠错（FEC）**：丢包 `<1%` 零开销关闭；`1%–5%` 开启 `8:1`、`5%–15%` 开启 `4:1`、`>=15%` 开启 `2:1` 异或冗余分片，单组丢包无需重传直接恢复；
  - **AIMD 拥塞控制 + Frame Abandonment**：客户端每 `250ms` 回传 RTT、丢包千分比、抖动与 `need_keyframe`；发送端分片 Pacing 且一旦编码出更新帧立即丢弃旧帧残余分片，避免排队积压。
- **低中转/公网流量开销优化**：
  - **10 字节紧凑二进制 UDP 包头 + 22 字节视频帧元数据**：替代 Bincode 通用序列化；
  - **Dirty-Rect 脏矩形增量帧**：基于 `32×32` 像素块对比，静止桌面零字节跳过发送，局部变化仅裁剪编码脏区域；
  - **IMA-ADPCM 4:1 立体声压缩**：将 48 kHz 立体声 PCM16（~192 KB/s）压缩至 **~48 KB/s**，单包独立解码、含静音门控零发送。

### 2. 原生 WinUI 3 SDK 前端（Fluent Dark + Mica）
- 位于 [winui/RemoteWindow.WinUI](winui/RemoteWindow.WinUI/)，基于 `.NET 8 + Windows App SDK 1.6` 构建，采用 `MicaBackdrop` 与 Fluent Dark 视觉规范；
- 通过 C FFI（[src/ffi.rs](src/ffi.rs)）直接调用 Rust 核心 `remote_window.dll`，使用 `WriteableBitmap` `PixelBuffer` 零拷贝渲染 BGRA 桌面流；
- 保留独立单文件 `remote_window.exe` 用于命令行 `--host` 无头共享与后备 GUI。

### 3. 全屏单鼠标游戏模式 & 无固定遮挡管理栏
- **消除双鼠标与移出边界失效**：在全屏游戏模式下启用 Win32 `WM_INPUT` Raw Input + `ClipCursor` + `WM_SETCURSOR` 隐藏本机指针，直接发送硬件相对位移 `MOUSEEVENTF_MOVE`，3D 游戏 360° 旋转视角不再撞墙或显示双指针；
- **去除全屏固定悬浮条**：全屏状态下不再常驻顶部提示条或悬浮工具栏，仅在以下时机显示顶部管理栏：
  1. 按下快捷键 **`Ctrl+Alt+Shift+M`** 呼出/收起管理栏（呼出时自动释放鼠标锁定）；
  2. 在非锁鼠（绝对桌面）全屏模式下，将鼠标移至屏幕顶部边缘（`y <= 8px`）自动滑出管理栏。
- 其他快捷键：**`F11`** 切换全屏；**`Ctrl+Alt+Shift+Z`** 切换“游戏相对锁鼠 / 桌面绝对鼠标”；窗口失焦或 `Alt+Tab` 时自动释放 `ClipCursor` 并发送 `ReleaseAllKeys`。

### 4. 安全与扩展能力
- **防窥黑屏与远端锁屏**：被控端全虚拟桌面置顶黑色遮罩（`WDA_EXCLUDEFROMCAPTURE`，`Ctrl+Alt+Shift+U` 本机紧急解除）与一键 `LockWorkStation()`；
- **免密信任设备表**：`32B Challenge + HMAC-SHA256` 首次鉴权后签发 32B 设备信任令牌，设备表后续一键免密直连（支持设置页随时撤销）；
- **会话统计日志**：记录单次会话平均 FPS、丢包率、速率与 RX/TX 总字节数（`%APPDATA%\remote_window\logs\sessions.jsonl`，支持在设置关闭）。

---

## 本地构建与测试

### 1. Rust 核心（`remote_window.dll` & `remote_window.exe`）
```powershell
cargo test
cargo build --release
```

### 2. WinUI 3 桌面客户端（Self-Contained Unpackaged）
```powershell
dotnet publish winui/RemoteWindow.WinUI/RemoteWindow.WinUI.csproj `
  -c Release -r win-x64 --self-contained true `
  -p:WindowsPackageType=None -p:WindowsAppSDKSelfContained=true `
  -o target/winui-publish
```

### 3. Android 客户端（`android/`）
```powershell
gradle -p android :app:testDebugUnitTest :app:assembleDebug :app:assembleRelease --no-daemon
```

> 详细架构、协议与排错指南见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)、[docs/PROTOCOL_AND_ALGORITHMS.md](docs/PROTOCOL_AND_ALGORITHMS.md)、[docs/USAGE_AND_DEBUGGING.md](docs/USAGE_AND_DEBUGGING.md)。
