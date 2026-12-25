import 'dart:async';
import 'dart:io';

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../input/remote_input_controller.dart';
import '../services/models.dart';
import '../services/remote_bridge.dart';
import 'home_page.dart';

class _BridgeInputSink implements RemoteInputSink {
  _BridgeInputSink(this.bridge);
  final RemoteBridge bridge;

  @override
  void sendMouseAbs(double x, double y) => bridge.sendMouseAbs(x, y);

  @override
  void sendMouseRel(int dx, int dy) => bridge.sendMouseRel(dx, dy);

  @override
  void sendMouseBtn(int button, bool pressed) => bridge.sendMouseBtn(button, pressed);

  @override
  void sendMouseWheel(double dx, double dy) => bridge.sendMouseWheel(dx, dy);

  @override
  void sendKey(int vk, bool pressed) => bridge.sendKey(vk, pressed);

  @override
  void releaseAllKeys() => bridge.releaseAllKeys();
}

/// Virtual key button that sends KeyDown immediately, repeats every 55ms after 380ms hold,
/// and sends KeyUp on release/cancel (true long-press support).
class HoldRepeatKeyButton extends StatefulWidget {
  const HoldRepeatKeyButton({
    super.key,
    required this.label,
    required this.vk,
    required this.onKey,
  });

  final String label;
  final int vk;
  final void Function(int vk, bool pressed) onKey;

  @override
  State<HoldRepeatKeyButton> createState() => _HoldRepeatKeyButtonState();
}

class _HoldRepeatKeyButtonState extends State<HoldRepeatKeyButton> {
  Timer? _initialTimer;
  Timer? _repeatTimer;
  bool _down = false;

  void _press() {
    if (_down) return;
    setState(() => _down = true);
    widget.onKey(widget.vk, true);
    _initialTimer = Timer(const Duration(milliseconds: 380), () {
      _repeatTimer = Timer.periodic(const Duration(milliseconds: 55), (_) {
        if (_down) widget.onKey(widget.vk, true);
      });
    });
  }

  void _release() {
    _initialTimer?.cancel();
    _repeatTimer?.cancel();
    _initialTimer = null;
    _repeatTimer = null;
    if (_down) {
      setState(() => _down = false);
      widget.onKey(widget.vk, false);
    }
  }

  @override
  void dispose() {
    _release();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Listener(
      onPointerDown: (_) => _press(),
      onPointerUp: (_) => _release(),
      onPointerCancel: (_) => _release(),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
        decoration: BoxDecoration(
          color: _down ? kAccentBlue : const Color(0xFF1E293B),
          borderRadius: BorderRadius.circular(6),
          border: Border.all(color: Colors.white24),
        ),
        child: Text(widget.label, style: const TextStyle(fontSize: 12, color: Colors.white)),
      ),
    );
  }
}

class ViewerPage extends StatefulWidget {
  const ViewerPage({
    super.key,
    required this.args,
    required this.onDisconnect,
  });

  final ConnectArgs args;
  final void Function(String? error) onDisconnect;

  @override
  State<ViewerPage> createState() => _ViewerPageState();
}

class _ViewerPageState extends State<ViewerPage> with WidgetsBindingObserver {
  final _bridge = RemoteBridge.instance;
  final ValueNotifier<ClientStatus> _statusNotifier = ValueNotifier(const ClientStatus());
  final ValueNotifier<double> _aspectNotifier = ValueNotifier(16.0 / 9.0);
  final ValueNotifier<Offset?> _longPressRing = ValueNotifier(null);
  final FocusNode _focusNode = FocusNode();

