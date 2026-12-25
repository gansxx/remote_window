import 'package:flutter_test/flutter_test.dart';
import 'package:remote_window_app/input/remote_input_controller.dart';

class _RecordingSink implements RemoteInputSink {
  final List<String> events = [];

  @override
  void sendMouseAbs(double x, double y) => events.add('abs:${x.toStringAsFixed(2)},${y.toStringAsFixed(2)}');

  @override
  void sendMouseRel(int dx, int dy) => events.add('rel:$dx,$dy');

  @override
  void sendMouseBtn(int button, bool pressed) => events.add('btn:$button:${pressed ? "down" : "up"}');

  @override
  void sendMouseWheel(double dx, double dy) => events.add('wheel:${dx.toStringAsFixed(1)},${dy.toStringAsFixed(1)}');

  @override
  void sendKey(int vk, bool pressed) => events.add('key:$vk:${pressed ? "down" : "up"}');

  @override
  void releaseAllKeys() => events.add('release_all');
}

void main() {
  Offset norm(Offset p) => Offset((p.dx / 100).clamp(0, 1), (p.dy / 100).clamp(0, 1));

  test('touch long-press holds left button, drags, and releases on pointer up', () async {
    final sink = _RecordingSink();
    final ctrl = RemoteInputController(
      sink: sink,
      longPressDuration: const Duration(milliseconds: 50),
    );

    ctrl.onPointerDown(1, const Offset(20, 30), norm);
    await Future<void>.delayed(const Duration(milliseconds: 80));
    expect(sink.events, contains('btn:0:down'));

    ctrl.onPointerMove(1, const Offset(60, 70), norm);
    expect(sink.events, contains('abs:0.60,0.70'));

    ctrl.onPointerUp(1, const Offset(60, 70), norm);
    expect(sink.events.last, 'btn:0:up');
    ctrl.dispose();
  });

  test('sticky modifiers wrap key tap and auto-release', () {
    final sink = _RecordingSink();
    final ctrl = RemoteInputController(sink: sink);
    ctrl.toggleStickyModifier(kVkControl);
    ctrl.toggleStickyModifier(kVkShift);
    ctrl.sendKeyTapWithModifiers(0x41); // A
    expect(sink.events, [
      'key:$kVkControl:down',
      'key:$kVkShift:down',
      'key:65:down',
      'key:65:up',
      'key:$kVkControl:up',
      'key:$kVkShift:up',
    ]);
    expect(ctrl.stickyModifiers, isEmpty);
    ctrl.dispose();
  });

  test('sendShortcut presses in order and releases in reverse order', () {
    final sink = _RecordingSink();
    final ctrl = RemoteInputController(sink: sink);
    ctrl.sendShortcut([kVkAlt, 0x09]);
    expect(sink.events, [
      'key:$kVkAlt:down',
      'key:9:down',
      'key:9:up',
      'key:$kVkAlt:up',
    ]);
    ctrl.dispose();
  });

  test('releaseAll clears held mouse and sends releaseAllKeys', () async {
    final sink = _RecordingSink();
    final ctrl = RemoteInputController(
      sink: sink,
      longPressDuration: const Duration(milliseconds: 30),
    );
    ctrl.onPointerDown(1, const Offset(10, 10), norm);
    await Future<void>.delayed(const Duration(milliseconds: 50));
    ctrl.releaseAll();
    expect(sink.events, contains('btn:0:up'));
    expect(sink.events.last, 'release_all');
    ctrl.dispose();
  });
}
