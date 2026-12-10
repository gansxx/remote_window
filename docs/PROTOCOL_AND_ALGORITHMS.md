# UDP v4 协议规范与核心弱网优化算法

## 1. UDP v4 协议报文结构

所有 UDP 数据报统一以 **10 字节小端（Little-Endian）二进制包头** 开头，单分片载荷上限 `1140 B`（确保整包 `<= 1200 B`，在 PPPoE/VPN/Tailscale/中继隧道下不发生 IP 分片）：

| 偏移 | 长度 | 字段 | 说明 |
| :--- | :--- | :--- | :--- |
| `0` | `1B` | `ver_type` | 高 4 位为版本号 `4`，低 4 位为消息类型 `0x0..=0xD` |
| `1` | `1B` | `flags` | 标志位（预留） |
| `2..6` | `4B` | `session_id` | 握手阶段分配的 32 位会话 ID |
| `6..10` | `4B` | `seq` | 频道内单调递增序号（`VideoShard` 下为 `frame_seq`） |

### 报文类型与调度优先级

| Type ID | 名称 | 优先级 | 传输机制 | 说明 |
| :--- | :--- | :--- | :--- | :--- |
| `0x0..0x3` | `AuthHello / Challenge / Response / Result` | 握手 | 300ms 超时重传 | 支持 `probe_only` 在线 RTT 探测及密码/免密令牌 HMAC 鉴权 |
| `0x4` | `MouseAbs` | **P0** | 覆盖队列立即发送 | 14B 整包，`u16` 归一化坐标 `[0, 65535]` |
| `0x5` | `MouseRel` | **P0** | 微批合算 + 最近 4 增量冗余 | 19–43B 携带 `(move_seq, dx, dy)`，丢单包 0-RTT 自动补偿 |
| `0x6` | `InputReliable` | **P1** | ARQ（25ms 重传，最多 6 次） | 鼠标按键、滚轮、键盘按键、`ReleaseAllKeys` |
| `0x7` | `Ack` | **P1** | 立即发送 + 32 位滑动位图 | `channel` 区分输入/控制，`ack_seq + ack_mask` 批量确认 |
| `0x8..0xA` | `Control / Ping / Pong` | **P1** | ARQ / 1s RTT 探测 | 动态参数、防窥黑屏、远端锁屏、`RequestKeyframe` |
| `0xB` | `Feedback` | **P1** | 250ms 周期 + 关键帧触发即发 | 回传 RTT、丢包千分比、抖动、接收速率、`need_keyframe` |
| `0xC` | `AudioPacket` | **P2** | 非阻塞单包投递 | 6B 状态头 + 4:1 IMA-ADPCM 立体声（每 20ms 约 965B） |
| `0xD` | `VideoShard` | **P3** | Pacing 发射 + 新帧丢弃旧帧 | 携带帧内 `shard_idx / data_shards / parity_shards / fec_group_size` |

---

## 2. 弱网与低流量核心算法

### 2.1 自适应 XOR 分块前向纠错（FEC）
- 根据 `Feedback` 中的 `loss_permille` 动态切换分块组大小 `fec_group_size`：
  - `loss < 1.0%`：`0`（关闭 FEC，0% 带宽冗余）
  - `1.0% <= loss < 5.0%`：`8`（每 8 个数据分片生成 1 个 XOR 校验分片，开销 12.5%）
  - `5.0% <= loss < 15.0%`：`4`（每 4 个生成 1 个校验分片，开销 25%）
  - `loss >= 15.0%`：`2`（每 2 个生成 1 个校验分片，可抗高频突发丢包）
- `FrameReassembler` 在任意一组恰好缺失 1 个分片时直接异或还原，**0 RTT 完成纠错**，无需等待 ARQ 重传；若某旧帧未集齐而更新帧已经完成，立即触发 **Frame Abandonment** 丢弃旧帧并置位 `need_keyframe`。

### 2.2 AIMD 拥塞控制与快速恢复
- 不同于 TCP 丢包后阻塞队头并将 `cwnd` 减半再缓慢爬坡，本协议基于客户端真实 `rtt_ms`（对比基线最小 RTT）与 `loss_permille`：
  - **拥塞信号**（`loss >= 3%` 或 `rtt > baseline * 2 + 45ms`）：单步降低 `effective_quality`（每次 -10，下限 28），若 `loss >= 10%` 同步限制 FPS；
  - **网络恢复**（`loss < 1%` 持续 1s）：以 `+8/s` 步长迅速回升至用户设定画质并恢复目标 FPS；
  - **发送端分片 Pacing**：每连发 4 个分片微暂停 `250us` 并允许 `P1 控制/Ack` 与 `P2 音频` 随时抢占发送权。

### 2.3 Dirty-Rect 脏矩形增量编码 & IMA-ADPCM 4:1
- **视频增量编码**：每帧先以 `32×32` 网格对比前后两帧 scaled BGRA，噪声阈值 `|ΔRGB| <= 3` 过滤采集抖动；
  - 无变化帧直接跳过（0 字节）；
  - 变化面积 `< 55%` 时仅裁剪外接脏矩形并压缩 JPEG（前带 22 字节帧头）；客户端在持久 BGRA 画布上进行局部合成；每 120 帧或收到 `need_keyframe` 时发全帧关键帧防漂移。
- **音频 4:1 压缩**：WASAPI 捕获立体声经 `is_near_silent_pcm_i16_le` 静音门控跳过静默片段；有声片段采用分包独立的立体声 IMA-ADPCM（每包 6 字节初始预测器与步长索引 + 每样本帧 1 字节半字节对），`48kHz 20ms`（原 3840B）压至 `965B` 单 UDP 包。
