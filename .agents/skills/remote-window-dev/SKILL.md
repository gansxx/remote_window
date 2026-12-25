---
name: remote-window-dev
description: >-
  Project-specific guide for remote_window: architecture overview (Rust UDP v4 core
  with H.264/OpenH264 inter-frame prediction + Flutter Windows PixelBufferTexture &
  Android MediaCodec SurfaceProducer), performance/flicker/packet-loss diagnostics
  log analysis commands, root-cause triage playbook, and build/test/release checklist.
  Use whenever iterating on remote_window, investigating flicker/jitter/packet loss,
  touching input/long-press/shortcuts, or running builds and releases.
---

# remote_window Development & Diagnostics Guide

## 1. Architecture Quick Reference

| Layer | Location | Key Responsibilities |
| :--- | :--- | :--- |
| **Rust Core (UDP+TCP v4 + H.264)** | `src/` | `protocol.rs` (10B v4 header, `UDP_FLAG_SUPPORT_H264`, XOR FEC, `VideoNack` ARQ, 60ms reassembly grace, 4B LE TCP framing), `codec.rs` (`H264Encoder`/`H264Decoder` via `openh264` + JPEG dirty-rect fallback), `clipboard.rs` (Win32 clipboard + SHA-256 echo suppression + chunking), `host.rs` (dual UDP+TCP listener on same port, depth-1 backpressure frame handoff, 8-frame NACK ring buffer, microsecond shard pacing, `OrderedInputBuffer`), `client.rs` (`DirectUdp`/`DirectTcp` dispatch, strict freeze-hold on loss, 350ms IDR cooldown, P95 decode & render-gap telemetry), `capture/` (DXGI black-frame guard + GDI auto-recovery every 3s), `diagnostics.rs` (`diagnostics.jsonl` rolling ring logger), `ffi.rs` (`rw_client_connect_ex`, clipboard exports, `rw_client_poll_frame_rgba`). |
| **Flutter Shared UI** | `flutter_app/lib/` | `services/remote_bridge.dart` (Windows FFI + Android MethodChannel, UDP/TCP probe & connect, clipboard sync), `services/update_policy.dart` & `github_updater.dart` (GitHub Releases self-updater), `input/remote_input_controller.dart` (single-arena Touch/Trackpad long-press + drag + hold-repeat virtual keys + sticky modifiers), `pages/viewer_page.dart` (`AspectRatio` + `RepaintBoundary`-isolated `Texture`, non-reflow HUD showing UDP/TCP, NACK, freeze-hold, clipboard sync toggle/push), `pages/logs_page.dart` (UDP vs TCP color-coded Session Summary + Flicker/Loss Diagnostic Timeline). |
| **Flutter Windows Native** | `flutter_app/windows/runner/` | `remote_texture_plugin.cpp` (`flutter::PixelBufferTexture` double-buffered RGBA swap with 1x1 dark placeholder, `WM_INPUT` raw mouse, `isRepeat` pass-through, foreground-only `WH_KEYBOARD_LL` system shortcut hook, detached PowerShell self-updater). |
| **Flutter Android Native** | `flutter_app/android/app/src/main/kotlin/com/gansxx/remotewindow/` | `RemoteSessionPlugin.kt` (`TextureRegistry.SurfaceProducer` + low-latency `MediaCodec("video/avc")` with SPS/PPS `csd-0`/`csd-1`, `codec.flush()` on IDR recovery, `INFO_OUTPUT_FORMAT_CHANGED` loop, UDP FEC+NACK & TCP v4 dual transport, `ClipboardManager` sync), `RemoteProtocol.kt`, `AndroidAudioPlayer.kt`, `DiagnosticsStore.kt`, `FileProvider` APK installer. |
| **CI/CD & Versioning** | `scripts/bump-version.mjs`, `.github/workflows/` | Automated semver bumping across `Cargo.toml`, `Cargo.lock`, `flutter_app/pubspec.yaml`, and `flutter_app/android/app/build.gradle.kts`; publishes Windows & Android release assets to GitHub Releases. |

---

## 2. Performance, Flicker & Packet-Loss Logs

### Log Locations