  late final RemoteInputController _input;
  late StreamConfig _cfg;
  Timer? _statusTimer;
  int _textureId = -1;
  bool _showHud = true;
  bool _showShortcutBar = false;
  bool _isFullscreen = false;
  final bool _controlEnabled = true;
  bool _kbHookEnabled = false;
  bool _relativeMouseMode = true;
  bool _clipboardSyncEnabled = true;
  bool _recordedDevice = false;
  bool _finished = false;
  final GlobalKey _textureKey = GlobalKey();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _cfg = widget.args.config;
    _clipboardSyncEnabled = widget.args.clipboardSyncEnabled;
    _input = RemoteInputController(
      sink: _BridgeInputSink(_bridge),
      onLongPressVisual: (pos) => _longPressRing.value = pos,
      onHaptic: () => HapticFeedback.mediumImpact(),
    );

    _bridge.setNativeCallbacks(
      onHotkey: (name) {
        if (!mounted) return;
        if (name == 'fullscreen') {
          _toggleFullscreen();
        } else if (name == 'menu') {
          setState(() => _showHud = !_showHud);
          _syncNativeCapture();
        } else if (name == 'mouse_mode') {
          setState(() => _relativeMouseMode = !_relativeMouseMode);
          _syncNativeCapture();
        }
      },
      onFocusLost: () {
        _input.releaseAll();
      },
    );

