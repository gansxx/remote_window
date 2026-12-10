# Remote Window — 整体架构、核心算法与使用调试指南

> 纯 Rust 编写的 Windows 原生单文件远程桌面控制工具（控制端 + 被控端合一），支持实时画面、WASAPI 音频回环传输、键鼠注入、链路与丢包率监控、设备表管理及启动自动开启远端访问。

---

## 一、整体软件架构

### 1.1 总体分层与模块拓扑

`remote_window` 采用**“控制端 + 被控端合一”**的单体双角色架构，核心业务与网络/编解码引擎完全异步解耦，自底向上分为五层：

```text
+-----------------------------------------------------------------------+
|  UI 交互与入口层 (src/main.rs, src/ui/)                                |
|  ├─ 顶部导航: 主页 (home.rs) | 设备表 (devices.rs) | 设置 (settings_view.rs)
|  ├─ 远程控屏视图 (viewer.rs): 画面渲染、链路/丢包/音频状态、参数热调节      |
|  └─ 持久化配置 (src/settings.rs): %APPDATA%\remote_window\settings.json |
+-----------------------------------------------------------------------+
|  会话编排与状态机层 (src/host.rs, src/client.rs)                        |
|  ├─ HostHandle: 单活跃会话锁、Challenge-Response 鉴权、音视频采集线程编排 |
|  └─ ClientHandle: 1-Slot JPEG 解码线程、丢包/RTT 统计、AudioPlayer 播放  |
+-----------------------------------------------------------------------+
|  协议与安全层 (src/protocol.rs, src/auth.rs)                           |
|  ├─ 协议 v2: 4B 大端长度前缀 + bincode 序列化 (Video/Audio/Input/Ping) |
|  └─ 鉴权: 32B OsRng Challenge + HMAC-SHA256 常量时间校验               |
+-----------------------------------------------------------------------+
|  传输抽象层 (src/transport/)                                           |
|  ├─ SessionStream + LinkInfo (Local/Peer IP + 链路类型自动识别)         |
|  ├─ direct.rs: DirectTcpConnector / DirectTcpListener + GetIpAddrTable |
|  └─ relay.rs: RelayConnector / RelayListener (预留公网中继握手接口)      |
+-----------------------------------------------------------------------+
|  Windows 原生媒体与输入引擎层 (src/capture/, src/codec.rs, src/audio/, src/input.rs)
|  ├─ 抓屏: AutoCapturer (DXGI 桌面复制 -> GDI BitBlt 自动回退)           |
|  ├─ 图像: 定点双线性下采样 + pure-Rust JPEG 编解码 (jpeg-encoder/zune-jpeg)|
|  ├─ 音频: WASAPI Shared-Mode Loopback 抓音 -> PCM 重采样 -> WASAPI 播放 |
|  └─ 输入: Win32 SendInput 绝对坐标鼠标 + 扫描码/扩展键位跟踪注入          |
+-----------------------------------------------------------------------+
```

### 1.2 核心线程模型与背压控制（Anti-Bloat）

远程桌面最常见的卡顿来源于“网络发送慢”或“解码慢”导致的旧帧堆积。`remote_window` 在发送端和接收端均采用**单槽最新帧（1-Slot Drop-Oldest）**设计：

- **被控端（Host）四并发单元**：
  1. `tokio` Accept / Reader 协程：负责握手鉴权、接收 `UpdateConfig`、`InputEvent`（实时注入 `InputInjector`）及 `Ping` 心跳回复。
  2. `host-capture-encode` 专用 OS 线程：按 `target_fps` 节奏抓取桌面帧并编码为 JPEG，写入 `tokio::sync::watch` 单槽通道；若网络未及时取走上一帧，新帧直接覆盖旧帧，彻底消除视频发送队列积压。
  3. `host-audio-capture` 专用 OS 线程：初始化 COM MTA 与 WASAPI Loopback，每 ~20ms 捕获一段渲染音频，通过有界 `mpsc::channel(8)` 发送（溢出时 `try_send` 丢弃）。
  4. `tokio` Writer 协程（`tokio::select! { biased; }`）：按 **`Pong` 控制回复 > `AudioFrame` 音频包 > `VideoFrame` 视频帧** 的严格优先级写入 TCP 套接字，确保声音与心跳不被大体积视频帧饿死。

- **控制端（Client）三并发单元**：
  1. `tokio` Reader / Writer 协程：每 2 秒发送带递增序号 `seq` 的 `Ping`，接收 `VideoFrame` 投递到单槽 `Condvar` 缓冲区，接收 `AudioFrame` 推入 `AudioPlayer` 有界队列，计算 RTT 与丢包率。
  2. `client-jpeg-decode` 专用 OS 线程：从单槽 `Condvar` 取出最新未解码 JPEG，调用 `zune-jpeg` 解码为 `egui::ColorImage` 并触发 `ctx.request_repaint()`。
  3. `client-audio-player` 专用 OS 线程：从 `sync_channel(8)` 读取远端音频，重采样适配本机播放设备混音格式后写入 WASAPI Render 缓冲区。