- **Windows**:
  - Rolling diagnostics timeline: `%APPDATA%\remote_window\logs\diagnostics.jsonl` (rotates to `diagnostics.jsonl.1` at 5 MiB)
  - Session summary logs: `%APPDATA%\remote_window\logs\sessions.jsonl`
- **Android**:
  - In-app UI: open **日志 (Logs)** → **闪屏与丢包诊断时间线** (filterable by `全部 / 闪屏告警 / 丢包与FEC / 采集编码 / 输入`).
  - Device files: `/data/data/com.gansxx.remotewindow/files/logs/diagnostics.jsonl` and `sessions.jsonl`
  - Pull via `adb`:
    ```powershell
    adb shell run-as com.gansxx.remotewindow cat files/logs/diagnostics.jsonl > android_diagnostics.jsonl
    adb shell run-as com.gansxx.remotewindow cat files/logs/sessions.jsonl > android_sessions.jsonl
    ```

### Event Schema (`diagnostics.jsonl`)

Each line is a JSON object:
`{ "ts_ms": ..., "category": "flicker|loss|capture|codec|input|perf", "severity": "info|warn|error", "code": "...", "message": "...", "metrics": { ... } }`

Key codes to watch:
- `black_frame_skipped`: DXGI returned an all-black frame immediately after init/recreate and it was filtered out.
- `capture_engine_switch`: DXGI ↔ GDI fallback or recovery transition.
- `flicker_suspect`: Decode queue overflow, H.264 decode error (reset + IDR), mismatched dirty-rect dropped, or active-stream `render_gap_ms > 120`.
- `packet_loss_burst`: Loss rate jumped by more than 5% within 1s.
- `keyframe_storm`: ≥ 3 keyframe/IDR requests within 2s.
- `input_reorder`: Reliable input sequence gap skipped after 40ms timeout.
- `perf_sample`: Periodic 1s telemetry (`fps`, `rtt_ms`, `loss_pct`, `kbps`, `decode_p95_ms`, `render_max_gap_ms`, `codec_mode`, `fec_group_size`).

Key A/B comparison & anti-flicker metrics (`ClientStatus` / HUD):
- `protocol_label`: `UDP v4` (always-on light FEC `1/8`, selective `VideoNack` ARQ, 60ms reassembly grace) vs `TCP v4` (same port `33990`, 32KB framed shards, `TCP_NODELAY`, zero loss).
- `nack_sent_count`: Missing shard fast-retransmit requests sent by UDP client (12ms trigger, 20ms retry, max 2).
- `freeze_hold_count`: Times unrecoverable loss held the last good frame instead of clearing/corrupting/flickering the screen (350ms IDR request cooldown).
- `clipboard_sync_count`: Bidirectional plain-text clipboard sync transfers (64KB max, 960B UTF-8 chunks, SHA-256 anti-echo).

### PowerShell 5.1 Quick Analysis Commands

```powershell
# 1. Inspect recent diagnostic events grouped by category and code
$diagPath = "$env:APPDATA\remote_window\logs\diagnostics.jsonl"
$events = Get-Content $diagPath | Where-Object { $_.Trim() -ne "" } | ForEach-Object { $_ | ConvertFrom-Json }
$events | Group-Object category, code | Sort-Object Count -Descending | Format-Table Count, Name -AutoSize

# 2. Show worst flicker / packet loss / keyframe storm / capture switch events
$events | Where-Object { $_.code -in @("flicker_suspect","black_frame_skipped","packet_loss_burst","keyframe_storm","capture_engine_switch","input_reorder") } |
  Select-Object -Last 30 ts_ms, severity, code, message | Format-Table -Wrap

# 3. Extract top 10 highest render_gap_ms and decode_p95_ms samples
$events | Where-Object { $_.metrics.render_gap_ms -ne $null -or $_.metrics.decode_p95_ms -ne $null } |
  Sort-Object { [double]($_.metrics.render_gap_ms + $_.metrics.render_max_gap_ms) } -Descending |
  Select-Object -First 10 ts_ms, code, @{N='gap_ms';E={$_.metrics.render_gap_ms}}, @{N='max_gap_ms';E={$_.metrics.render_max_gap_ms}}, @{N='dec_p95';E={$_.metrics.decode_p95_ms}}, @{N='loss_pct';E={$_.metrics.loss_pct}} |
  Format-Table -AutoSize

# 4. Inspect recent session summaries (codec, flicker counts, storms, DXGI/GDI)
$sessPath = "$env:APPDATA\remote_window\logs\sessions.jsonl"
Get-Content $sessPath | Where-Object { $_.Trim() -ne "" } | Select-Object -Last 10 | ForEach-Object { $_ | ConvertFrom-Json } |
  Select-Object host_name, codec_mode, avg_fps, avg_loss_pct, flicker_event_count, black_frame_skipped_count, keyframe_storm_count, dxgi_recreate_count, gdi_fallback_count, decode_p95_ms, render_max_gap_ms |
  Format-Table -AutoSize
```

