# Remote Window 整体软件架构（UDP v4 + WinUI 3 + Android）

## 1. 分层架构图

```mermaid
flowchart TB
    subgraph UI["表现层（前端）"]
        WinUI["WinUI 3 Desktop App\n(.NET 8 + Windows App SDK 1.6)\nMica / WriteableBitmap / WM_INPUT"]
        FallbackUI["Rust Fallback GUI / Headless CLI\n(egui / remote_window.exe --host)"]
        AndroidUI["Android Jetpack Compose App\n(Material 3 / DatagramSocket / AudioTrack)"]
    end

    subgraph FFI["跨语言接口层"]
        CABI["src/ffi.rs (C ABI / JSON DTO + BGRA Zero-Copy Poll)"]
    end

    subgraph Core["Rust 核心引擎 (remote_window.dll / libremote_window)"]
        Host["Host 会话引擎 (src/host.rs)\nCapture + Dirty-Rect + ADPCM + Adaptive AIMD + Pacer"]
        Client["Client 会话引擎 (src/client.rs)\nP0 MouseFast + ARQ + FEC Reassembler + Canvas"]
        Proto["UDP v4 线协议与 FEC (src/protocol.rs)\n10B Header + 0x0..0xD + XOR Block FEC"]
        Sec["鉴权/防窥/配置/日志\nauth.rs · privacy.rs · settings.rs · session_log.rs"]
    end

    subgraph OS["Windows 系统底层 API"]
        Cap["DXGI Desktop Duplication -> GDI BitBlt 回退"]
        Aud["WASAPI Shared-Mode Loopback -> Stereo IMA-ADPCM"]
        Inp["SendInput (MOUSEEVENTF_MOVE 绝对/相对) + ClipCursor"]
    end

    WinUI --> CABI
    CABI --> Host
    CABI --> Client
    FallbackUI --> Host
    FallbackUI --> Client
    Host --> Proto
    Client --> Proto
    AndroidUI -. "UDP 33990 (Binary v4)" .-> Proto
    Host --> Cap
    Host --> Aud
    Host --> Inp
    Host --> Sec
    Client --> Sec
```

## 2. 模块职责

- **WinUI 3 前端 (`winui/RemoteWindow.WinUI/`)**：
  - `MainWindow`：承载 `MicaBackdrop` 与顶部 `NavigationView`（主页、设备表、会话日志、设置），全屏控屏时隐藏外壳切换到 `ViewerPage`。
  - `Native/RustCoreInterop.cs`：通过 P/Invoke 调用 `remote_window.dll` 导出函数并解析 JSON DTO；视频帧通过 `IBufferByteAccess` 直接写入 `WriteableBitmap.PixelBuffer`。
  - `Native/FullscreenMouseController.cs`：利用 `SetWindowSubclass` 拦截 `WM_INPUT`（`RAWMOUSE`）、`WM_SETCURSOR`（隐藏本地光标）、`ClipCursor`（限制光标不越出窗口）及 `WM_ACTIVATE`/`WM_KILLFOCUS` 失焦安全释放。
- **Rust 网络与编解码核心 (`src/`)**：
  - `protocol.rs`：定义 UDP v4 二进制报文（`0x0..=0xD`）、视频分片包头及 XOR 分组纠错重组器 `FrameReassembler`。
  - `codec.rs`：实现 `32×32` 块脏矩形检测（`compute_dirty_rect`）、局部 JPEG 编码、客户端画布合成及直出 BGRA 解码。
  - `audio/adpcm.rs`：纯 Rust 立体声 IMA-ADPCM 4:1 编解码器（包内携带预测器状态，支持丢包无累积失真）。
  - `host.rs` / `client.rs`：负责单端口 UDP 会话管理、优先级调度与弱网 AIMD 反馈闭环。
- **Android 原生端 (`android/`)**：
  - `RemoteProtocol.kt` 与 `RemoteClientSession.kt` 与 Rust 端共用完全一致的 UDP v4 小端字节序格式、XOR FEC 恢复器与 IMA-ADPCM 解码器。
