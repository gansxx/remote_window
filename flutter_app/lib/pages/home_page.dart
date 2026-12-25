import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../services/models.dart';
import '../services/remote_bridge.dart';

const Color kCardColor = Color(0xFF131C2E);
const Color kAccentBlue = Color(0xFF3B82F6);
const Color kAccentGreen = Color(0xFF10B981);
const Color kAccentAmber = Color(0xFFF59E0B);
const Color kAccentRed = Color(0xFFEF4444);

class HomePage extends StatefulWidget {
  const HomePage({
    super.key,
    required this.onConnect,
    this.errorBanner,
  });

  final void Function(ConnectArgs args) onConnect;
  final String? errorBanner;

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage> {
  final _bridge = RemoteBridge.instance;
  final _addrCtrl = TextEditingController();
  final _pwCtrl = TextEditingController();
  final _hostPortCtrl = TextEditingController(text: '33990');
  final _hostPwCtrl = TextEditingController();

  bool _showPw = false;
  bool _audioEnabled = true;
  bool _clipboardSyncEnabled = true;
  String _transportMode = 'udp';
  int _scalePercent = 75;
  int _targetFps = 30;
  double _quality = 70;
  List<String> _localIps = const [];
  HostStatus _hostStatus = const HostStatus();
  Timer? _hostTimer;
  String? _hostError;

  @override
  void initState() {
    super.initState();
    _loadInitial();
    if (_bridge.supportsHost) {
      _hostTimer = Timer.periodic(const Duration(milliseconds: 700), (_) => _pollHost());
    }
  }

  @override
  void dispose() {
    _hostTimer?.cancel();
    _addrCtrl.dispose();
    _pwCtrl.dispose();
    _hostPortCtrl.dispose();
    _hostPwCtrl.dispose();
    super.dispose();
  }

  Future<void> _loadInitial() async {
    final s = await _bridge.loadSettings();
    final ips = await _bridge.localIps();
    if (!mounted) return;
    setState(() {
      _audioEnabled = s.audioEnabled;
      _clipboardSyncEnabled = s.clipboardSyncEnabled;
      _transportMode = s.preferredTransport == 'tcp' ? 'tcp' : 'udp';
      _hostPortCtrl.text = s.hostPort.toString();
      _hostPwCtrl.text = s.hostPassword;
      _localIps = ips;
      if (_addrCtrl.text.isEmpty && s.devices.isNotEmpty) {
        _addrCtrl.text = s.devices.first.addr;
      }
    });
    if (_bridge.supportsHost) {
      await _pollHost();
    }
  }

  Future<void> _pollHost() async {
    final st = await _bridge.getHostStatus();
    if (!mounted) return;
    setState(() {
      _hostStatus = st;
      if (st.lastError != null && st.lastError!.isNotEmpty) {
        _hostError = st.lastError;
      }
    });
  }

  Future<void> _toggleHost() async {
    if (_hostStatus.running) {
      await _bridge.stopHost();
      await _pollHost();
      return;
    }
    final port = int.tryParse(_hostPortCtrl.text.trim()) ?? 33990;
    final pw = _hostPwCtrl.text.trim();
    if (pw.isEmpty) {
      setState(() => _hostError = '请先设置访问密码');
      return;
    }
    setState(() => _hostError = null);
    final ok = await _bridge.startHost(port, pw);
    if (!ok && mounted) {
      setState(() => _hostError = '启动主机共享失败，请检查端口是否被占用');
    }
    await _pollHost();
  }

  void _triggerConnect() {
    final addr = _addrCtrl.text.trim();
    if (addr.isEmpty) return;
    widget.onConnect(
      ConnectArgs(
        addr: addr,
        password: _pwCtrl.text,
        config: StreamConfig(
          jpegQuality: _quality.round(),
          targetFps: _targetFps,
          scalePercent: _scalePercent,
          audioEnabled: _audioEnabled,
        ),
        transportMode: _transportMode,
        clipboardSyncEnabled: _clipboardSyncEnabled,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        if (_bridge.supportsHost) ...[
          _buildHostCard(),
          const SizedBox(height: 16),
        ],
        _buildConnectCard(),
      ],
    );
  }

  Widget _buildHostCard() {
    final running = _hostStatus.running;
    return Card(
      color: kCardColor,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(
                  running ? Icons.cast_connected : Icons.desktop_windows,
                  color: running ? kAccentGreen : kAccentBlue,
                ),
                const SizedBox(width: 8),
                const Text(
                  '本机作为被控端共享',
                  style: TextStyle(fontSize: 16, fontWeight: FontWeight.bold),
                ),
                const Spacer(),
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
                  decoration: BoxDecoration(
                    color: (running ? kAccentGreen : Colors.grey).withValues(alpha: 0.2),
                    borderRadius: BorderRadius.circular(12),
                  ),
                  child: Text(
                    running
                        ? '${_hostStatus.transportProto.isEmpty ? "UDP+TCP" : _hostStatus.transportProto} 共享中'
                        : '未启动',
                    style: TextStyle(
                      color: running ? kAccentGreen : Colors.grey,
                      fontSize: 12,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 12),
            if (_localIps.isNotEmpty)
              Wrap(
                spacing: 8,
                runSpacing: 6,
                children: _localIps.map((ip) {
                  final endpoint = '$ip:${_hostPortCtrl.text.trim()}';
                  return ActionChip(
                    avatar: const Icon(Icons.copy, size: 14),
                    label: Text(endpoint, style: const TextStyle(fontSize: 12)),
                    onPressed: () {
                      Clipboard.setData(ClipboardData(text: endpoint));
                      ScaffoldMessenger.of(context).showSnackBar(
                        SnackBar(content: Text('已复制地址：$endpoint')),
                      );
                    },
                  );
                }).toList(),
              ),
            const SizedBox(height: 12),
            Row(
              children: [
                SizedBox(
                  width: 110,
                  child: TextField(
                    controller: _hostPortCtrl,
                    decoration: const InputDecoration(
                      labelText: '监听端口',
                      border: OutlineInputBorder(),
                      isDense: true,
                    ),
                    keyboardType: TextInputType.number,
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: TextField(
                    controller: _hostPwCtrl,
                    decoration: const InputDecoration(
                      labelText: '访问密码',
                      border: OutlineInputBorder(),
                      isDense: true,
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                IconButton(
                  tooltip: '随机生成密码',
                  icon: const Icon(Icons.refresh),
                  onPressed: () async {
                    final pw = await _bridge.generatePassword(6);
                    if (mounted) setState(() => _hostPwCtrl.text = pw);
                  },
                ),
                const SizedBox(width: 8),
                FilledButton.icon(
                  style: FilledButton.styleFrom(
                    backgroundColor: running ? kAccentRed : kAccentBlue,
                  ),
                  onPressed: _toggleHost,
                  icon: Icon(running ? Icons.stop : Icons.play_arrow),
                  label: Text(running ? '停止共享' : '开始共享'),
                ),
              ],
            ),
            if (running) ...[
              const SizedBox(height: 12),
              Text(
                '客户端: ${_hostStatus.activeClient ?? "等待连接"} · '
                '编码: ${_hostStatus.codecMode.isEmpty ? "待协商" : _hostStatus.codecMode} · '
                '采集: ${_hostStatus.captureEngine ?? "--"} · '
                '${_hostStatus.fps.toStringAsFixed(1)} FPS · '
                '↑${_hostStatus.kbps.toStringAsFixed(0)} KB/s · '
                'DXGI重建 ${_hostStatus.dxgiRecreateCount} / GDI降级 ${_hostStatus.gdiFallbackCount}',
                style: const TextStyle(color: Colors.white70, fontSize: 12),
              ),
            ],
            if (_hostError != null) ...[
              const SizedBox(height: 8),
              Text(_hostError!, style: const TextStyle(color: kAccentRed, fontSize: 12)),
            ],
          ],
        ),
      ),
    );
  }

  Widget _buildConnectCard() {
    return Card(
      color: kCardColor,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Row(
              children: [
                Icon(Icons.computer, color: kAccentBlue),
                SizedBox(width: 8),
                Text(
                  '连接远程 Windows 主机',
                  style: TextStyle(fontSize: 16, fontWeight: FontWeight.bold),
                ),
              ],
            ),
            const SizedBox(height: 14),
            TextField(
              controller: _addrCtrl,
              decoration: const InputDecoration(
                labelText: '目标地址 (IP:端口)',
                hintText: '例如 192.168.31.10:33990',
                border: OutlineInputBorder(),
                isDense: true,
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: _pwCtrl,
              obscureText: !_showPw,
              decoration: InputDecoration(
                labelText: '访问密码（已免密设备可留空）',
                border: const OutlineInputBorder(),
                isDense: true,
                suffixIcon: IconButton(
                  icon: Icon(_showPw ? Icons.visibility_off : Icons.visibility),
                  onPressed: () => setState(() => _showPw = !_showPw),
                ),
              ),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                Text('画质 ${_quality.round()}', style: const TextStyle(fontSize: 13)),
                Expanded(
                  child: Slider(
                    value: _quality,
                    min: 20,
                    max: 95,
                    divisions: 15,
                    onChanged: (v) => setState(() => _quality = v),
                  ),
                ),
                Checkbox(
                  value: _audioEnabled,
                  onChanged: (v) => setState(() => _audioEnabled = v ?? true),
                ),
                const Text('声音', style: TextStyle(fontSize: 13)),
              ],
            ),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                const Text('缩放:', style: TextStyle(fontSize: 13, color: Colors.white70)),
                for (final pct in [50, 75, 100])
                  ChoiceChip(
                    label: Text('$pct%'),
                    selected: _scalePercent == pct,
                    onSelected: (_) => setState(() => _scalePercent = pct),
                  ),
                const SizedBox(width: 8),
                const Text('帧率:', style: TextStyle(fontSize: 13, color: Colors.white70)),
                for (final f in [15, 30, 60])
                  ChoiceChip(
                    label: Text('$f FPS'),
                    selected: _targetFps == f,
                    onSelected: (_) => setState(() => _targetFps = f),
                  ),
              ],
            ),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                const Text('传输协议:', style: TextStyle(fontSize: 13, color: Colors.white70)),
                SegmentedButton<String>(
                  segments: const [
                    ButtonSegment(value: 'udp', label: Text('UDP (FEC+NACK)', style: TextStyle(fontSize: 12))),
                    ButtonSegment(value: 'tcp', label: Text('TCP (防闪屏稳定)', style: TextStyle(fontSize: 12))),
                  ],
                  selected: {_transportMode},
                  onSelectionChanged: (sel) => setState(() => _transportMode = sel.first),
                  style: const ButtonStyle(visualDensity: VisualDensity.compact),
                ),
                FilterChip(
                  avatar: Icon(
                    Icons.content_paste_go,
                    size: 16,
                    color: _clipboardSyncEnabled ? kAccentGreen : Colors.white54,
                  ),
                  label: const Text('双端剪贴板同步', style: TextStyle(fontSize: 12)),
                  selected: _clipboardSyncEnabled,
                  onSelected: (v) => setState(() => _clipboardSyncEnabled = v),
                ),
              ],
            ),
            const SizedBox(height: 16),
            SizedBox(
              width: double.infinity,
              height: 46,
              child: FilledButton.icon(
                style: FilledButton.styleFrom(backgroundColor: kAccentBlue),
                onPressed: _triggerConnect,
                icon: const Icon(Icons.login),
                label: Text(_transportMode == 'tcp'
                    ? '连接远程桌面 (TCP v4 · H.264)'
                    : '连接远程桌面 (UDP v4 · H.264)'),
              ),
            ),
            if (widget.errorBanner != null && widget.errorBanner!.isNotEmpty) ...[
              const SizedBox(height: 10),
              Text(widget.errorBanner!, style: const TextStyle(color: kAccentRed, fontSize: 13)),
            ],
          ],
        ),
      ),
    );
  }
}
