class StreamConfig {
  const StreamConfig({
    this.jpegQuality = 70,
    this.targetFps = 30,
    this.scalePercent = 75,
    this.audioEnabled = true,
  });

  final int jpegQuality;
  final int targetFps;
  final int scalePercent;
  final bool audioEnabled;

  StreamConfig copyWith({
    int? jpegQuality,
    int? targetFps,
    int? scalePercent,
    bool? audioEnabled,
  }) {
    return StreamConfig(
      jpegQuality: jpegQuality ?? this.jpegQuality,
      targetFps: targetFps ?? this.targetFps,
      scalePercent: scalePercent ?? this.scalePercent,
      audioEnabled: audioEnabled ?? this.audioEnabled,
    );
  }

  Map<String, dynamic> toJson() => {
        'jpeg_quality': jpegQuality,
        'target_fps': targetFps,
        'scale_percent': scalePercent,
        'audio_enabled': audioEnabled,
      };
}

class HostStatus {
  const HostStatus({
    this.running = false,
    this.listeningAddr = '',
    this.transportProto = '',
    this.activeClient,
    this.linkMode,
    this.captureEngine,
    this.screenWidth = 0,
    this.screenHeight = 0,
    this.fps = 0,
    this.kbps = 0,
    this.effectiveQuality = 0,
    this.fecGroupSize = 0,
    this.audioActive = false,
    this.audioKbps = 0,
    this.privacyScreenActive = false,
    this.codecMode = '',
    this.dxgiRecreateCount = 0,
    this.gdiFallbackCount = 0,
    this.lastError,
  });

  final bool running;
  final String listeningAddr;
  final String transportProto;
  final String? activeClient;
  final String? linkMode;
  final String? captureEngine;
  final int screenWidth;
  final int screenHeight;
  final double fps;
  final double kbps;
  final int effectiveQuality;
  final int fecGroupSize;
  final bool audioActive;
  final double audioKbps;
  final bool privacyScreenActive;
  final String codecMode;
  final int dxgiRecreateCount;
  final int gdiFallbackCount;
  final String? lastError;

  factory HostStatus.fromJson(Map<String, dynamic> j) => HostStatus(
        running: j['running'] == true,
        listeningAddr: (j['listening_addr'] ?? '').toString(),
        transportProto: (j['transport_proto'] ?? '').toString(),
        activeClient: j['active_client']?.toString(),
        linkMode: j['link_mode']?.toString(),
        captureEngine: j['capture_engine']?.toString(),
        screenWidth: (j['screen_width'] as num?)?.toInt() ?? 0,
        screenHeight: (j['screen_height'] as num?)?.toInt() ?? 0,
        fps: (j['fps'] as num?)?.toDouble() ?? 0,
        kbps: (j['kbps'] as num?)?.toDouble() ?? 0,
        effectiveQuality: (j['effective_quality'] as num?)?.toInt() ?? 0,
        fecGroupSize: (j['fec_group_size'] as num?)?.toInt() ?? 0,
        audioActive: j['audio_active'] == true,
        audioKbps: (j['audio_kbps'] as num?)?.toDouble() ?? 0,
        privacyScreenActive: j['privacy_screen_active'] == true,
        codecMode: (j['codec_mode'] ?? '').toString(),
        dxgiRecreateCount: (j['dxgi_recreate_count'] as num?)?.toInt() ?? 0,
        gdiFallbackCount: (j['gdi_fallback_count'] as num?)?.toInt() ?? 0,
        lastError: j['last_error']?.toString(),
      );
}

