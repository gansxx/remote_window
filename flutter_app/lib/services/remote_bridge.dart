import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:io';

import 'package:ffi/ffi.dart';
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'models.dart';

abstract class RemoteBridge {
  static RemoteBridge? _instance;
  static RemoteBridge get instance {
    _instance ??=
        Platform.isWindows ? WindowsRemoteBridge() : AndroidRemoteBridge();
    return _instance!;
  }

  bool get supportsHost;
  Future<void> init();
  Future<int> initTexture();
  Future<void> disposeTexture();

  Future<String> appVersion();
  Future<String> generatePassword(int len);
  Future<List<String>> localIps();
  Future<AppSettings> loadSettings();
  Future<bool> saveSettings(AppSettings settings);
  Future<void> recordConnectedDevice(
    String name,
    String addr,
    String resolution,
    String password,
    String trustToken,
  );
  Future<int> probeUdp(String addr, {int timeoutMs = 1200});
  Future<int> probeTcp(String addr, {int timeoutMs = 1200});

  Future<bool> startHost(int port, String password);
  Future<void> stopHost();
  Future<HostStatus> getHostStatus();

  Future<bool> connectClient(ConnectArgs args, AppSettings settings);
  Future<void> disconnectClient();
  Future<void> saveSessionLog(String peerAddr, bool enabled);
  Future<ClientStatus> getClientStatus();
  Future<void> updateConfig(StreamConfig cfg);
  Future<void> setPrivacyScreen(bool enabled);
  Future<void> lockWorkstation();
  Future<void> requestKeyframe();
  Future<void> sendClipboardText(String text);
  Future<void> setClipboardSync(bool enabled);
  Future<void> syncClipboardNow();

  void sendMouseAbs(double x, double y);
  void sendMouseRel(int dx, int dy);
  void sendMouseBtn(int button, bool pressed);
  void sendMouseWheel(double dx, double dy);
  void sendKey(int vk, bool pressed);
  void releaseAllKeys();

  Future<List<SessionLogEntry>> loadSessionLogs({int max = 100});
  Future<void> clearSessionLogs();
  Future<List<DiagEvent>> loadDiagnostics({int max = 200});
  Future<void> clearDiagnostics();
  Future<String> diagnosticsLogPath();

  Future<void> setMouseCapture(bool enabled, bool control);
  Future<void> setKeyboardHook(bool enabled);
  Future<void> setFullscreen(bool enabled);
  void setNativeCallbacks({
    void Function(String name)? onHotkey,
    void Function()? onFocusLost,
  });
}

// ---------------------------------------------------------------------------
// Windows FFI + MethodChannel Bridge
// ---------------------------------------------------------------------------