### 1.3 配置文件与设备表持久化

配置保存于 `%APPDATA%\remote_window\settings.json`（由 `src/settings.rs` 管理）：
- `auto_start_host`：是否在 GUI 启动时自动拉起本机共享监听。
- `host_port` / `remember_host_password` / `host_password`：默认端口与密码策略。
- `audio_enabled`：默认是否开启声音传输。
- `devices`：设备表记录（设备名称、`IP:端口`、链路模式、可选保存密码、备注、最近分辨率与最近连接时间）；每次主页成功建立连接会自动调用 `upsert_recent_device` 收录更新。

---

## 二、使用的相关算法与关键机制

### 2.1 密码学安全鉴权算法（Challenge-Response + Constant-Time MAC）

- **随机挑战生成**：服务端为每次连接调用 `OsRng` 生成 32 字节密码学随机 `nonce`，密码本身永不以明文或固定哈希在网络传输。
- **消息认证计算**：客户端与服务端分别计算 `HMAC-SHA256(key = password_utf8, data = nonce)`。
- **防时序侧信道校验**：服务端通过 `hmac::Mac::verify_slice` 执行常量时间字节比对；密码错误时强制退避 300ms 后关闭连接，防止高速暴力枚举。
- **可读随机密码生成**：`generate_access_password` 从剔除易混淆字符（`0 / O / 1 / I / l`）的 57 字符表中均匀采样生成 6 位访问码。

### 2.2 图像下采样与编解码算法

- **16.16 定点双线性下采样（`src/codec.rs::downscale_bgra`）**：
  - 当缩放比例设为 `75%` 或 `50%` 时，采用 16.16 定点数双线性插值算法在 BGRA 空间内直接完成缩放到目标宽高 `(dst_w, dst_h)`：
    - 步进率：`scale_x = (src_w << 16) / dst_w`，`scale_y = (src_h << 16) / dst_h`；
    - 对目标像素周围 4 个源像素 `(x0, y0), (x1, y0), (x0, y1), (x1, y1)` 计算双线性权重 `w00..w11`，全程整数移位无浮点分支开销。
  - 当缩放为 `100%` 时直接**零拷贝**将原始 BGRA 切片送入 `jpeg-encoder`（`ColorType::Bgra`），避免不必要的通道重排与内存拷贝。
- **静态桌面配置热刷新**：`run_capture_loop` 缓存最近一次采集帧 `last_frame`；当桌面完全静止（DXGI 返回 `NoChange`）且用户调节了画质或缩放滑块时，立即使用新参数重编码缓存帧并下发，保证参数即时生效。

### 2.3 音频捕获、静音门限与线性重采样算法

- **格式归一化（`src/audio/mod.rs`）**：
  - WASAPI 默认混音格式通常为 32-bit IEEE Float（或 `WAVE_FORMAT_EXTENSIBLE` 封装的多声道 Float/PCM）。
  - 捕获端统一将其转换为 **双声道 16-bit 有符号小端 PCM（Stereo `i16` LE）**：单声道复制为 L/R，多声道（5.1/7.1）按奇偶声道混缩为 L/R 并限幅 `[-1.0, 1.0]`。
- **静音门限检测（Silence Gate）**：
  - 遍历样本判断最大绝对幅值是否 `<= 8`（`is_near_silent_pcm_i16_le`）；若远端无声音输出，直接跳过网络发送，静音期间零音频带宽消耗。
- **动态线性插值重采样（`resample_stereo_i16_to_f32` / `to_i16`）**：
  - 当被控端采样率（如 `48000 Hz`）与控制端播放设备默认混音采样率（如 `44100 Hz`）不同，或输出设备声道数不同时，控制端实时按比率 `pos = o * in_rate / out_rate` 做线性插值重采样，同时将播放缓冲队列上限限制在约 `330 ms`，防止网络抖动后声音延迟持续累积。

### 2.4 端到端丢包率（Loss Rate）与网络链路识别算法

- **丢包率计算（`src/client.rs`）**：
  - **帧序号连续性统计**：被控端为每个编码视频帧分配严格单调递增序号 `seq`。控制端每秒统计窗口内收到的解码帧数 `frames_in_win` 与窗口跨越的最大序号差 `expected_delta = win_max_seq - prev_win_last_seq`，则端到端丢帧率（含拥塞/解码单槽丢弃）为：
    $$\text{loss\_pct} = \frac{\max(0,\ \text{expected\_delta} - \text{frames\_in\_win})}{\text{expected\_delta}} \times 100\%$$
  - **心跳超时兜底**：每个 `Ping { seq, timestamp_ms }` 发出后记录时间戳，超过 3 秒未收到对应 `Pong { seq }` 计入心跳丢包率，与视频丢帧率取最大值展示在界面中（绿色 `<2%`，黄色 `2–10%`，红色 `>10%`）。