class ClientStatus {
  const ClientStatus({
    this.phase = 'Idle',
    this.error,
    this.hostName = '',
    this.captureWidth = 0,
    this.captureHeight = 0,
    this.encodedWidth = 0,
    this.encodedHeight = 0,
    this.linkMode = '',
    this.peerAddr = '',
    this.protocolLabel = 'UDP v4',
    this.fps = 0,
    this.avgFps = 0,
    this.rttMs,
    this.kbps = 0,
    this.lossRatePct = 0,
    this.effectiveQuality = 0,
    this.fecGroupSize = 0,
    this.fecRecoveredShards = 0,
    this.audioActive = false,
    this.audioKbps = 0,
    this.totalRxBytes = 0,
    this.totalTxBytes = 0,
    this.privacyScreenActive = false,
    this.issuedTrustToken,
    this.codecMode = '',
    this.flickerEventCount = 0,
    this.blackFrameSkippedCount = 0,
    this.keyframeRequestCount = 0,
    this.keyframeStormCount = 0,
    this.abandonedFrames = 0,
    this.decodeP95Ms = 0,
    this.renderMaxGapMs = 0,
    this.nackSentCount = 0,
    this.freezeHoldCount = 0,
    this.clipboardSyncCount = 0,
  });

  final String phase;
  final String? error;
  final String hostName;
  final int captureWidth;
  final int captureHeight;
  final int encodedWidth;
  final int encodedHeight;
  final String linkMode;
  final String peerAddr;
  final String protocolLabel;
  final double fps;
  final double avgFps;
  final int? rttMs;
  final double kbps;
  final double lossRatePct;
  final int effectiveQuality;
  final int fecGroupSize;
  final int fecRecoveredShards;
  final bool audioActive;
  final double audioKbps;
  final int totalRxBytes;
  final int totalTxBytes;
  final bool privacyScreenActive;
  final String? issuedTrustToken;
  final String codecMode;
  final int flickerEventCount;
  final int blackFrameSkippedCount;
  final int keyframeRequestCount;
  final int keyframeStormCount;
  final int abandonedFrames;
  final double decodeP95Ms;
  final int renderMaxGapMs;
  final int nackSentCount;
  final int freezeHoldCount;
  final int clipboardSyncCount;

  factory ClientStatus.fromJson(Map<String, dynamic> j) => ClientStatus(
        phase: (j['phase'] ?? 'Idle').toString(),
        error: j['error']?.toString(),
        hostName: (j['host_name'] ?? '').toString(),
        captureWidth: (j['capture_width'] as num?)?.toInt() ?? 0,
        captureHeight: (j['capture_height'] as num?)?.toInt() ?? 0,
        encodedWidth: (j['encoded_width'] as num?)?.toInt() ?? 0,
        encodedHeight: (j['encoded_height'] as num?)?.toInt() ?? 0,
        linkMode: (j['link_mode'] ?? '').toString(),
        peerAddr: (j['peer_addr'] ?? '').toString(),
        protocolLabel: (j['protocol_label'] ?? 'UDP v4').toString(),
        fps: (j['fps'] as num?)?.toDouble() ?? 0,
        avgFps: (j['avg_fps'] as num?)?.toDouble() ?? 0,
        rttMs: (j['rtt_ms'] as num?)?.toInt(),
        kbps: (j['kbps'] as num?)?.toDouble() ?? 0,
        lossRatePct: (j['loss_rate_pct'] as num?)?.toDouble() ?? 0,
        effectiveQuality: (j['effective_quality'] as num?)?.toInt() ?? 0,
        fecGroupSize: (j['fec_group_size'] as num?)?.toInt() ?? 0,
        fecRecoveredShards: (j['fec_recovered_shards'] as num?)?.toInt() ?? 0,
        audioActive: j['audio_active'] == true,
        audioKbps: (j['audio_kbps'] as num?)?.toDouble() ?? 0,
        totalRxBytes: (j['total_rx_bytes'] as num?)?.toInt() ?? 0,
        totalTxBytes: (j['total_tx_bytes'] as num?)?.toInt() ?? 0,
        privacyScreenActive: j['privacy_screen_active'] == true,
        issuedTrustToken: j['issued_trust_token']?.toString(),
        codecMode: (j['codec_mode'] ?? '').toString(),
        flickerEventCount: (j['flicker_event_count'] as num?)?.toInt() ?? 0,
        blackFrameSkippedCount:
            (j['black_frame_skipped_count'] as num?)?.toInt() ?? 0,
        keyframeRequestCount:
            (j['keyframe_request_count'] as num?)?.toInt() ?? 0,
        keyframeStormCount: (j['keyframe_storm_count'] as num?)?.toInt() ?? 0,
        abandonedFrames: (j['abandoned_frames'] as num?)?.toInt() ?? 0,
        decodeP95Ms: (j['decode_p95_ms'] as num?)?.toDouble() ?? 0,
        renderMaxGapMs: (j['render_max_gap_ms'] as num?)?.toInt() ?? 0,
        nackSentCount: (j['nack_sent_count'] as num?)?.toInt() ?? 0,
        freezeHoldCount: (j['freeze_hold_count'] as num?)?.toInt() ?? 0,
        clipboardSyncCount: (j['clipboard_sync_count'] as num?)?.toInt() ?? 0,
      );
}