typedef _CInit = ffi.Int32 Function();
typedef _DInit = int Function();
typedef _CFreeStr = ffi.Void Function(ffi.Pointer<Utf8>);
typedef _DFreeStr = void Function(ffi.Pointer<Utf8>);
typedef _CGetStr = ffi.Pointer<Utf8> Function();
typedef _DGetStr = ffi.Pointer<Utf8> Function();
typedef _CGetStrU32 = ffi.Pointer<Utf8> Function(ffi.Uint32);
typedef _DGetStrU32 = ffi.Pointer<Utf8> Function(int);
typedef _CSaveJson = ffi.Int32 Function(ffi.Pointer<Utf8>);
typedef _DSaveJson = int Function(ffi.Pointer<Utf8>);
typedef _CRecordDev = ffi.Int32 Function(
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
);
typedef _DRecordDev = int Function(
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
);
typedef _CProbe = ffi.Int64 Function(ffi.Pointer<Utf8>, ffi.Uint32);
typedef _DProbe = int Function(ffi.Pointer<Utf8>, int);
typedef _CHostStart = ffi.Int32 Function(ffi.Uint16, ffi.Pointer<Utf8>);
typedef _DHostStart = int Function(int, ffi.Pointer<Utf8>);
typedef _CVoid = ffi.Void Function();
typedef _DVoid = void Function();
typedef _CInt = ffi.Int32 Function();
typedef _DInt = int Function();
typedef _CConnectEx = ffi.Int32 Function(
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Uint8,
  ffi.Uint8,
  ffi.Uint8,
  ffi.Uint8,
  ffi.Uint8,
  ffi.Uint8,
);
typedef _DConnectEx = int Function(
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  int,
  int,
  int,
  int,
  int,
  int,
);
typedef _CSendStr = ffi.Void Function(ffi.Pointer<Utf8>);
typedef _DSendStr = void Function(ffi.Pointer<Utf8>);
typedef _CSaveLog = ffi.Int32 Function(ffi.Pointer<Utf8>, ffi.Uint8);
typedef _DSaveLog = int Function(ffi.Pointer<Utf8>, int);
typedef _CUpdateCfg = ffi.Void Function(ffi.Uint8, ffi.Uint8, ffi.Uint8, ffi.Uint8);
typedef _DUpdateCfg = void Function(int, int, int, int);
typedef _CU8 = ffi.Void Function(ffi.Uint8);
typedef _DU8 = void Function(int);
typedef _CMouseAbs = ffi.Void Function(ffi.Float, ffi.Float);
typedef _DMouseAbs = void Function(double, double);
typedef _CMouseRel = ffi.Void Function(ffi.Int32, ffi.Int32);
typedef _DMouseRel = void Function(int, int);
typedef _CMouseBtn = ffi.Void Function(ffi.Uint8, ffi.Uint8);
typedef _DMouseBtn = void Function(int, int);
typedef _CMouseWheel = ffi.Void Function(ffi.Float, ffi.Float);
typedef _DMouseWheel = void Function(double, double);
typedef _CKey = ffi.Void Function(ffi.Uint16, ffi.Uint8);
typedef _DKey = void Function(int, int);

class WindowsRemoteBridge extends RemoteBridge {
  static const _channel = MethodChannel('com.gansxx.remotewindow/native');

  ffi.DynamicLibrary? _lib;
  late _DInit _init;
  late _DFreeStr _freeStr;
  late _DGetStrU32 _genPw;
  late _DGetStr _localIps;
  late _DGetStr _settingsGet;
  late _DSaveJson _settingsSave;
  late _DRecordDev _recordDev;
  late _DProbe _probe;
  late _DHostStart _hostStart;
  late _DVoid _hostStop;
  late _DGetStr _hostStatus;
  late _DConnectEx _connectEx;
  late _DVoid _disconnect;
  late _DSaveLog _saveLog;
  late _DGetStr _clientStatus;
  late _DUpdateCfg _updateCfg;
  late _DU8 _setPrivacy;
  late _DVoid _lockWs;
  late _DVoid _reqKf;
  late _DSendStr _sendClipboard;
  late _DU8 _setClipboardSync;
  late _DMouseAbs _mouseAbs;
  late _DMouseRel _mouseRel;
  late _DMouseBtn _mouseBtn;
  late _DMouseWheel _mouseWheel;
  late _DKey _sendKey;
  late _DVoid _releaseKeys;
  late _DGetStrU32 _logsGet;
  late _DInt _logsClear;
  late _DGetStrU32 _diagGet;
  late _DGetStr _diagPath;
  late _DInt _diagClear;
  late _DGetStr _appVer;

  void Function(String name)? _onHotkey;
  void Function()? _onFocusLost;

  @override
  bool get supportsHost => true;

  String _takeRustString(ffi.Pointer<Utf8> ptr) {
    if (ptr == ffi.nullptr) return '';
    try {
      return ptr.toDartString();
    } finally {
      _freeStr(ptr);
    }
  }