---

## 3. Root-Cause Triage Matrix

| Symptom in Logs | Likely Root Cause | Actionable Fix Area |
| :--- | :--- | :--- |
| High `black_frame_skipped` + `capture_engine_switch` (`to: gdi`) | Host UAC/lock/fullscreen switch destabilizing DXGI | Check `src/capture/dxgi.rs` guard count and `src/capture/mod.rs` 3s DXGI retry interval; verify `CAPTUREBLT` remains removed in `src/capture/gdi.rs`. |
| High `packet_loss_burst` + `keyframe_storm` | Large IDR bursts saturating Wi-Fi / UDP socket buffers | Inspect `writer_task` microsecond pacing in `src/host.rs`, H.264 target bitrate ceiling in `src/codec.rs`, and XOR FEC thresholds in `AdaptiveController`. |
| High `flicker_suspect` (`reason: queue_overflow` or `h264_decode_error`) | Client decode CPU bottleneck or corrupted inter-frame chain | Lower default scale/FPS, check Android `MediaCodec` `KEY_LOW_LATENCY` path in `RemoteSessionPlugin.kt`, inspect `decode_p95_ms`. |
| High `render_max_gap_ms` with low `loss_pct` & low `decode_p95_ms` | UI/texture thread contention or rebuilds | Confirm `Texture` stays inside `RepaintBoundary`, HUD uses `ValueNotifier` (never rebuilds `ViewerPage` at 30fps), and double-buffer swap only fires after full frame write. |
| `input_reorder` or stuck keys after long-press | Out-of-order reliable input or missed focus-loss cleanup | Check `OrderedInputBuffer` timeout (40ms) in `src/host.rs`, Windows `WM_KILLFOCUS`/`WH_KEYBOARD_LL` teardown in `remote_texture_plugin.cpp`, and Android single ordered TX channel. |

---

## 4. Iteration, Build & Verification Workflow

Use `;` (not `&&`) in Windows PowerShell 5.1.

```powershell
# Rust core tests (includes H.264 roundtrip, OrderedInputBuffer, diagnostics, 8% loss E2E)
cargo test
cargo build --release

# Flutter tooling (if flutter is not yet on PATH)
$env:Path = "G:\dev-tools\flutter\bin;" + $env:Path
cd flutter_app
flutter analyze
flutter test
flutter build windows --release
flutter build apk --debug

# Version bump dry-run
cd ..
node scripts/bump-version.mjs --dry-run
```

### Architecture Red Lines
1. **Never overwrite a displayed frame buffer directly** — Windows must swap `front_buf_`/`back_buf_` under lock only after full copy; Android must render `MediaCodec` directly to `SurfaceProducer`'s `Surface`.
2. **Never advance H.264 or dirty-rect reference state before the frame is handed off for sending** — keep the bounded depth-1 backpressure handoff in `src/host.rs`.
3. **Never drop `isRepeat` / `KeyRepeatEvent` for remote keys** — only debounce local escape hotkeys (`F11`, `Ctrl+Alt+Shift+M`, `Ctrl+Alt+Shift+Z`).
4. **Always pair transport/codec/capture changes with structured `diagnostics.jsonl` events** so future flicker and packet-loss regressions stay measurable.
5. **Never embed secrets or PATs in apps** — in-app updates query public GitHub Releases unauthenticated and enforce HTTPS trusted hosts + SHA-256 verification on every redirect hop.
