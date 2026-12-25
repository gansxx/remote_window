import 'package:flutter/material.dart';

import '../services/github_updater.dart';
import '../services/models.dart';
import '../services/remote_bridge.dart';
import 'home_page.dart';

class SettingsPage extends StatefulWidget {
  const SettingsPage({super.key});

  @override
  State<SettingsPage> createState() => _SettingsPageState();
}

class _SettingsPageState extends State<SettingsPage> {
  final _bridge = RemoteBridge.instance;
  final _updater = GitHubUpdater();
  final _portCtrl = TextEditingController(text: '33990');
  final _pwCtrl = TextEditingController();

  AppSettings _settings = AppSettings();
  String _appVersion = '0.1.0';
  String _saveStatus = '';
  bool _checkingUpdate = false;
  bool _downloadingUpdate = false;
  double _downloadProgress = 0;
  String? _updateMsg;
  UpdateCheckResult? _latestCheck;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _portCtrl.dispose();
    _pwCtrl.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final s = await _bridge.loadSettings();
    final ver = await _updater.currentVersion();
    if (!mounted) return;
    setState(() {
      _settings = s;
      _appVersion = ver;
      _portCtrl.text = s.hostPort.toString();
      _pwCtrl.text = s.hostPassword;
    });
  }

  Future<void> _save() async {
    _settings.hostPort = int.tryParse(_portCtrl.text.trim()) ?? 33990;
    _settings.hostPassword = _pwCtrl.text;
    final ok = await _bridge.saveSettings(_settings);
    if (!mounted) return;
    setState(() => _saveStatus = ok ? '设置已保存' : '保存失败');
  }

  Future<void> _checkUpdates() async {
    setState(() {
      _checkingUpdate = true;
      _updateMsg = null;
    });
    final res = await _updater.checkForUpdates(ignoreCooldown: true);
    if (!mounted) return;
    setState(() {
      _checkingUpdate = false;
      _latestCheck = res;
      if (res.error != null) {
        _updateMsg = res.error;
      } else if (res.hasUpdate && res.asset != null) {
        _updateMsg = '发现新版本 ${res.latestVersion} (${res.asset!.name})';
      } else if (res.latestVersion != null && res.latestVersion!.isNotEmpty) {
        _updateMsg = '当前已是最新版本 (${res.currentVersion})';
      } else {
        _updateMsg = '未找到可用的更新资产';
      }
    });
  }

  Future<void> _downloadAndInstall() async {
    final asset = _latestCheck?.asset;
    if (asset == null) return;
    setState(() {
      _downloadingUpdate = true;
      _downloadProgress = 0;
      _updateMsg = '正在安全下载并校验 SHA-256...';
    });
    try {
      final file = await _updater.downloadAndVerify(
        asset,
        onProgress: (p) {
          if (mounted) setState(() => _downloadProgress = p);
        },
      );
      if (!mounted) return;
      setState(() => _updateMsg = '校验通过，正在调起安装...');
      await _updater.installUpdate(file);
    } catch (e) {
      if (!mounted) return;
      setState(() => _updateMsg = '更新失败：$e');
    } finally {
      if (mounted) setState(() => _downloadingUpdate = false);
    }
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
                const Text('常规设置', style: TextStyle(fontSize: 16, fontWeight: FontWeight.bold)),
                ListTile(
                  contentPadding: const EdgeInsets.symmetric(horizontal: 16),
                  title: const Text('默认传输协议'),
                  subtitle: const Text('UDP 延迟更低；TCP 无丢包闪屏，适合弱网/对比测试', style: TextStyle(fontSize: 12, color: Colors.white60)),
                  trailing: SegmentedButton<String>(
                    segments: const [
                      ButtonSegment(value: 'udp', label: Text('UDP', style: TextStyle(fontSize: 12))),
                      ButtonSegment(value: 'tcp', label: Text('TCP', style: TextStyle(fontSize: 12))),
                    ],
                    selected: {_settings.preferredTransport == 'tcp' ? 'tcp' : 'udp'},
                    onSelectionChanged: (sel) => setState(() => _settings.preferredTransport = sel.first),
                    style: const ButtonStyle(visualDensity: VisualDensity.compact),
                  ),
                ),
                SwitchListTile(
                  title: const Text('默认开启双端剪贴板同步'),
                  subtitle: const Text('连接期间自动同步纯文本剪贴板（SHA-256 防回环）', style: TextStyle(fontSize: 12, color: Colors.white60)),
                  value: _settings.clipboardSyncEnabled,
                  onChanged: (v) => setState(() => _settings.clipboardSyncEnabled = v),
                ),
                SwitchListTile(
                  title: const Text('默认开启音频传输'),
                  value: _settings.audioEnabled,
                  onChanged: (v) => setState(() => _settings.audioEnabled = v),
                ),
                SwitchListTile(
                  title: const Text('记录会话统计与诊断日志'),
                  value: _settings.sessionLoggingEnabled,
                  onChanged: (v) => setState(() => _settings.sessionLoggingEnabled = v),
                ),
                if (_bridge.supportsHost) ...[
                  SwitchListTile(
                    title: const Text('启动时自动开启被控共享'),
                    value: _settings.autoStartHost,
                    onChanged: (v) => setState(() => _settings.autoStartHost = v),
                  ),
                  SwitchListTile(
                    title: const Text('记住本机共享访问密码'),
                    value: _settings.rememberHostPassword,
                    onChanged: (v) => setState(() => _settings.rememberHostPassword = v),
                  ),
                  SwitchListTile(
                    title: const Text('关闭窗口时最小化到系统托盘'),
                    value: _settings.minimizeToTrayOnClose,
                    onChanged: (v) => setState(() => _settings.minimizeToTrayOnClose = v),
                  ),
                  Row(
                    children: [
                      SizedBox(
                        width: 120,
                        child: TextField(
                          controller: _portCtrl,
                          decoration: const InputDecoration(labelText: '监听端口', border: OutlineInputBorder(), isDense: true),
                        ),
                      ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: TextField(
                          controller: _pwCtrl,
                          decoration: const InputDecoration(labelText: '访问密码', border: OutlineInputBorder(), isDense: true),
                        ),
                      ),
                    ],
                  ),
                ],
                const SizedBox(height: 12),
                Row(
                  children: [
                    FilledButton(
                      style: FilledButton.styleFrom(backgroundColor: kAccentBlue),
                      onPressed: _save,
                      child: const Text('保存设置'),
                    ),
                    const SizedBox(width: 12),
                    Text(_saveStatus, style: const TextStyle(color: kAccentGreen)),
                  ],
                ),
              ],
            ),
          ),
        ),
        const SizedBox(height: 16),
        Card(
          color: kCardColor,
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    const Icon(Icons.system_update, color: kAccentBlue),
                    const SizedBox(width: 8),
                    Text('软件更新 (当前 v$_appVersion)', style: const TextStyle(fontSize: 16, fontWeight: FontWeight.bold)),
                  ],
                ),
                const SizedBox(height: 8),
                const Text(
                  '通过 GitHub Releases ($kGitHubRepo) 检查签名版本，下载时强制校验 HTTPS 可信域名与 SHA-256。',
                  style: TextStyle(fontSize: 12, color: Colors.white60),
                ),
                const SizedBox(height: 12),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    FilledButton.icon(
                      style: FilledButton.styleFrom(backgroundColor: kAccentBlue),
                      onPressed: _checkingUpdate || _downloadingUpdate ? null : _checkUpdates,
                      icon: const Icon(Icons.refresh, size: 18),
                      label: Text(_checkingUpdate ? '检查中...' : '检查更新'),
                    ),
                    if (_latestCheck?.hasUpdate == true && _latestCheck?.asset != null)
                      FilledButton.icon(
                        style: FilledButton.styleFrom(backgroundColor: kAccentGreen),
                        onPressed: _downloadingUpdate ? null : _downloadAndInstall,
                        icon: const Icon(Icons.download, size: 18),
                        label: const Text('立即下载并安装'),
                      ),
                    OutlinedButton.icon(
                      onPressed: () => _updater.openReleasesPage(),
                      icon: const Icon(Icons.open_in_browser, size: 18),
                      label: const Text('打开 Releases 页面'),
                    ),
                  ],
                ),
                if (_downloadingUpdate) ...[
                  const SizedBox(height: 10),
                  LinearProgressIndicator(value: _downloadProgress),
                ],
                if (_updateMsg != null) ...[
                  const SizedBox(height: 8),
                  Text(_updateMsg!, style: const TextStyle(fontSize: 13)),
                ],
                if (_latestCheck?.releaseNotes != null && _latestCheck!.releaseNotes!.trim().isNotEmpty) ...[
                  const SizedBox(height: 8),
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(10),
                    decoration: BoxDecoration(
                      color: const Color(0xFF0F172A),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Text(
                      _latestCheck!.releaseNotes!,
                      style: const TextStyle(fontSize: 12, color: Colors.white70),
                      maxLines: 8,
                      overflow: TextOverflow.ellipsis,
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
        if (_bridge.supportsHost && _settings.trustedClients.isNotEmpty) ...[
          const SizedBox(height: 16),
          Card(
            color: kCardColor,
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Text('已信任免密设备', style: TextStyle(fontSize: 16, fontWeight: FontWeight.bold)),
                  const SizedBox(height: 8),
                  for (final tc in _settings.trustedClients)
                    ListTile(
                      contentPadding: EdgeInsets.zero,
                      title: Text(tc.clientName),
                      subtitle: Text('ID: ${tc.clientId}', style: const TextStyle(fontSize: 11)),
                      trailing: TextButton(
                        onPressed: () async {
                          _settings.trustedClients.removeWhere((c) => c.clientId == tc.clientId);
                          await _bridge.saveSettings(_settings);
                          if (mounted) setState(() {});
                        },
                        child: const Text('撤销', style: TextStyle(color: kAccentRed)),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ],
      ],
    );
  }
}