  @override
  Future<void> init() async {
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'onHotkey' && call.arguments is String) {
        _onHotkey?.call(call.arguments as String);
      } else if (call.method == 'onFocusLost') {
        _onFocusLost?.call();
      }
    });

    if (_lib != null) return;
    final exeDir = File(Platform.resolvedExecutable).parent.path;
    final localDll = '$exeDir${Platform.pathSeparator}remote_window.dll';
    final lib = File(localDll).existsSync()
        ? ffi.DynamicLibrary.open(localDll)
        : ffi.DynamicLibrary.open('remote_window.dll');
    _lib = lib;

    _init = lib.lookupFunction<_CInit, _DInit>('rw_init');
    _freeStr = lib.lookupFunction<_CFreeStr, _DFreeStr>('rw_free_string');
    _genPw = lib.lookupFunction<_CGetStrU32, _DGetStrU32>('rw_generate_password');
    _localIps = lib.lookupFunction<_CGetStr, _DGetStr>('rw_local_ips_json');
    _settingsGet = lib.lookupFunction<_CGetStr, _DGetStr>('rw_settings_get_json');
    _settingsSave = lib.lookupFunction<_CSaveJson, _DSaveJson>('rw_settings_save_json');
    _recordDev = lib.lookupFunction<_CRecordDev, _DRecordDev>('rw_device_record_connected');
    _probe = lib.lookupFunction<_CProbe, _DProbe>('rw_probe_udp');
    _hostStart = lib.lookupFunction<_CHostStart, _DHostStart>('rw_host_start');
    _hostStop = lib.lookupFunction<_CVoid, _DVoid>('rw_host_stop');
    _hostStatus = lib.lookupFunction<_CGetStr, _DGetStr>('rw_host_status_json');
    _connectEx = lib.lookupFunction<_CConnectEx, _DConnectEx>('rw_client_connect_ex');
    _disconnect = lib.lookupFunction<_CVoid, _DVoid>('rw_client_disconnect');
    _saveLog = lib.lookupFunction<_CSaveLog, _DSaveLog>('rw_client_save_session_log');
    _clientStatus = lib.lookupFunction<_CGetStr, _DGetStr>('rw_client_status_json');
    _updateCfg = lib.lookupFunction<_CUpdateCfg, _DUpdateCfg>('rw_client_update_config');
    _setPrivacy = lib.lookupFunction<_CU8, _DU8>('rw_client_set_privacy_screen');
    _lockWs = lib.lookupFunction<_CVoid, _DVoid>('rw_client_lock_workstation');
    _reqKf = lib.lookupFunction<_CVoid, _DVoid>('rw_client_request_keyframe');
    _sendClipboard = lib.lookupFunction<_CSendStr, _DSendStr>('rw_client_send_clipboard');
    _setClipboardSync = lib.lookupFunction<_CU8, _DU8>('rw_client_set_clipboard_sync');
    _mouseAbs = lib.lookupFunction<_CMouseAbs, _DMouseAbs>('rw_client_send_mouse_abs');
    _mouseRel = lib.lookupFunction<_CMouseRel, _DMouseRel>('rw_client_send_mouse_rel');
    _mouseBtn = lib.lookupFunction<_CMouseBtn, _DMouseBtn>('rw_client_send_mouse_btn');
    _mouseWheel = lib.lookupFunction<_CMouseWheel, _DMouseWheel>('rw_client_send_mouse_wheel');
    _sendKey = lib.lookupFunction<_CKey, _DKey>('rw_client_send_key');
    _releaseKeys = lib.lookupFunction<_CVoid, _DVoid>('rw_client_release_all_keys');
    _logsGet = lib.lookupFunction<_CGetStrU32, _DGetStrU32>('rw_logs_get_json');
    _logsClear = lib.lookupFunction<_CInt, _DInt>('rw_logs_clear');
    _diagGet = lib.lookupFunction<_CGetStrU32, _DGetStrU32>('rw_diagnostics_get_json');
    _diagPath = lib.lookupFunction<_CGetStr, _DGetStr>('rw_diagnostics_log_path');
    _diagClear = lib.lookupFunction<_CInt, _DInt>('rw_diagnostics_clear');
    _appVer = lib.lookupFunction<_CGetStr, _DGetStr>('rw_app_version');
    _init();
  }

  @override
  Future<int> initTexture() async =>
      await _channel.invokeMethod<int>('initTexture') ?? -1;

  @override
  Future<void> disposeTexture() async {
    await _channel.invokeMethod<bool>('disposeTexture');
  }

  @override
  Future<String> appVersion() async => _takeRustString(_appVer());

  @override
  Future<String> generatePassword(int len) async => _takeRustString(_genPw(len));

  @override
  Future<List<String>> localIps() async {
    final raw = _takeRustString(_localIps());
    final list = jsonDecode(raw) as List<dynamic>;
    return list.map((e) => e.toString()).toList();
  }

  @override
  Future<AppSettings> loadSettings() async {
    final raw = _takeRustString(_settingsGet());
    return AppSettings.fromJson(jsonDecode(raw) as Map<String, dynamic>);
  }

  @override
  Future<bool> saveSettings(AppSettings settings) async {
    final ptr = jsonEncode(settings.toJson()).toNativeUtf8();
    try {
      return _settingsSave(ptr) == 0;
    } finally {
      calloc.free(ptr);
    }
  }

  @override
  Future<void> recordConnectedDevice(
    String name,
    String addr,
    String resolution,
    String password,
    String trustToken,
  ) async {
    final pName = name.toNativeUtf8();
    final pAddr = addr.toNativeUtf8();
    final pRes = resolution.toNativeUtf8();
    final pPw = password.toNativeUtf8();
    final pTok = trustToken.toNativeUtf8();
    try {
      _recordDev(pName, pAddr, pRes, pPw, pTok);
    } finally {
      calloc.free(pName);
      calloc.free(pAddr);
      calloc.free(pRes);
      calloc.free(pPw);
      calloc.free(pTok);
    }
  }

  @override
  Future<int> probeUdp(String addr, {int timeoutMs = 1200}) async {
    final p = addr.toNativeUtf8();
    try {
      return _probe(p, timeoutMs);
    } finally {
      calloc.free(p);
    }
  }

  @override
  Future<int> probeTcp(String addr, {int timeoutMs = 1200}) async {
    final t = addr.trim();
    final idx = t.lastIndexOf(':');
    final host = idx > 0 ? t.substring(0, idx) : t;
    final port = idx > 0 ? (int.tryParse(t.substring(idx + 1)) ?? 33990) : 33990;
    final sw = Stopwatch()..start();
    try {
      final sock = await Socket.connect(host, port, timeout: Duration(milliseconds: timeoutMs));
      await sock.close();
      return sw.elapsedMilliseconds;
    } catch (_) {
      return -1;
    }
  }

  @override
  Future<bool> startHost(int port, String password) async {
    final p = password.toNativeUtf8();
    try {
      return _hostStart(port, p) == 0;
    } finally {
      calloc.free(p);
    }
  }

  @override
  Future<void> stopHost() async => _hostStop();

  @override
  Future<HostStatus> getHostStatus() async {
    final raw = _takeRustString(_hostStatus());
    return HostStatus.fromJson(jsonDecode(raw) as Map<String, dynamic>);
  }

  @override
  Future<bool> connectClient(ConnectArgs args, AppSettings settings) async {
    final pAddr = args.addr.toNativeUtf8();
    final pPw = args.password.toNativeUtf8();
    final tok = args.trustToken ??
        settings.devices
            .where((d) => d.addr.toLowerCase() == args.addr.toLowerCase())
            .map((d) => d.trustToken ?? '')
            .firstWhere((e) => e.isNotEmpty, orElse: () => '');
    final pTok = tok.toNativeUtf8();
    final pCid = settings.clientId.toNativeUtf8();
    final transportByte = args.transportMode.toLowerCase() == 'tcp' ? 1 : 0;
    try {
      return _connectEx(
            pAddr,
            pPw,
            pTok,
            pCid,
            args.config.jpegQuality,
            args.config.targetFps,
            args.config.scalePercent,
            args.config.audioEnabled ? 1 : 0,
            transportByte,
            args.clipboardSyncEnabled ? 1 : 0,
          ) ==
          0;
    } finally {
      calloc.free(pAddr);
      calloc.free(pPw);
      calloc.free(pTok);
      calloc.free(pCid);
    }
  }

  @override
  Future<void> disconnectClient() async => _disconnect();

  @override
  Future<void> saveSessionLog(String peerAddr, bool enabled) async {
    final p = peerAddr.toNativeUtf8();
    try {
      _saveLog(p, enabled ? 1 : 0);
    } finally {
      calloc.free(p);
    }
  }

  @override
  Future<ClientStatus> getClientStatus() async {
    final raw = _takeRustString(_clientStatus());
    return ClientStatus.fromJson(jsonDecode(raw) as Map<String, dynamic>);
  }

  @override
  Future<void> updateConfig(StreamConfig cfg) async {
    _updateCfg(cfg.jpegQuality, cfg.targetFps, cfg.scalePercent, cfg.audioEnabled ? 1 : 0);
  }

  @override
  Future<void> setPrivacyScreen(bool enabled) async => _setPrivacy(enabled ? 1 : 0);

  @override
  Future<void> lockWorkstation() async => _lockWs();

  @override
  Future<void> requestKeyframe() async => _reqKf();

  @override
  Future<void> sendClipboardText(String text) async {
    final p = text.toNativeUtf8();
    try {
      _sendClipboard(p);
    } finally {
      calloc.free(p);
    }
  }

  @override
  Future<void> setClipboardSync(bool enabled) async =>
      _setClipboardSync(enabled ? 1 : 0);

  @override
  Future<void> syncClipboardNow() async {
    final data = await Clipboard.getData(Clipboard.kTextPlain);
    final text = data?.text;
    if (text != null && text.isNotEmpty) {
      await sendClipboardText(text);
    }
  }

  @override
  void sendMouseAbs(double x, double y) => _mouseAbs(x, y);

  @override
  void sendMouseRel(int dx, int dy) => _mouseRel(dx, dy);

  @override
  void sendMouseBtn(int button, bool pressed) => _mouseBtn(button, pressed ? 1 : 0);

  @override
  void sendMouseWheel(double dx, double dy) => _mouseWheel(dx, dy);

  @override
  void sendKey(int vk, bool pressed) => _sendKey(vk, pressed ? 1 : 0);

  @override
  void releaseAllKeys() => _releaseKeys();

  @override
  Future<List<SessionLogEntry>> loadSessionLogs({int max = 100}) async {
    final raw = _takeRustString(_logsGet(max));
    return (jsonDecode(raw) as List<dynamic>)
        .whereType<Map<String, dynamic>>()
        .map(SessionLogEntry.fromJson)
        .toList();
  }

  @override
  Future<void> clearSessionLogs() async => _logsClear();

  @override
  Future<List<DiagEvent>> loadDiagnostics({int max = 200}) async {
    final raw = _takeRustString(_diagGet(max));
    return (jsonDecode(raw) as List<dynamic>)
        .whereType<Map<String, dynamic>>()
        .map(DiagEvent.fromJson)
        .toList();
  }

  @override
  Future<void> clearDiagnostics() async => _diagClear();

  @override
  Future<String> diagnosticsLogPath() async => _takeRustString(_diagPath());

  @override
  Future<void> setMouseCapture(bool enabled, bool control) async {
    await _channel.invokeMethod('setMouseCapture', {'enabled': enabled, 'control': control});
  }

  @override
  Future<void> setKeyboardHook(bool enabled) async {
    await _channel.invokeMethod('setKeyboardHook', {'enabled': enabled});
  }

  @override
  Future<void> setFullscreen(bool enabled) async {
    await _channel.invokeMethod('setFullscreen', {'enabled': enabled});
  }

  @override
  void setNativeCallbacks({
    void Function(String name)? onHotkey,
    void Function()? onFocusLost,
  }) {
    _onHotkey = onHotkey;
    _onFocusLost = onFocusLost;
  }
}