- **多网卡优先级与链路分类（`src/transport/`）**：
  - 本机 IP 发现调用 Win32 `GetIpAddrTable` 枚举所有活动非回环/非链路本地 IPv4，按 `192.168.x.x` → `10.x.x.x` → `172.16–31.x.x` → `100.64–127.x.x` 排序，避免虚拟网卡 IP 掩盖真实局域网 IP。
  - 会话建立后依据对端地址自动识别：`Loopback (127.0.0.1)`、`Tailscale / 虚拟专网 (100.64.0.0/10)`、`局域网直连 (RFC1918)`、`公网直连` 或 `公网中继 (Relay)`。

### 2.5 屏幕坐标映射与防卡键状态机（`src/input.rs`）

- 鼠标位置在控制端图像显示区域内归一化至 `[0.0, 1.0]`，移动事件节流至约 `80 Hz`（点击立即发送）；被控端按 `0..=65535` 映射到 `SendInput(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE)`，并在启动时开启 `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` 确保高 DPI 下零像素偏移。
- 键盘事件通过 `MapVirtualKeyW(..., MAPVK_VK_TO_VSC)` 补全扫描码，为方向键、`Win`、功能编辑键、右 `Ctrl/Alt` 等自动附加 `KEYEVENTF_EXTENDEDKEY`；服务端维护 `pressed_vks` 与 `pressed_mouse` 集合，窗口失焦或断开连接时自动释放所有按键。

---

## 三、使用与调试方法

### 3.1 编译与运行

```powershell
# 1. 全量检查与自动化测试（含音频 DSP、协议、编解码与端到端会话测试）
cargo check --all-targets
cargo test

# 2. 编译 Release 单文件可执行程序
cargo build --release
# 产物路径: target\release\remote_window.exe

# 3. 启动图形界面
.\target\release\remote_window.exe

# 4. 无界面命令行被控端模式（适合远程 SSH 拉起或后台托管）
.\target\release\remote_window.exe --host --port 33990 --password YourPassword
```

### 3.2 日常操作流程

1. **开启开机/启动默认远端访问**：进入顶部 **设置** 菜单，勾选 **“启动时默认打开远端访问”**，设置固定端口（默认 `33990`）与固定密码；保存后下次启动 `remote_window.exe` 会自动在后台监听。
2. **使用设备表管理主机**：进入 **设备表** 菜单，点击 **刷新在线状态** 可对已保存设备并发执行 1.5s TCP 端口探测并显示延迟，点击 **连接** 即可一键发起控制。
3. **控制端实时观测与声音开关**：连接后在顶部两行工具栏可实时查看 **当前链路类型（悬停可看本地/对端 IP:Port）**、**FPS / RTT / 带宽 / 丢包率**，并可随时调节画质、帧率、缩放比例与 **声音** 开关。

### 3.3 常见问题排查与调试方法

| 现象 / 报错 | 根因定位 | 排查与解决方法 |
| :--- | :--- | :--- |
| **`os error 10060`（连接超时）** | 1. 被控端打开了 GUI 但尚未点击 **开启本机共享**（或未启用启动默认开启）；<br>2. 被控端 Windows 防火墙（尤其处于 Public 公用网络配置文件时）静默丢弃了未放行端口的 SYN 包。 | 1. 在被控端执行 `netstat -ano \| findstr 33990` 确认存在 `LISTENING`；<br>2. 在被控端管理员 PowerShell 放行规则：<br>`New-NetFirewallRule -DisplayName "Remote Window 33990" -Direction Inbound -Protocol TCP -LocalPort 33990 -Action Allow`<br>3. 临时调试可通过 SSH 隧道绕过防火墙：`ssh -N -L 33990:127.0.0.1:33990 user@target`，控制端连 `127.0.0.1:33990`。 |
| **SSH 下启动 `--host` 抓屏提示 `E_ACCESSDENIED (0x80070005)`** | OpenSSH 会话运行在 Windows **Session 0**，没有桌面图形权限；或被控端处于锁屏（`Winlogon`）状态。 | 解锁桌面后，使用交互式任务将进程拉起在控制台 Session 1：<br>`schtasks /Create /TN RWHost /TR "C:\path\remote_window.exe --host --port 33990 --password pass" /SC ONCE /ST 23:59 /IT /F`<br>`schtasks /Run /TN RWHost` |
| **没有声音输出** | 1. 被控端未播放任何音频（静音门限自动抑制发包）；<br>2. 工具栏/设置中未勾选声音；<br>3. 被控端无默认音频渲染设备（Loopback 需存在至少一个可用播放设备）。 | 开启 `$env:RUST_LOG="info"` 启动程序查看日志中是否打印 `WASAPI loopback audio capture started` 与 `WASAPI audio playback initialized`；在被控端播放音乐或测试提示音，观察控制端工具栏是否出现 `音频 XX KB/s`。 |
| **开启日志与探针压测** | 需要定位握手、抓屏引擎切换（DXGI/GDI）或帧率波动问题。 | 设置环境变量 `$env:RUST_LOG="debug"` 后从命令行运行 `remote_window.exe`；或使用项目自带探针测试链路：`cargo run --release --example lan_test_probe -- --addr 192.168.31.2:33990 --password <PW> --out-dir .\probe_out`。 |
