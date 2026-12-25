import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../services/models.dart';
import '../services/remote_bridge.dart';
import 'home_page.dart';

class LogsPage extends StatefulWidget {
  const LogsPage({super.key});

  @override
  State<LogsPage> createState() => _LogsPageState();
}

class _LogsPageState extends State<LogsPage> with SingleTickerProviderStateMixin {
  final _bridge = RemoteBridge.instance;
  late final TabController _tabCtrl;

  List<SessionLogEntry> _sessions = const [];
  List<DiagEvent> _events = const [];
  String _logPath = '';
  String _categoryFilter = 'all';

  @override
  void initState() {
    super.initState();
    _tabCtrl = TabController(length: 2, vsync: this);
    _refresh();
  }

  @override
  void dispose() {
    _tabCtrl.dispose();
    super.dispose();
  }

  Future<void> _refresh() async {
    final sessions = await _bridge.loadSessionLogs(max: 100);
    final events = await _bridge.loadDiagnostics(max: 250);
    final path = await _bridge.diagnosticsLogPath();
    if (!mounted) return;
    setState(() {
      _sessions = sessions;
      _events = events;
      _logPath = path;
    });
  }

  Color _severityColor(String sev) {
    switch (sev) {
      case 'error':
        return kAccentRed;
      case 'warn':
        return kAccentAmber;
      default:
        return kAccentGreen;
    }
  }

  String _formatTs(int tsMs) {
    if (tsMs <= 0) return '--';
    final dt = DateTime.fromMillisecondsSinceEpoch(tsMs);
    String p2(int n) => n.toString().padLeft(2, '0');
    return '${p2(dt.hour)}:${p2(dt.minute)}:${p2(dt.second)}.${dt.millisecond.toString().padLeft(3, '0')}';
  }

  @override
  Widget build(BuildContext context) {
    final filtered = DiagEvent.filterByCategory(_events, _categoryFilter);
    return Column(
      children: [
        Container(
          color: kCardColor,
          child: Row(
            children: [
              Expanded(
                child: TabBar(
                  controller: _tabCtrl,
                  tabs: const [
                    Tab(text: '会话统计'),
                    Tab(text: '闪屏与丢包诊断时间线'),
                  ],
                ),
              ),
              IconButton(
                tooltip: '刷新日志',
                icon: const Icon(Icons.refresh),
                onPressed: _refresh,
              ),
              IconButton(
                tooltip: '复制诊断文件路径',
                icon: const Icon(Icons.copy),
                onPressed: () {
                  if (_logPath.isNotEmpty) {
                    Clipboard.setData(ClipboardData(text: _logPath));
                    ScaffoldMessenger.of(context).showSnackBar(
                      SnackBar(content: Text('已复制日志路径：$_logPath')),
                    );
                  }
                },
              ),
            ],
          ),
        ),
        if (_logPath.isNotEmpty)
          Container(
            width: double.infinity,
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
            color: const Color(0xFF0F172A),
            child: Text(
              '日志文件: $_logPath',
              style: const TextStyle(fontSize: 11, color: Colors.white54),
              overflow: TextOverflow.ellipsis,
            ),
          ),
        Expanded(
          child: TabBarView(
            controller: _tabCtrl,
            children: [
              _buildSessionsTab(),
              _buildDiagnosticsTab(filtered),
            ],
          ),
        ),
      ],
    );
  }

