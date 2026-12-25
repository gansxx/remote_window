import 'package:flutter/material.dart';

import '../services/models.dart';
import '../services/remote_bridge.dart';
import 'home_page.dart';

class DevicesPage extends StatefulWidget {
  const DevicesPage({
    super.key,
    required this.onConnect,
  });

  final void Function(ConnectArgs args) onConnect;

  @override
  State<DevicesPage> createState() => _DevicesPageState();
}

class _DevicesPageState extends State<DevicesPage> {
  final _bridge = RemoteBridge.instance;
  final _nameCtrl = TextEditingController();
  final _addrCtrl = TextEditingController();
  final _pwCtrl = TextEditingController();

  AppSettings _settings = AppSettings();
  final Map<String, int> _probeRtts = {};
  String _transportMode = 'udp';

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    _addrCtrl.dispose();
    _pwCtrl.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final s = await _bridge.loadSettings();
    if (!mounted) return;
    setState(() {
      _settings = s;
      _transportMode = s.preferredTransport == 'tcp' ? 'tcp' : 'udp';
    });
    _probeAll();
  }

  Future<void> _probeAll() async {
    for (final dev in _settings.devices) {
      final rtt = _transportMode == 'tcp'
          ? await _bridge.probeTcp(dev.addr, timeoutMs: 900)
          : await _bridge.probeUdp(dev.addr, timeoutMs: 900);
      if (!mounted) return;
      setState(() => _probeRtts[dev.id] = rtt);
    }
  }

  Future<void> _addDevice() async {
    final addr = _addrCtrl.text.trim();
    if (addr.isEmpty) return;
    final name = _nameCtrl.text.trim().isEmpty ? addr : _nameCtrl.text.trim();
    final pw = _pwCtrl.text;
    _settings.devices.insert(
      0,
      DeviceEntry(
        id: 'dev-${DateTime.now().millisecondsSinceEpoch}',
        name: name,
        addr: addr,
        savedPassword: pw.isNotEmpty ? pw : null,
      ),
    );
    await _bridge.saveSettings(_settings);
    _nameCtrl.clear();
    _addrCtrl.clear();
    _pwCtrl.clear();
    await _load();
  }

  Future<void> _deleteDevice(String id) async {
    _settings.devices.removeWhere((d) => d.id == id);
    await _bridge.saveSettings(_settings);
    if (!mounted) return;
    setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        Card(
          color: kCardColor,
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    const Text('添加设备', style: TextStyle(fontSize: 15, fontWeight: FontWeight.bold)),
                    const Spacer(),
                    SegmentedButton<String>(
                      segments: const [
                        ButtonSegment(value: 'udp', label: Text('UDP', style: TextStyle(fontSize: 11))),
                        ButtonSegment(value: 'tcp', label: Text('TCP', style: TextStyle(fontSize: 11))),
                      ],
                      selected: {_transportMode},
                      onSelectionChanged: (sel) {
                        setState(() => _transportMode = sel.first);
                        _probeAll();
                      },
                      style: const ButtonStyle(visualDensity: VisualDensity.compact),
                    ),
                    const SizedBox(width: 8),
                    TextButton.icon(
                      onPressed: _probeAll,
                      icon: const Icon(Icons.radar, size: 16),
                      label: const Text('探测在线状态'),
                    ),
                  ],
                ),
                const SizedBox(height: 10),
                Row(
                  children: [
                    Expanded(
                      child: TextField(
                        controller: _nameCtrl,
                        decoration: const InputDecoration(
                          labelText: '设备名称',
                          border: OutlineInputBorder(),
                          isDense: true,
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      flex: 2,
                      child: TextField(
                        controller: _addrCtrl,
                        decoration: const InputDecoration(
                          labelText: 'IP:端口',
                          border: OutlineInputBorder(),
                          isDense: true,
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: TextField(
                        controller: _pwCtrl,
                        obscureText: true,
                        decoration: const InputDecoration(
                          labelText: '密码(可选)',
                          border: OutlineInputBorder(),
                          isDense: true,
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    FilledButton(
                      style: FilledButton.styleFrom(backgroundColor: kAccentBlue),
                      onPressed: _addDevice,
                      child: const Text('保存'),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
        const SizedBox(height: 12),
        if (_settings.devices.isEmpty)
          const Center(
            child: Padding(
              padding: EdgeInsets.all(32),
              child: Text('暂无保存的设备，连接一次或手动添加即可在此显示', style: TextStyle(color: Colors.white54)),
            ),
          ),
        for (final dev in _settings.devices)
          Card(
            color: kCardColor,
            margin: const EdgeInsets.only(bottom: 8),
            child: ListTile(
              leading: Icon(
                Icons.desktop_windows,
                color: (_probeRtts[dev.id] ?? -1) >= 0 ? kAccentGreen : Colors.grey,
              ),
              title: Text(dev.name, style: const TextStyle(fontWeight: FontWeight.bold)),
              subtitle: Text(
                '${dev.addr}'
                '${dev.lastResolution != null ? " · ${dev.lastResolution}" : ""}'
                '${dev.isPasswordless ? " · ✓已免密" : " · 需密码"}'
                '${_probeRtts.containsKey(dev.id) ? (_probeRtts[dev.id]! >= 0 ? " · 在线 ${_probeRtts[dev.id]}ms" : " · 离线") : ""}',
                style: const TextStyle(fontSize: 12),
              ),
              trailing: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  FilledButton(
                    style: FilledButton.styleFrom(backgroundColor: kAccentBlue),
                    onPressed: () => widget.onConnect(
                      ConnectArgs(
                        addr: dev.addr,
                        password: dev.savedPassword ?? '',
                        trustToken: dev.trustToken,
                        config: StreamConfig(
                          jpegQuality: 70,
                          targetFps: 30,
                          scalePercent: 75,
                          audioEnabled: _settings.audioEnabled,
                        ),
                        transportMode: _transportMode,
                        clipboardSyncEnabled: _settings.clipboardSyncEnabled,
                      ),
                    ),
                    child: Text(_transportMode == 'tcp' ? 'TCP 连接' : 'UDP 连接'),
                  ),
                  IconButton(
                    icon: const Icon(Icons.delete_outline, color: kAccentRed),
                    onPressed: () => _deleteDevice(dev.id),
                  ),
                ],
              ),
            ),
          ),
      ],
    );
  }
}