// ---------------------------------------------------------------------------
// Android MethodChannel Bridge
// ---------------------------------------------------------------------------

class AndroidRemoteBridge extends RemoteBridge {
  static const _channel = MethodChannel('com.gansxx.remotewindow/native');
  static const _prefsKey = 'rw_android_settings_v1';

  @override
  bool get supportsHost => false;

  @override
  Future<void> init() async {}

  @override
  Future<int> initTexture() async =>
      await _channel.invokeMethod<int>('initTexture') ?? -1;

  @override
  Future<void> disposeTexture() async {
    await _channel.invokeMethod('disposeTexture');
  }

  @override
  Future<String> appVersion() async => '0.1.0';

  @override
  Future<String> generatePassword(int len) async => '123456';

  @override
  Future<List<String>> localIps() async => const [];

  @override
  Future<AppSettings> loadSettings() async {
    final prefs = await SharedPreferences.getInstance();
    final raw = prefs.getString(_prefsKey);
    if (raw != null && raw.isNotEmpty) {
      return AppSettings.fromJson(jsonDecode(raw) as Map<String, dynamic>);
    }
    final cid = 'android-${DateTime.now().millisecondsSinceEpoch}';
    final s = AppSettings(clientId: cid);
    await saveSettings(s);
    return s;
  }

