import 'dart:async';

import 'package:flutter/material.dart';

import 'pages/devices_page.dart';
import 'pages/home_page.dart';
import 'pages/logs_page.dart';
import 'pages/settings_page.dart';
import 'pages/viewer_page.dart';
import 'services/github_updater.dart';
import 'services/models.dart';
import 'services/remote_bridge.dart';

void main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RemoteBridge.instance.init();
  runApp(const RemoteWindowApp());
}

class RemoteWindowApp extends StatelessWidget {
  const RemoteWindowApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Remote Window',
      debugShowCheckedModeBanner: false,
      theme: ThemeData.dark(useMaterial3: true).copyWith(
        scaffoldBackgroundColor: const Color(0xFF0B1120),
        colorScheme: ColorScheme.fromSeed(
          seedColor: const Color(0xFF3B82F6),
          brightness: Brightness.dark,
        ),
      ),
      home: const RootShell(),
    );
  }
}

class RootShell extends StatefulWidget {
  const RootShell({super.key});

  @override
  State<RootShell> createState() => _RootShellState();
}

class _RootShellState extends State<RootShell> {
  int _tabIndex = 0;
  ConnectArgs? _activeSession;
  String? _errorBanner;
  UpdateCheckResult? _availableUpdate;

  @override
  void initState() {
    super.initState();
    _silentUpdateCheck();
  }

  Future<void> _silentUpdateCheck() async {
    final updater = GitHubUpdater();
    final res = await updater.checkForUpdates(ignoreCooldown: false);
    if (!mounted) return;
    if (res.hasUpdate && res.asset != null) {
      setState(() => _availableUpdate = res);
    }
  }

  void _startSession(ConnectArgs args) {
    setState(() {
      _errorBanner = null;
      _activeSession = args;
    });
  }

  void _endSession(String? error) {
    setState(() {
      _activeSession = null;
      _errorBanner = error;
    });
  }

  @override
  Widget build(BuildContext context) {
    final session = _activeSession;
    if (session != null) {
      return ViewerPage(
        args: session,
        onDisconnect: _endSession,
      );
    }

    final pages = [
      HomePage(onConnect: _startSession, errorBanner: _errorBanner),
      DevicesPage(onConnect: _startSession),
      const LogsPage(),
      const SettingsPage(),
    ];

    return Scaffold(
      appBar: AppBar(
        backgroundColor: kCardColor,
        title: Row(
          children: [
            Image.asset(
              'assets/app_icon.png',
              width: 24,
              height: 24,
              errorBuilder: (_, _, _) => const Icon(Icons.desktop_windows),
            ),
            const SizedBox(width: 8),
            const Text('Remote Window', style: TextStyle(fontWeight: FontWeight.bold)),
          ],
        ),
        actions: [
          if (_availableUpdate != null)
            TextButton.icon(
              onPressed: () => setState(() => _tabIndex = 3),
              icon: const Icon(Icons.system_update, color: kAccentGreen, size: 18),
              label: Text(
                '新版 ${_availableUpdate!.latestVersion}',
                style: const TextStyle(color: kAccentGreen),
              ),
            ),
        ],
      ),
      body: pages[_tabIndex],
      bottomNavigationBar: NavigationBar(
        backgroundColor: kCardColor,
        selectedIndex: _tabIndex,
        onDestinationSelected: (i) => setState(() => _tabIndex = i),
        destinations: const [
          NavigationDestination(icon: Icon(Icons.home), label: '连接'),
          NavigationDestination(icon: Icon(Icons.devices), label: '设备表'),
          NavigationDestination(icon: Icon(Icons.analytics), label: '日志'),
          NavigationDestination(icon: Icon(Icons.settings), label: '设置'),
        ],
      ),
    );
  }
}
