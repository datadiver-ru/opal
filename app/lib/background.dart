// Приём сообщений в фоне и уведомления о них.
//
// Android: движок Flutter живёт на уровне приложения (OpalApp.kt), так что Опал
// работает и с закрытым окном; служба с тихим уведомлением «Опал на связи» не даёт
// системе выгрузить процесс. Уведомление о сообщении — без текста, а на экране
// блокировки и без имени: только «Новое сообщение».
//
// Windows: значок в трее (windows/runner/tray.cpp). Закрытое окно прячется туда,
// Опал остаётся на связи; выйти совсем — из меню значка. Уведомления системные,
// без текста и без имён: Windows может показывать их и на экране блокировки.

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'i18n.dart';
import 'prefs.dart';

class Background extends ChangeNotifier with WidgetsBindingObserver {
  Background._();

  static final instance = Background._();

  static const _channel = MethodChannel('opal/background');
  static const _window = MethodChannel('opal/window');

  static bool get available => Platform.isAndroid || Platform.isWindows;

  bool _enabled = true;
  bool _visible = false;
  bool _asked = false;
  final Map<String, int> _unseen = {};

  bool get enabled => available && _enabled;

  /// Окно на экране — тогда уведомления не нужны.
  bool get visible => _visible;

  void init() {
    _enabled = Prefs.read()['background'] as bool? ?? true;
    final binding = WidgetsBinding.instance;
    binding.addObserver(this);
    _visible = binding.lifecycleState == AppLifecycleState.resumed;
  }

  /// Включить или выключить приём в фоне.
  set enabled(bool v) {
    _enabled = v;
    Prefs.write({'background': v});
    notifyListeners();
    apply();
  }

  /// Запускает или останавливает службу по настройке. Зовётся, когда хранилище открыто.
  Future<void> apply() async {
    if (!available) return;
    try {
      if (Platform.isAndroid && enabled && !_asked) {
        await _window.invokeMethod('askNotifications');
        _asked = true;
      }
    } on MissingPluginException {
      // Окна нет (запуск после перезагрузки) — спросим, когда откроют.
    } catch (_) {}
    try {
      await _channel.invokeMethod(enabled ? 'start' : 'stop', {
        'tip': tr('Опал'),
        'open': tr('Открыть Опал'),
        'quit': tr('Выйти из Опала'),
      });
    } catch (_) {}
  }

  /// Хранилище закрыто (замок, стирание) — принимать нечего, служба не нужна.
  /// На Windows значок остаётся: через него открывают окно, спрятанное в трей.
  void pause() {
    if (Platform.isAndroid) _channel.invokeMethod('stop').catchError((_) => null);
  }

  /// Входящее сообщение. Если окно скрыто — уведомление.
  void incoming(String contactName) {
    if (!available || _visible) return;
    _unseen[contactName] = (_unseen[contactName] ?? 0) + 1;
    final total = _unseen.values.fold<int>(0, (a, b) => a + b);
    final text = Platform.isWindows
        ? _countOnly(total)
        : _unseen.length == 1
        ? (total == 1
              ? tr('Новое сообщение от {name}', {'name': contactName})
              : tr('{n} {messages} от {name}', {'n': total, 'messages': _messages(total), 'name': contactName}))
        : tr('{n} {messages} из {chats} чатов', {'n': total, 'messages': _messages(total), 'chats': _unseen.length});
    _channel.invokeMethod('notify', {'title': tr('Опал'), 'text': text}).catchError((_) => null);
  }

  /// Без имён: «Новое сообщение», «3 новых сообщения».
  static String _countOnly(int total) =>
      total == 1 ? tr('Новое сообщение') : tr('{n} {messages}', {'n': total, 'messages': _messages(total)});

  static String _messages(int n) =>
      plural(n, 'новое сообщение', 'новых сообщения', 'новых сообщений', 'new message', 'new messages');

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final was = _visible;
    _visible = state == AppLifecycleState.resumed;
    if (_visible && !was) {
      _unseen.clear();
      if (available) _channel.invokeMethod('clear').catchError((_) => null);
      // Окно появилось — теперь можно спросить разрешение на уведомления.
      if (enabled) apply();
    }
  }
}