  @override
  Future<bool> saveSettings(AppSettings settings) async {
    final prefs = await SharedPreferences.getInstance();
    return prefs.setString(_prefsKey, jsonEncode(settings.toJson()));
  }

  @override
  Future<void> recordConnectedDevice(
    String name,
    String addr,
    String resolution,
    String password,
    String trustToken,
  ) async {
    final s = await loadSettings();
    final idx = s.devices.indexWhere((d) => d.addr.toLowerCase() == addr.toLowerCase());
    if (idx >= 0) {
      if (name.isNotEmpty) s.devices[idx].name = name;
      if (resolution.isNotEmpty) s.devices[idx].lastResolution = resolution;
      if (password.isNotEmpty) s.devices[idx].savedPassword = password;
      if (trustToken.isNotEmpty) s.devices[idx].trustToken = trustToken;
      s.devices[idx].lastConnected = 'unix:${DateTime.now().millisecondsSinceEpoch ~/ 1000}';
    } else {
      s.devices.insert(
        0,
        DeviceEntry(
          id: 'dev-${DateTime.now().millisecondsSinceEpoch}',
          name: name.isNotEmpty ? name : addr,
          addr: addr,
          savedPassword: password.isNotEmpty ? password : null,
          trustToken: trustToken.isNotEmpty ? trustToken : null,
          lastResolution: resolution.isNotEmpty ? resolution : null,
          lastConnected: 'unix:${DateTime.now().millisecondsSinceEpoch ~/ 1000}',
        ),
      );
    }
    await saveSettings(s);
  }

