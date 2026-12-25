import 'dart:async';
import 'dart:ui';

enum PointerMode { touch, trackpad }

enum LongPressAction { leftHoldDrag, rightHold, rightClick }

const int kVkShift = 0x10;
const int kVkControl = 0x11;
const int kVkAlt = 0x12;
const int kVkLWin = 0x5B;

/// Minimal sink interface so input engine can be unit-tested cleanly without FFI.
abstract class RemoteInputSink {
  void sendMouseAbs(double x, double y);
  void sendMouseRel(int dx, int dy);
  void sendMouseBtn(int button, bool pressed);
  void sendMouseWheel(double dx, double dy);
  void sendKey(int vk, bool pressed);
  void releaseAllKeys();
}

/// Unified single-arena touch/trackpad state machine + sticky modifier / shortcut engine.
/// Avoids gesture detector conflicts and supports true long-press hold & drag.
class RemoteInputController {
  RemoteInputController({
    required this.sink,
    this.longPressDuration = const Duration(milliseconds: 280),
    this.moveSlopPx = 12.0,
    this.onLongPressVisual,
    this.onHaptic,
  });

  final RemoteInputSink sink;
  final Duration longPressDuration;
  final double moveSlopPx;
  final void Function(Offset? pos)? onLongPressVisual;
  final void Function()? onHaptic;

  PointerMode pointerMode = PointerMode.touch;
  LongPressAction longPressAction = LongPressAction.leftHoldDrag;

  final Set<int> stickyModifiers = <int>{};
  final Set<int> heldModifiers = <int>{};

  final Map<int, Offset> _activePointers = <int, Offset>{};
  final Map<int, Offset> _downPositions = <int, Offset>{};
  Timer? _longPressTimer;
  int? _primaryId;
  bool _longPressTriggered = false;
  int? _heldButton;
  bool _isDragging = false;
  bool _twoFingerMoved = false;
  Offset? _lastTapPos;
  DateTime? _lastTapTime;
  Offset? _lastPanMid;
  Offset? _lastTrackpadPos;

  void onPointerDown(int pointerId, Offset localPos, Offset Function(Offset) normalize) {
    _activePointers[pointerId] = localPos;
    _downPositions[pointerId] = localPos;

    if (_activePointers.length == 1) {
      _primaryId = pointerId;
      _longPressTriggered = false;
      _isDragging = false;
      _twoFingerMoved = false;
      _lastTrackpadPos = localPos;
      if (pointerMode == PointerMode.touch) {
        final norm = normalize(localPos);
        sink.sendMouseAbs(norm.dx, norm.dy);
      }
      _startLongPressTimer(pointerId, localPos, normalize);
    } else {
      _cancelLongPressTimer();
      _releaseHeldMouse();
      if (_activePointers.length == 2) {
        final pts = _activePointers.values.toList();
        _lastPanMid = (pts[0] + pts[1]) / 2.0;
        _twoFingerMoved = false;
      }
    }
  }

  void onPointerMove(int pointerId, Offset localPos, Offset Function(Offset) normalize) {
    if (!_activePointers.containsKey(pointerId)) return;
    _activePointers[pointerId] = localPos;

    if (_activePointers.length == 1 && pointerId == _primaryId) {
      final start = _downPositions[pointerId] ?? localPos;
      final dist = (localPos - start).distance;

      if (pointerMode == PointerMode.trackpad) {
        if (dist > moveSlopPx && !_longPressTriggered) {
          _cancelLongPressTimer();
        }
        final prev = _lastTrackpadPos ?? localPos;
        final delta = localPos - prev;
        _lastTrackpadPos = localPos;
        if (delta.dx.abs() >= 0.5 || delta.dy.abs() >= 0.5) {
          sink.sendMouseRel(delta.dx.round(), delta.dy.round());
        }
        return;
      }

      // Touch mode:
      if (_longPressTriggered) {
        final norm = normalize(localPos);
        sink.sendMouseAbs(norm.dx, norm.dy);
        onLongPressVisual?.call(localPos);
      } else if (dist > moveSlopPx) {
        _cancelLongPressTimer();
        if (!_isDragging) {
          _isDragging = true;
          _heldButton = 0;
          sink.sendMouseBtn(0, true);
        }
        final norm = normalize(localPos);
        sink.sendMouseAbs(norm.dx, norm.dy);
      }
    } else if (_activePointers.length == 2) {
      final pts = _activePointers.values.toList();
      final mid = (pts[0] + pts[1]) / 2.0;
      if (_lastPanMid != null) {
        final d = mid - _lastPanMid!;
        if (d.distance > 4.0) {
          _twoFingerMoved = true;
          sink.sendMouseWheel(-d.dx / 24.0, d.dy / 24.0);
        }
      }
      _lastPanMid = mid;
    }
  }