class DeviceEntry {
  DeviceEntry({
    required this.id,
    required this.name,
    required this.addr,
    this.savedPassword,
    this.trustToken,
    this.lastResolution,
    this.lastConnected,
  });

  final String id;
  String name;
  String addr;
  String? savedPassword;
  String? trustToken;
  String? lastResolution;
  String? lastConnected;

  bool get isPasswordless =>
      (trustToken != null && trustToken!.isNotEmpty) ||
      (savedPassword != null && savedPassword!.isNotEmpty);

  factory DeviceEntry.fromJson(Map<String, dynamic> j) => DeviceEntry(
        id: (j['id'] ?? '').toString(),
        name: (j['name'] ?? '').toString(),
        addr: (j['addr'] ?? '').toString(),
        savedPassword: j['saved_password']?.toString(),
        trustToken: j['trust_token']?.toString(),
        lastResolution: j['last_resolution']?.toString(),
        lastConnected: j['last_connected']?.toString(),
      );

  Map<String, dynamic> toJson() => {
        'id': id,
        'name': name,
        'addr': addr,
        'saved_password': savedPassword,
        'trust_token': trustToken,
        'last_resolution': lastResolution,
        'last_connected': lastConnected,
      };
}

class TrustedClient {
  TrustedClient({
    required this.clientId,
    required this.clientName,
    required this.tokenHex,
    required this.grantedAt,
  });

  final String clientId;
  final String clientName;
  final String tokenHex;
  final String grantedAt;

  factory TrustedClient.fromJson(Map<String, dynamic> j) => TrustedClient(
        clientId: (j['client_id'] ?? '').toString(),
        clientName: (j['client_name'] ?? '').toString(),
        tokenHex: (j['token_hex'] ?? '').toString(),
        grantedAt: (j['granted_at'] ?? '').toString(),
      );

  Map<String, dynamic> toJson() => {
        'client_id': clientId,
        'client_name': clientName,
        'token_hex': tokenHex,
        'granted_at': grantedAt,
      };
}

class AppSettings {
  AppSettings({
    this.autoStartHost = false,
    this.hostPort = 33990,
    this.rememberHostPassword = true,
    this.hostPassword = '',
    this.audioEnabled = true,
    this.sessionLoggingEnabled = true,
    this.minimizeToTrayOnClose = true,
    this.preferredTransport = 'udp',
    this.clipboardSyncEnabled = true,
    this.clientId = '',
    List<DeviceEntry>? devices,
    List<TrustedClient>? trustedClients,
  })  : devices = devices ?? [],
        trustedClients = trustedClients ?? [];

  bool autoStartHost;
  int hostPort;
  bool rememberHostPassword;
  String hostPassword;
  bool audioEnabled;
  bool sessionLoggingEnabled;
  bool minimizeToTrayOnClose;
  String preferredTransport;
  bool clipboardSyncEnabled;
  String clientId;
  List<DeviceEntry> devices;
  List<TrustedClient> trustedClients;