  @override
  Future<int> probeUdp(String addr, {int timeoutMs = 1200}) async =>
      await _channel.invokeMethod<int>('probeUdp', {'addr': addr, 'timeoutMs': timeoutMs}) ?? -1;

  @override
  Future<int> probeTcp(String addr, {int timeoutMs = 1200}) async =>
      await _channel.invokeMethod<int>('probeTcp', {'addr': addr, 'timeoutMs': timeoutMs}) ?? -1;

  @override
  Future<bool> startHost(int port, String password) async => false;

  @override
  Future<void> stopHost() async {}

  @override
  Future<HostStatus> getHostStatus() async => const HostStatus();

  @override
  Future<bool> connectClient(ConnectArgs args, AppSettings settings) async {
    final tok = args.trustToken ??
        settings.devices
            .where((d) => d.addr.toLowerCase() == args.addr.toLowerCase())
            .map((d) => d.trustToken ?? '')
            .firstWhere((e) => e.isNotEmpty, orElse: () => '');
    return await _channel.invokeMethod<bool>('connect', {
          'addr': args.addr,
          'password': args.password,
          'trustToken': tok.isEmpty ? null : tok,
          'clientId': settings.clientId,
          'quality': args.config.jpegQuality,
          'fps': args.config.targetFps,
          'scalePercent': args.config.scalePercent,
          'audioEnabled': args.config.audioEnabled,
          'transportMode': args.transportMode,
          'clipboardSync': args.clipboardSyncEnabled,
        }) ??
        false;
  }

  @override
  Future<void> disconnectClient() async {
    await _channel.invokeMethod('disconnect');
  }