  void onPointerUp(int pointerId, Offset localPos, Offset Function(Offset) normalize) {
    final wasTwoFinger = _activePointers.length == 2;
    _activePointers.remove(pointerId);
    _downPositions.remove(pointerId);
    _cancelLongPressTimer();

    if (wasTwoFinger && !_twoFingerMoved) {
      // Two-finger tap -> Right click
      sink.sendMouseBtn(1, true);
      sink.sendMouseBtn(1, false);
      _lastPanMid = null;
      return;
    }

    if (pointerId == _primaryId) {
      if (_heldButton != null) {
        sink.sendMouseBtn(_heldButton!, false);
        _heldButton = null;
      } else if (!_longPressTriggered && !_isDragging && !_twoFingerMoved) {
        if (pointerMode == PointerMode.touch) {
          final norm = normalize(localPos);
          sink.sendMouseAbs(norm.dx, norm.dy);
        }
        final now = DateTime.now();
        final isDouble = _lastTapTime != null &&
            now.difference(_lastTapTime!) < const Duration(milliseconds: 280) &&
            (_lastTapPos == null || (localPos - _lastTapPos!).distance < 28.0);
        if (isDouble) {
          sink.sendMouseBtn(0, true);
          sink.sendMouseBtn(0, false);
          sink.sendMouseBtn(0, true);
          sink.sendMouseBtn(0, false);
          _lastTapTime = null;
          _lastTapPos = null;
        } else {
          sink.sendMouseBtn(0, true);
          sink.sendMouseBtn(0, false);
          _lastTapTime = now;
          _lastTapPos = localPos;
        }
      }
      onLongPressVisual?.call(null);
      _primaryId = null;
      _longPressTriggered = false;
      _isDragging = false;
    }

    if (_activePointers.isEmpty) {
      _lastPanMid = null;
      _lastTrackpadPos = null;
    }
  }

  void onPointerCancel(int pointerId) {
    _activePointers.remove(pointerId);
    _downPositions.remove(pointerId);
    _cancelLongPressTimer();
    _releaseHeldMouse();
    onLongPressVisual?.call(null);
    if (pointerId == _primaryId) {
      _primaryId = null;
      _longPressTriggered = false;
      _isDragging = false;
    }
  }

  void _startLongPressTimer(int pointerId, Offset pos, Offset Function(Offset) normalize) {
    _cancelLongPressTimer();
    _longPressTimer = Timer(longPressDuration, () {
      if (!_activePointers.containsKey(pointerId) || _activePointers.length != 1) {
        return;
      }
      _longPressTriggered = true;
      onHaptic?.call();
      if (pointerMode == PointerMode.touch) {
        final norm = normalize(pos);
        sink.sendMouseAbs(norm.dx, norm.dy);
      }
      switch (longPressAction) {
        case LongPressAction.leftHoldDrag:
          _heldButton = 0;
          sink.sendMouseBtn(0, true);
          onLongPressVisual?.call(pos);
          break;
        case LongPressAction.rightHold:
          _heldButton = 1;
          sink.sendMouseBtn(1, true);
          onLongPressVisual?.call(pos);
          break;
        case LongPressAction.rightClick:
          sink.sendMouseBtn(1, true);
          sink.sendMouseBtn(1, false);
          onLongPressVisual?.call(pos);
          break;
      }
    });
  }

  void _cancelLongPressTimer() {
    _longPressTimer?.cancel();
    _longPressTimer = null;
  }

  void _releaseHeldMouse() {
    if (_heldButton != null) {
      sink.sendMouseBtn(_heldButton!, false);
      _heldButton = null;
    }
  }

  /// Toggles a sticky modifier key (Ctrl/Alt/Shift/Win).
  void toggleStickyModifier(int vk) {
    if (stickyModifiers.contains(vk)) {
      stickyModifiers.remove(vk);
      sink.sendKey(vk, false);
    } else {
      stickyModifiers.add(vk);
      sink.sendKey(vk, true);
    }
  }

  /// Sends a key tap wrapped with any active sticky modifiers, then releases sticky ones.
  void sendKeyTapWithModifiers(int vk) {
    sink.sendKey(vk, true);
    sink.sendKey(vk, false);
    final toRelease = stickyModifiers.toList();
    stickyModifiers.clear();
    for (final mod in toRelease) {
      sink.sendKey(mod, false);
    }
  }

  /// Sends an explicit shortcut combination (e.g. `[kVkControl, 0x43]` for Ctrl+C).
  void sendShortcut(List<int> vks) {
    for (final vk in vks) {
      sink.sendKey(vk, true);
    }
    for (final vk in vks.reversed) {
      sink.sendKey(vk, false);
    }
  }

  /// Safety cleanup on app pause, focus loss, or disposal.
  void releaseAll() {
    _cancelLongPressTimer();
    _releaseHeldMouse();
    stickyModifiers.clear();
    heldModifiers.clear();
    _activePointers.clear();
    _downPositions.clear();
    sink.releaseAllKeys();
  }

  void dispose() {
    _cancelLongPressTimer();
  }
}