  factory AppSettings.fromJson(Map<String, dynamic> j) => AppSettings(
        autoStartHost: j['auto_start_host'] == true,
        hostPort: (j['host_port'] as num?)?.toInt() ?? 33990,
        rememberHostPassword: j['remember_host_password'] != false,
        hostPassword: (j['host_password'] ?? '').toString(),
        audioEnabled: j['audio_enabled'] != false,
        sessionLoggingEnabled: j['session_logging_enabled'] != false,
        minimizeToTrayOnClose: j['minimize_to_tray_on_close'] != false,
        preferredTransport:
            (j['preferred_transport'] ?? 'udp').toString().toLowerCase() == 'tcp'
                ? 'tcp'
                : 'udp',
        clipboardSyncEnabled: j['clipboard_sync_enabled'] != false,
        clientId: (j['client_id'] ?? '').toString(),
        devices: (j['devices'] as List<dynamic>?)
                ?.whereType<Map<String, dynamic>>()
                .map(DeviceEntry.fromJson)
                .toList() ??
            [],
        trustedClients: (j['trusted_clients'] as List<dynamic>?)
                ?.whereType<Map<String, dynamic>>()
                .map(TrustedClient.fromJson)
                .toList() ??
            [],
      );

  Map<String, dynamic> toJson() => {
        'auto_start_host': autoStartHost,
        'host_port': hostPort,
        'remember_host_password': rememberHostPassword,
        'host_password': hostPassword,
        'audio_enabled': audioEnabled,
        'session_logging_enabled': sessionLoggingEnabled,
        'minimize_to_tray_on_close': minimizeToTrayOnClose,
        'preferred_transport': preferredTransport,
        'clipboard_sync_enabled': clipboardSyncEnabled,
        'client_id': clientId,
        'devices': devices.map((e) => e.toJson()).toList(),
        'trusted_clients': trustedClients.map((e) => e.toJson()).toList(),
      };
}

class SessionLogEntry {
  const SessionLogEntry({
    this.startedAt = '',
    this.endedAt = '',
    this.durationSecs = 0,
    this.hostName = '',
    this.peerAddr = '',
    this.linkMode = '',
    this.avgFps = 0,
    this.avgLossPct = 0,
    this.avgRxKbps = 0,
    this.avgTxKbps = 0,
    this.totalRxBytes = 0,
    this.totalTxBytes = 0,
    this.avgRttMs,
    this.codecMode = '',
    this.flickerEventCount = 0,
    this.blackFrameSkippedCount = 0,
    this.dxgiRecreateCount = 0,
    this.gdiFallbackCount = 0,
    this.keyframeRequestCount = 0,
    this.keyframeStormCount = 0,
    this.fecRecoveredShards = 0,
    this.abandonedFrames = 0,
    this.decodeP95Ms = 0,
    this.renderMaxGapMs = 0,
    this.inputReorderCount = 0,
  });

  final String startedAt;
  final String endedAt;
  final double durationSecs;
  final String hostName;
  final String peerAddr;
  final String linkMode;
  final double avgFps;
  final double avgLossPct;
  final double avgRxKbps;
  final double avgTxKbps;
  final int totalRxBytes;
  final int totalTxBytes;
  final double? avgRttMs;
  final String codecMode;
  final int flickerEventCount;
  final int blackFrameSkippedCount;
  final int dxgiRecreateCount;
  final int gdiFallbackCount;
  final int keyframeRequestCount;
  final int keyframeStormCount;
  final int fecRecoveredShards;
  final int abandonedFrames;
  final double decodeP95Ms;
  final int renderMaxGapMs;
  final int inputReorderCount;