  @override
  Future<void> saveSessionLog(String peerAddr, bool enabled) async {
    await _channel.invokeMethod('saveSessionLog', {'enabled': enabled});
  }

  @override
  Future<ClientStatus> getClientStatus() async {
    final raw = await _channel.invokeMethod<String>('getClientStatus') ?? '{}';
    return ClientStatus.fromJson(jsonDecode(raw) as Map<String, dynamic>);
  }

  @override
  Future<void> updateConfig(StreamConfig cfg) async {
    await _channel.invokeMethod('updateConfig', {
      'quality': cfg.jpegQuality,
      'fps': cfg.targetFps,
      'scalePercent': cfg.scalePercent,
      'audioEnabled': cfg.audioEnabled,
    });
  }

  @override
  Future<void> setPrivacyScreen(bool enabled) async {
    await _channel.invokeMethod('setPrivacyScreen', {'enabled': enabled});
  }

  @override
  Future<void> lockWorkstation() async {
    await _channel.invokeMethod('lockWorkstation');
  }

  @override
  Future<void> requestKeyframe() async {
    await _channel.invokeMethod('requestKeyframe');
  }

  @override
  Future<void> sendClipboardText(String text) async {
    await _channel.invokeMethod('sendClipboardText', {'text': text});
  }

  @override
  Future<void> setClipboardSync(bool enabled) async {
    await _channel.invokeMethod('setClipboardSync', {'enabled': enabled});
  }

  @override
  Future<void> syncClipboardNow() async {
    await _channel.invokeMethod('syncClipboardNow');
  }

  @override
  void sendMouseAbs(double x, double y) {
    _channel.invokeMethod('sendMouseAbs', {'x': x, 'y': y});
  }

  @override
  void sendMouseRel(int dx, int dy) {
    _channel.invokeMethod('sendMouseRel', {'dx': dx, 'dy': dy});
  }

  @override
  void sendMouseBtn(int button, bool pressed) {
    _channel.invokeMethod('sendMouseBtn', {'button': button, 'pressed': pressed});
  }

  @override
  void sendMouseWheel(double dx, double dy) {
    _channel.invokeMethod('sendMouseWheel', {'dx': dx, 'dy': dy});
  }

  @override
  void sendKey(int vk, bool pressed) {
    _channel.invokeMethod('sendKey', {'vk': vk, 'pressed': pressed});
  }

  @override
  void releaseAllKeys() {
    _channel.invokeMethod('releaseAllKeys');
  }

  @override
  Future<List<SessionLogEntry>> loadSessionLogs({int max = 100}) async {
    final raw = await _channel.invokeMethod<String>('getSessionsJson', {'max': max}) ?? '[]';
    return (jsonDecode(raw) as List<dynamic>)
        .whereType<Map<String, dynamic>>()
        .map(SessionLogEntry.fromJson)
        .toList();
  }

  @override
  Future<void> clearSessionLogs() async {
    await _channel.invokeMethod('clearSessions');
  }

  @override
  Future<List<DiagEvent>> loadDiagnostics({int max = 200}) async {
    final raw = await _channel.invokeMethod<String>('getDiagnosticsJson', {'max': max}) ?? '[]';
    return (jsonDecode(raw) as List<dynamic>)
        .whereType<Map<String, dynamic>>()
        .map(DiagEvent.fromJson)
        .toList();
  }

  @override
  Future<void> clearDiagnostics() async {
    await _channel.invokeMethod('clearDiagnostics');
  }

  @override
  Future<String> diagnosticsLogPath() async =>
      await _channel.invokeMethod<String>('getLogsPath') ?? '';

  @override
  Future<void> setMouseCapture(bool enabled, bool control) async {}

  @override
  Future<void> setKeyboardHook(bool enabled) async {}

  @override
  Future<void> setFullscreen(bool enabled) async {
    if (enabled) {
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
    } else {
      await SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
    }
  }

  @override
  void setNativeCallbacks({
    void Function(String name)? onHotkey,
    void Function()? onFocusLost,
  }) {}
}
