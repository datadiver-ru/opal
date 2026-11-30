// Автоблокировка: Опал запирается сам, если им не пользуются N минут — ни в
// открытом окне, ни в свёрнутом. Запертый Опал выгружает ключи из памяти; пока
// он заперт, сообщения ждут на релеях и придут после входа.
//
// Имеет смысл только с PIN: без него хранилище открывается само.

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'model.dart';
import 'prefs.dart';
import 'i18n.dart';

class AutoLock extends ChangeNotifier with WidgetsBindingObserver {
  AutoLock._();

  static final instance = AutoLock._();

  /// Варианты, секунды (0 — выключено).
  static const choices = [0, 60, 5 * 60, 15 * 60, 60 * 60];

  static String label(int secs) => switch (secs) {
    0 => tr('выключена'),
    60 => tr('через 1 минуту'),
    300 => tr('через 5 минут'),
    900 => tr('через 15 минут'),
    3600 => tr('через 1 час'),
    _ => tr('через {n} мин', {'n': secs ~/ 60}),
  };

  final navigator = GlobalKey<NavigatorState>();
  OpalModel? _model;
  int _seconds = 0;
  Timer? _timer;
  DateTime? _leftAt;

  /// Пока открыт сканер QR или системный диалог — уход из окна не считается.
  bool hold = false;

  /// Открыли своё окно (видеоплеер), которое не сообщает, когда закроется:
  /// держим, пока Опал снова не окажется на экране.
  bool _untilBack = false;

  void holdUntilBack() {
    hold = true;
    _untilBack = true;
  }

  int get seconds => _seconds;

  set seconds(int v) {
    _seconds = v;
    Prefs.write({'autolock': v});
    activity();
    notifyListeners();
  }

  void attach(OpalModel model) {
    _model = model;
    _seconds = Prefs.read()['autolock'] as int? ?? 0;
    WidgetsBinding.instance.addObserver(this);
    // Открыли хранилище — отсчёт пошёл; заперли — таймер не нужен. Входящие
    // сообщения отсчёт не сбрасывают: они не значат, что человек рядом.
    model.addListener(() {
      if (!_armed) {
        _timer?.cancel();
        _timer = null;
      } else if (_timer == null) {
        activity();
      }
    });
    activity();
  }

  bool get _armed {
    final m = _model;
    return _seconds > 0 && m != null && m.unlocked && m.storeKind == 2;
  }

  /// Касание, клавиша — отсчёт заново.
  void activity() {
    _timer?.cancel();
    if (_armed) _timer = Timer(Duration(seconds: _seconds), _lock);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    switch (state) {
      case AppLifecycleState.paused || AppLifecycleState.hidden:
        _leftAt ??= DateTime.now();
      case AppLifecycleState.resumed:
        final left = _leftAt;
        _leftAt = null;
        if (_untilBack) {
          _untilBack = false;
          hold = false;
          activity();
          return;
        }
        // Таймер в фоне мог опоздать (телефон спал) — проверяем по часам.
        if (left != null && !hold && _armed && DateTime.now().difference(left).inSeconds >= _seconds) {
          _lock();
        } else {
          activity();
        }
      default:
        break;
    }
  }

  Future<void> _lock() async {
    final m = _model;
    if (m == null || !_armed || hold) {
      if (hold) activity();
      return;
    }
    _timer?.cancel();
    _timer = null;
    navigator.currentState?.popUntil((r) => r.isFirst);
    await m.lock();
  }
}