    _initSession();
  }

  Future<void> _initSession() async {
    final tid = await _bridge.initTexture();
    if (!mounted) return;
    setState(() => _textureId = tid);

    final settings = await _bridge.loadSettings();
    final ok = await _bridge.connectClient(widget.args, settings);
    if (!ok && mounted) {
      _finish('无法发起连接，请检查地址与端口格式');
      return;
    }

    _statusTimer = Timer.periodic(const Duration(milliseconds: 250), (_) => _pollStatus());
    if (Platform.isAndroid) {
      _isFullscreen = true;
      await _bridge.setFullscreen(true);
    }
    _syncNativeCapture();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) {
      _input.releaseAll();
    } else if (_clipboardSyncEnabled && !_finished) {
      _bridge.syncClipboardNow();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _statusTimer?.cancel();
    _input.releaseAll();
    _input.dispose();
    _bridge.setMouseCapture(false, false);
    _bridge.setKeyboardHook(false);
    _bridge.setFullscreen(false);
    _bridge.disposeTexture();
    _bridge.setNativeCallbacks();
    _statusNotifier.dispose();
    _aspectNotifier.dispose();
    _longPressRing.dispose();
    _focusNode.dispose();
    super.dispose();
  }

  Future<void> _pollStatus() async {
    if (_finished) return;
    final st = await _bridge.getClientStatus();
    if (!mounted || _finished) return;
    _statusNotifier.value = st;
    if (st.captureWidth > 0 && st.captureHeight > 0) {
      final nextAspect = st.captureWidth / st.captureHeight;
      if ((nextAspect - _aspectNotifier.value).abs() > 0.001) {
        _aspectNotifier.value = nextAspect;
      }
    }

    if (st.phase == 'Disconnected') {
      _finish(st.error);
      return;
    }
    if (st.phase == 'Connected' && !_recordedDevice) {
      _recordedDevice = true;
      final res = st.captureWidth > 0 ? '${st.captureWidth}x${st.captureHeight}' : '';
      await _bridge.recordConnectedDevice(
        st.hostName,
        widget.args.addr,
        res,
        widget.args.password,
        st.issuedTrustToken ?? '',
      );
    }
  }

  void _syncNativeCapture() {
    final lockMouse = Platform.isWindows && _isFullscreen && _relativeMouseMode && !_showHud && _controlEnabled;
    _bridge.setMouseCapture(lockMouse, _controlEnabled);
    _bridge.setKeyboardHook(Platform.isWindows && _kbHookEnabled && _controlEnabled);
  }

  Future<void> _toggleFullscreen() async {
    setState(() {
      _isFullscreen = !_isFullscreen;
      if (_isFullscreen) _showHud = false;
    });
    await _bridge.setFullscreen(_isFullscreen);
    _syncNativeCapture();
  }

  Future<void> _finish(String? err) async {
    if (_finished) return;
    _finished = true;
    _statusTimer?.cancel();
    _input.releaseAll();
    final settings = await _bridge.loadSettings();
    if (_recordedDevice) {
      await _bridge.saveSessionLog(widget.args.addr, settings.sessionLoggingEnabled);
    }
    await _bridge.disconnectClient();
    await _bridge.setFullscreen(false);
    if (mounted) widget.onDisconnect(err);
  }

  Offset _normalizePos(Offset globalOrLocal) {
    final box = _textureKey.currentContext?.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize || box.size.width <= 1 || box.size.height <= 1) {
      return const Offset(0.5, 0.5);
    }
    final nx = (globalOrLocal.dx / box.size.width).clamp(0.0, 1.0);
    final ny = (globalOrLocal.dy / box.size.height).clamp(0.0, 1.0);
    return Offset(nx, ny);
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: Colors.black,
      body: Stack(
        fit: StackFit.expand,
        children: [
          // Bottom layer: RepaintBoundary-isolated Texture so HUD polls NEVER rebuild/reflow video!
          Center(
            child: _textureId >= 0
                ? Listener(
                    onPointerDown: (e) {
                      if (!_controlEnabled) return;
                      _input.onPointerDown(e.pointer, e.localPosition, _normalizePos);
                    },
                    onPointerMove: (e) {
                      if (!_controlEnabled) return;
                      _input.onPointerMove(e.pointer, e.localPosition, _normalizePos);
                    },
                    onPointerUp: (e) {
                      if (!_controlEnabled) return;
                      _input.onPointerUp(e.pointer, e.localPosition, _normalizePos);
                    },
                    onPointerCancel: (e) => _input.onPointerCancel(e.pointer),
                    onPointerSignal: (signal) {
                      if (!_controlEnabled) return;
                      if (signal is PointerScrollEvent) {
                        _bridge.sendMouseWheel(-signal.scrollDelta.dx / 40.0, -signal.scrollDelta.dy / 40.0);
                      }
                    },
                    child: RepaintBoundary(
                      child: ValueListenableBuilder<double>(
                        valueListenable: _aspectNotifier,
                        builder: (_, aspect, child) {
                          return AspectRatio(
                            aspectRatio: aspect,
                            child: child,
                          );
                        },
                        child: SizedBox.expand(
                          key: _textureKey,
                          child: Texture(textureId: _textureId, filterQuality: FilterQuality.low),
                        ),
                      ),
                    ),
                  )
                : const Center(child: CircularProgressIndicator()),
          ),

          // Visual feedback halo during touch long-press hold/drag
          ValueListenableBuilder<Offset?>(
            valueListenable: _longPressRing,
            builder: (_, pos, _) {
              if (pos == null) return const SizedBox.shrink();
              return Positioned(
                left: pos.dx - 24,
                top: pos.dy - 24,
                child: IgnorePointer(
                  child: Container(
                    width: 48,
                    height: 48,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      border: Border.all(color: kAccentBlue, width: 3),
                      color: kAccentBlue.withValues(alpha: 0.2),
                    ),
                  ),
                ),
              );
            },
          ),

          // Connecting overlay
          ValueListenableBuilder<ClientStatus>(
            valueListenable: _statusNotifier,
            builder: (_, st, _) {
              if (st.phase == 'Connected') return const SizedBox.shrink();
              return IgnorePointer(
                child: Center(
                  child: Card(
                    color: const Color(0xCC0F172A),
                    child: Padding(
                      padding: const EdgeInsets.all(20),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          const CircularProgressIndicator(),
                          const SizedBox(height: 12),
                          Text(st.phase == 'Connecting'
                              ? '正在通过 ${widget.args.transportMode.toUpperCase()} v4 连接...'
                              : '等待首帧 H.264 画面...'),
                        ],
                      ),
                    ),
                  ),
                ),
              );
            },
          ),

          // Top floating HUD (never modifies Texture layout constraints!)
          if (_showHud)
            Positioned(
              top: 8,
              left: 8,
              right: 8,
              child: _buildFloatingHud(),
            )
          else
            Positioned(
              top: 8,
              right: 8,
              child: FilledButton.tonal(
                onPressed: () {
                  setState(() => _showHud = true);
                  _syncNativeCapture();
                },
                child: const Text('控制栏', style: TextStyle(fontSize: 12)),
              ),
            ),

          // Bottom floating shortcut & long-press toolbar
          if (_showShortcutBar)
            Positioned(
              bottom: 10,
              left: 10,
              right: 10,
              child: _buildShortcutBar(),
            ),
        ],
      ),
    );
  }

  Widget _buildFloatingHud() {
    return Material(
      color: const Color(0xD90F172A),
      borderRadius: BorderRadius.circular(12),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ValueListenableBuilder<ClientStatus>(
              valueListenable: _statusNotifier,
              builder: (_, st, _) {
                final lossColor = st.lossRatePct < 2
                    ? kAccentGreen
                    : st.lossRatePct <= 10
                        ? kAccentAmber
                        : kAccentRed;
                return Row(
                  children: [
                    Container(
                      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                      decoration: BoxDecoration(
                        color: kAccentBlue.withValues(alpha: 0.25),
                        borderRadius: BorderRadius.circular(6),
                      ),
                      child: Text(
                        '${st.protocolLabel.isEmpty ? "UDP v4" : st.protocolLabel} / ${st.codecMode.isEmpty ? "H264" : st.codecMode}',
                        style: const TextStyle(fontSize: 11, color: Colors.lightBlueAccent, fontWeight: FontWeight.bold),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        '${st.fps.toStringAsFixed(0)} FPS · RTT ${st.rttMs ?? "--"}ms · ↓${st.kbps.toStringAsFixed(0)} KB/s · Q${st.effectiveQuality} '
                        '${st.protocolLabel.contains("TCP") ? "TCP可靠" : "FEC:${st.fecGroupSize == 0 ? "关" : "1/${st.fecGroupSize}"} NACK:${st.nackSentCount} 定格:${st.freezeHoldCount}"}',
                        style: const TextStyle(fontSize: 11, color: Colors.white),
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    Text('丢包 ${st.lossRatePct.toStringAsFixed(1)}%', style: TextStyle(fontSize: 11, color: lossColor)),
                    if (st.flickerEventCount > 0) ...[
                      const SizedBox(width: 8),
                      Container(
                        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                        decoration: BoxDecoration(
                          color: kAccentAmber.withValues(alpha: 0.25),
                          borderRadius: BorderRadius.circular(6),
                        ),
                        child: Text(
                          '闪屏告警 ${st.flickerEventCount}',
                          style: const TextStyle(fontSize: 11, color: kAccentAmber),
                        ),
                      ),
                    ],
                    IconButton(
                      visualDensity: VisualDensity.compact,
                      tooltip: '隐藏控制栏',
                      icon: const Icon(Icons.close, size: 18),
                      onPressed: () {
                        setState(() => _showHud = false);
                        _syncNativeCapture();
                      },
                    ),
                  ],
                );
              },
            ),
            SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(
                children: [
                  IconButton(
                    tooltip: '切换触控/触控板模式',
                    icon: Icon(
                      _input.pointerMode == PointerMode.touch ? Icons.touch_app : Icons.mouse,
                      color: kAccentBlue,
                      size: 20,
                    ),
                    onPressed: () => setState(() {
                      _input.pointerMode = _input.pointerMode == PointerMode.touch
                          ? PointerMode.trackpad
                          : PointerMode.touch;
                    }),
                  ),
                  ActionChip(
                    label: Text(
                      switch (_input.longPressAction) {
                        LongPressAction.leftHoldDrag => '长按:左键拖拽',
                        LongPressAction.rightHold => '长按:右键按住',
                        LongPressAction.rightClick => '长按:右键单击',
                      },
                      style: const TextStyle(fontSize: 11),
                    ),
                    onPressed: () => setState(() {
                      _input.longPressAction = LongPressAction.values[
                          (_input.longPressAction.index + 1) % LongPressAction.values.length];
                    }),
                  ),
                  const SizedBox(width: 6),
                  IconButton(
                    tooltip: '快捷键与长按键盘栏',
                    icon: Icon(Icons.keyboard, color: _showShortcutBar ? kAccentGreen : Colors.white, size: 20),
                    onPressed: () => setState(() => _showShortcutBar = !_showShortcutBar),
                  ),
                  if (Platform.isWindows)
                    FilterChip(
                      label: const Text('捕获系统键', style: TextStyle(fontSize: 11)),
                      selected: _kbHookEnabled,
                      onSelected: (v) {
                        setState(() => _kbHookEnabled = v);
                        _syncNativeCapture();
                      },
                    ),
                  IconButton(
                    tooltip: _clipboardSyncEnabled ? '双端剪贴板同步：开启' : '双端剪贴板同步：关闭',
                    icon: Icon(
                      Icons.content_paste,
                      color: _clipboardSyncEnabled ? kAccentGreen : Colors.white54,
                      size: 20,
                    ),
                    onPressed: () {
                      setState(() => _clipboardSyncEnabled = !_clipboardSyncEnabled);
                      _bridge.setClipboardSync(_clipboardSyncEnabled);
                    },
                  ),
                  IconButton(
                    tooltip: '立即同步本机剪贴板到远端',
                    icon: const Icon(Icons.content_paste_go, size: 20),
                    onPressed: () async {
                      await _bridge.syncClipboardNow();
                      if (mounted) {
                        ScaffoldMessenger.of(context).showSnackBar(
                          const SnackBar(
                            content: Text('已推送本机剪贴板'),
                            duration: Duration(seconds: 1),
                          ),
                        );
                      }
                    },
                  ),
                  IconButton(
                    tooltip: '声音开关',
                    icon: Icon(_cfg.audioEnabled ? Icons.volume_up : Icons.volume_off, size: 20),
                    onPressed: () {
                      setState(() => _cfg = _cfg.copyWith(audioEnabled: !_cfg.audioEnabled));
                      _bridge.updateConfig(_cfg);
                    },
                  ),
                  IconButton(
                    tooltip: '防窥黑屏',
                    icon: const Icon(Icons.visibility_off, size: 20),
                    onPressed: () => _bridge.setPrivacyScreen(!_statusNotifier.value.privacyScreenActive),
                  ),
                  IconButton(
                    tooltip: '锁定远端',
                    icon: const Icon(Icons.lock, size: 20),
                    onPressed: () => _bridge.lockWorkstation(),
                  ),
                  IconButton(
                    tooltip: '全屏',
                    icon: Icon(_isFullscreen ? Icons.fullscreen_exit : Icons.fullscreen, size: 20),
                    onPressed: _toggleFullscreen,
                  ),
                  IconButton(
                    tooltip: '释放全部按键',
                    icon: const Icon(Icons.cleaning_services, size: 18),
                    onPressed: () => _input.releaseAll(),
                  ),
                  const SizedBox(width: 4),
                  FilledButton(
                    style: FilledButton.styleFrom(
                      backgroundColor: kAccentRed,
                      padding: const EdgeInsets.symmetric(horizontal: 12),
                      minimumSize: const Size(0, 32),
                    ),
                    onPressed: () => _finish(null),
                    child: const Text('断开', style: TextStyle(fontSize: 12)),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildShortcutBar() {
    Widget modChip(String label, int vk) {
      final active = _input.stickyModifiers.contains(vk);
      return FilterChip(
        label: Text(label, style: const TextStyle(fontSize: 11)),
        selected: active,
        onSelected: (_) => setState(() => _input.toggleStickyModifier(vk)),
      );
    }

    Widget comboBtn(String label, List<int> vks) {
      return OutlinedButton(
        style: OutlinedButton.styleFrom(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
          minimumSize: const Size(0, 32),
        ),
        onPressed: () => _input.sendShortcut(vks),
        child: Text(label, style: const TextStyle(fontSize: 11)),
      );
    }

    return Material(
      color: const Color(0xE60F172A),
      borderRadius: BorderRadius.circular(12),
      child: Padding(
        padding: const EdgeInsets.all(8),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(
                children: [
                  modChip('Ctrl', kVkControl),
                  const SizedBox(width: 4),
                  modChip('Alt', kVkAlt),
                  const SizedBox(width: 4),
                  modChip('Shift', kVkShift),
                  const SizedBox(width: 4),
                  modChip('Win', kVkLWin),
                  const SizedBox(width: 8),
                  comboBtn('Ctrl+C', [kVkControl, 0x43]),
                  const SizedBox(width: 4),
                  comboBtn('Ctrl+V', [kVkControl, 0x56]),
                  const SizedBox(width: 4),
                  comboBtn('Ctrl+X', [kVkControl, 0x58]),
                  const SizedBox(width: 4),
                  comboBtn('Ctrl+Z', [kVkControl, 0x5A]),
                  const SizedBox(width: 4),
                  comboBtn('Ctrl+A', [kVkControl, 0x41]),
                  const SizedBox(width: 4),
                  comboBtn('Ctrl+S', [kVkControl, 0x53]),
                  const SizedBox(width: 4),
                  comboBtn('Alt+Tab', [kVkAlt, 0x09]),
                  const SizedBox(width: 4),
                  comboBtn('Alt+F4', [kVkAlt, 0x73]),
                  const SizedBox(width: 4),
                  comboBtn('Win+D', [kVkLWin, 0x44]),
                  const SizedBox(width: 4),
                  comboBtn('Win+E', [kVkLWin, 0x45]),
                  const SizedBox(width: 4),
                  comboBtn('任务管理器', [kVkControl, kVkShift, 0x1B]),
                ],
              ),
            ),
            const SizedBox(height: 6),
            SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(
                children: [
                  HoldRepeatKeyButton(label: '←', vk: 0x25, onKey: _bridge.sendKey),
                  const SizedBox(width: 4),
                  HoldRepeatKeyButton(label: '↑', vk: 0x26, onKey: _bridge.sendKey),
                  const SizedBox(width: 4),
                  HoldRepeatKeyButton(label: '↓', vk: 0x28, onKey: _bridge.sendKey),
                  const SizedBox(width: 4),
                  HoldRepeatKeyButton(label: '→', vk: 0x27, onKey: _bridge.sendKey),
                  const SizedBox(width: 8),
                  HoldRepeatKeyButton(label: '退格', vk: 0x08, onKey: _bridge.sendKey),
                  const SizedBox(width: 4),
                  HoldRepeatKeyButton(label: 'Del', vk: 0x2E, onKey: _bridge.sendKey),
                  const SizedBox(width: 4),
                  HoldRepeatKeyButton(label: 'Space', vk: 0x20, onKey: _bridge.sendKey),
                  const SizedBox(width: 4),
                  comboBtn('Esc', [0x1B]),
                  const SizedBox(width: 4),
                  comboBtn('Tab', [0x09]),
                  const SizedBox(width: 4),
                  comboBtn('Enter', [0x0D]),
                  const SizedBox(width: 8),
                  Listener(
                    onPointerDown: (_) => _bridge.sendMouseBtn(0, true),
                    onPointerUp: (_) => _bridge.sendMouseBtn(0, false),
                    onPointerCancel: (_) => _bridge.sendMouseBtn(0, false),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
                      decoration: BoxDecoration(
                        color: kAccentBlue.withValues(alpha: 0.3),
                        borderRadius: BorderRadius.circular(6),
                        border: Border.all(color: kAccentBlue),
                      ),
                      child: const Text('按住左键', style: TextStyle(fontSize: 12)),
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}