  factory SessionLogEntry.fromJson(Map<String, dynamic> j) => SessionLogEntry(
        startedAt: (j['started_at'] ?? '').toString(),
        endedAt: (j['ended_at'] ?? '').toString(),
        durationSecs: (j['duration_secs'] as num?)?.toDouble() ?? 0,
        hostName: (j['host_name'] ?? '').toString(),
        peerAddr: (j['peer_addr'] ?? '').toString(),
        linkMode: (j['link_mode'] ?? '').toString(),
        avgFps: (j['avg_fps'] as num?)?.toDouble() ?? 0,
        avgLossPct: (j['avg_loss_pct'] as num?)?.toDouble() ?? 0,
        avgRxKbps: (j['avg_rx_kbps'] as num?)?.toDouble() ?? 0,
        avgTxKbps: (j['avg_tx_kbps'] as num?)?.toDouble() ?? 0,
        totalRxBytes: (j['total_rx_bytes'] as num?)?.toInt() ?? 0,
        totalTxBytes: (j['total_tx_bytes'] as num?)?.toInt() ?? 0,
        avgRttMs: (j['avg_rtt_ms'] as num?)?.toDouble(),
        codecMode: (j['codec_mode'] ?? 'JPEG').toString(),
        flickerEventCount: (j['flicker_event_count'] as num?)?.toInt() ?? 0,
        blackFrameSkippedCount:
            (j['black_frame_skipped_count'] as num?)?.toInt() ?? 0,
        dxgiRecreateCount: (j['dxgi_recreate_count'] as num?)?.toInt() ?? 0,
        gdiFallbackCount: (j['gdi_fallback_count'] as num?)?.toInt() ?? 0,
        keyframeRequestCount:
            (j['keyframe_request_count'] as num?)?.toInt() ?? 0,
        keyframeStormCount: (j['keyframe_storm_count'] as num?)?.toInt() ?? 0,
        fecRecoveredShards: (j['fec_recovered_shards'] as num?)?.toInt() ?? 0,
        abandonedFrames: (j['abandoned_frames'] as num?)?.toInt() ?? 0,
        decodeP95Ms: (j['decode_p95_ms'] as num?)?.toDouble() ?? 0,
        renderMaxGapMs: (j['render_max_gap_ms'] as num?)?.toInt() ?? 0,
        inputReorderCount: (j['input_reorder_count'] as num?)?.toInt() ?? 0,
      );
}

class DiagEvent {
  const DiagEvent({
    required this.tsMs,
    required this.category,
    required this.severity,
    required this.code,
    required this.message,
    this.metrics = const {},
  });

  final int tsMs;
  final String category;
  final String severity;
  final String code;
  final String message;
  final Map<String, dynamic> metrics;

  factory DiagEvent.fromJson(Map<String, dynamic> j) => DiagEvent(
        tsMs: (j['ts_ms'] as num?)?.toInt() ?? 0,
        category: (j['category'] ?? '').toString(),
        severity: (j['severity'] ?? 'info').toString(),
        code: (j['code'] ?? '').toString(),
        message: (j['message'] ?? '').toString(),
        metrics: j['metrics'] is Map<String, dynamic>
            ? j['metrics'] as Map<String, dynamic>
            : const {},
      );

  static List<DiagEvent> filterByCategory(
      List<DiagEvent> events, String filter) {
    if (filter == 'all') return events;
    if (filter == 'capture_codec') {
      return events
          .where((e) => e.category == 'capture' || e.category == 'codec')
          .toList();
    }
    return events.where((e) => e.category == filter).toList();
  }
}

class ConnectArgs {
  const ConnectArgs({
    required this.addr,
    required this.password,
    this.trustToken,
    required this.config,
    this.transportMode = 'udp',
    this.clipboardSyncEnabled = true,
  });

  final String addr;
  final String password;
  final String? trustToken;
  final StreamConfig config;
  final String transportMode;
  final bool clipboardSyncEnabled;
}

String formatBytes(int bytes) {
  const kb = 1024.0;
  const mb = 1024.0 * 1024.0;
  const gb = 1024.0 * 1024.0 * 1024.0;
  final b = bytes.toDouble();
  if (b >= gb) return '${(b / gb).toStringAsFixed(2)} GB';
  if (b >= mb) return '${(b / mb).toStringAsFixed(2)} MB';
  if (b >= kb) return '${(b / kb).toStringAsFixed(1)} KB';
  return '$bytes B';
}
