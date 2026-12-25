import 'package:flutter_test/flutter_test.dart';
import 'package:remote_window_app/services/models.dart';

void main() {
  test('DiagEvent parses JSON and filters by category', () {
    final events = [
      DiagEvent.fromJson({
        'ts_ms': 1000,
        'category': 'flicker',
        'severity': 'warn',
        'code': 'flicker_suspect',
        'message': 'gap 150ms',
        'metrics': {'render_gap_ms': 150},
      }),
      DiagEvent.fromJson({
        'ts_ms': 2000,
        'category': 'loss',
        'severity': 'warn',
        'code': 'packet_loss_burst',
        'message': 'loss spike',
        'metrics': {'loss_pct': 8.2},
      }),
      DiagEvent.fromJson({
        'ts_ms': 3000,
        'category': 'capture',
        'severity': 'info',
        'code': 'capture_engine_switch',
        'message': 'switched back to DXGI',
        'metrics': {'to': 'dxgi'},
      }),
    ];

    expect(DiagEvent.filterByCategory(events, 'all').length, 3);
    expect(DiagEvent.filterByCategory(events, 'flicker').single.code, 'flicker_suspect');
    expect(DiagEvent.filterByCategory(events, 'loss').single.code, 'packet_loss_burst');
    expect(DiagEvent.filterByCategory(events, 'capture_codec').single.code, 'capture_engine_switch');
    expect(events.first.metrics['render_gap_ms'], 150);
  });

  test('SessionLogEntry handles missing legacy fields safely', () {
    final legacy = SessionLogEntry.fromJson({
      'host_name': 'OLD-PC',
      'peer_addr': '192.168.1.2:33990',
      'avg_fps': 24.0,
      'avg_loss_pct': 1.5,
      'total_rx_bytes': 1024,
      'total_tx_bytes': 128,
    });
    expect(legacy.codecMode, 'JPEG');
    expect(legacy.flickerEventCount, 0);
    expect(legacy.renderMaxGapMs, 0);
  });
}