  Widget _buildSessionsTab() {
    if (_sessions.isEmpty) {
      return const Center(
        child: Text('暂无会话统计记录', style: TextStyle(color: Colors.white54)),
      );
    }
    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        Align(
          alignment: Alignment.centerRight,
          child: OutlinedButton.icon(
            onPressed: () async {
              await _bridge.clearSessionLogs();
              await _refresh();
            },
            icon: const Icon(Icons.delete_outline, size: 16),
            label: const Text('清空会话日志'),
          ),
        ),
        const SizedBox(height: 8),
        for (final item in _sessions)
          Card(
            color: kCardColor,
            margin: const EdgeInsets.only(bottom: 10),
            child: Padding(
              padding: const EdgeInsets.all(14),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Text(
                        '${item.hostName} (${item.peerAddr})',
                        style: const TextStyle(fontWeight: FontWeight.bold),
                      ),
                      const Spacer(),
                      Container(
                        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                        decoration: BoxDecoration(
                          color: (item.linkMode.contains('TCP') ? kAccentGreen : kAccentAmber).withValues(alpha: 0.2),
                          borderRadius: BorderRadius.circular(8),
                        ),
                        child: Text(
                          item.linkMode.contains('TCP') ? 'TCP v4' : 'UDP v4',
                          style: TextStyle(
                            fontSize: 11,
                            color: item.linkMode.contains('TCP') ? kAccentGreen : kAccentAmber,
                            fontWeight: FontWeight.bold,
                          ),
                        ),
                      ),
                      const SizedBox(width: 6),
                      Container(
                        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                        decoration: BoxDecoration(
                          color: kAccentBlue.withValues(alpha: 0.2),
                          borderRadius: BorderRadius.circular(8),
                        ),
                        child: Text(item.codecMode, style: const TextStyle(fontSize: 11, color: kAccentBlue)),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  Text(
                    '链路: ${item.linkMode} · 时长: ${item.durationSecs.toStringAsFixed(1)}s · '
                    '平均 ${item.avgFps.toStringAsFixed(1)} FPS · '
                    '丢包 ${item.avgLossPct.toStringAsFixed(2)}% · '
                    'RTT ${item.avgRttMs != null ? "${item.avgRttMs!.toStringAsFixed(1)}ms" : "--"}',
                    style: const TextStyle(fontSize: 12, color: kAccentGreen),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    '流量 ↓${formatBytes(item.totalRxBytes)} ↑${formatBytes(item.totalTxBytes)} · '
                    '闪屏告警 ${item.flickerEventCount} · 黑帧跳过 ${item.blackFrameSkippedCount} · '
                    '关键帧请求 ${item.keyframeRequestCount} (风暴 ${item.keyframeStormCount})',
                    style: const TextStyle(fontSize: 12, color: Colors.white70),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    'FEC恢复 ${item.fecRecoveredShards} · 丢弃帧 ${item.abandonedFrames} · '
                    '解码P95 ${item.decodeP95Ms.toStringAsFixed(1)}ms · 最大间隔 ${item.renderMaxGapMs}ms · '
                    'DXGI重建 ${item.dxgiRecreateCount} / GDI降级 ${item.gdiFallbackCount}',
                    style: const TextStyle(fontSize: 11, color: Colors.white54),
                  ),
                ],
              ),
            ),
          ),
      ],
    );
  }

  Widget _buildDiagnosticsTab(List<DiagEvent> filtered) {
    const chips = [
      ('all', '全部'),
      ('flicker', '闪屏告警'),
      ('loss', '丢包与FEC'),
      ('capture_codec', '采集编码'),
      ('input', '输入'),
      ('perf', '性能采样'),
    ];
    return Column(
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 10, 16, 4),
          child: Row(
            children: [
              Expanded(
                child: Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: chips.map((c) {
                    return ChoiceChip(
                      label: Text(c.$2, style: const TextStyle(fontSize: 12)),
                      selected: _categoryFilter == c.$1,
                      onSelected: (_) => setState(() => _categoryFilter = c.$1),
                    );
                  }).toList(),
                ),
              ),
              OutlinedButton.icon(
                onPressed: () async {
                  await _bridge.clearDiagnostics();
                  await _refresh();
                },
                icon: const Icon(Icons.delete_outline, size: 16),
                label: const Text('清空'),
              ),
            ],
          ),
        ),
        Expanded(
          child: filtered.isEmpty
              ? const Center(
                  child: Text('当前分类下暂无诊断事件', style: TextStyle(color: Colors.white54)),
                )
              : ListView.builder(
                  padding: const EdgeInsets.all(16),
                  itemCount: filtered.length,
                  itemBuilder: (_, idx) {
                    final ev = filtered[idx];
                    final col = _severityColor(ev.severity);
                    return Card(
                      color: kCardColor,
                      margin: const EdgeInsets.only(bottom: 8),
                      child: Padding(
                        padding: const EdgeInsets.all(12),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Row(
                              children: [
                                Container(
                                  width: 8,
                                  height: 8,
                                  decoration: BoxDecoration(color: col, shape: BoxShape.circle),
                                ),
                                const SizedBox(width: 8),
                                Text(
                                  ev.code,
                                  style: TextStyle(
                                    color: col,
                                    fontWeight: FontWeight.bold,
                                    fontSize: 12,
                                  ),
                                ),
                                const SizedBox(width: 8),
                                Text(
                                  '[${ev.category}]',
                                  style: const TextStyle(color: Colors.white54, fontSize: 11),
                                ),
                                const Spacer(),
                                Text(
                                  _formatTs(ev.tsMs),
                                  style: const TextStyle(color: Colors.white54, fontSize: 11),
                                ),
                              ],
                            ),
                            const SizedBox(height: 4),
                            Text(ev.message, style: const TextStyle(fontSize: 13)),
                            if (ev.metrics.isNotEmpty) ...[
                              const SizedBox(height: 4),
                              Text(
                                jsonEncode(ev.metrics),
                                style: const TextStyle(fontSize: 11, color: Color(0xFF93C5FD)),
                              ),
                            ],
                          ],
                        ),
                      ),
                    );
                  },
                ),
        ),
      ],
    );
  }
}
