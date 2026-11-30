// Где лежат данные и как получить ключ устройства на каждой платформе.
//
// Без сторонних плагинов: на Windows ключ защищает DPAPI внутри библиотеки Опала,
// на Android — Keystore в MainActivity.kt (канал «opal/device»).

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'autolock.dart';
import 'i18n.dart';

class Device {
  Device({required this.dataDir, required this.keyConfig, this.ptDir, this.testRelay, this.country});

  /// Каталог данных приложения (хранилище, кэш Tor).
  final String dataDir;

  /// Часть конфигурации движка с ключом устройства.
  final Map<String, dynamic> keyConfig;

  /// Каталог с программами мостов (pt_config.json), если они есть в сборке.
  final String? ptDir;

  /// Только в отладочной сборке: локальный тестовый релей вместо Tor и публичных релеев
  /// (переменная OPAL_TEST_RELAY, например ws://127.0.0.1:7777 — см. ffi/examples/mock_relay.rs).
  final String? testRelay;

  /// Страна устройства (две буквы): по ней Tor Project подбирает мосты.
  final String? country;

  String get storePath => _join(dataDir, 'opal.db');
  String get torDir => _join(dataDir, 'tor');

  static const _channel = MethodChannel('opal/device');

  static Future<Device> detect() async {
    if (Platform.isWindows) {
      final env = Platform.environment;
      final base = env['LOCALAPPDATA'] ?? env['APPDATA']!;
      // В отладке можно запустить несколько копий со своими данными (OPAL_DATA_DIR).
      final data = (kDebugMode ? env['OPAL_DATA_DIR'] : null) ?? _join(base, 'Opal');
      final pt = _join(File(Platform.resolvedExecutable).parent.path, 'pt');
      return Device(
        dataDir: data,
        keyConfig: {'device_key_file': _join(data, 'device.key')},
        ptDir: File(_join(pt, 'pt_config.json')).existsSync() ? pt : null,
        testRelay: kDebugMode ? env['OPAL_TEST_RELAY'] : null,
        country: _localeCountry(),
      );
    }
    if (Platform.isAndroid) {
      final paths = await _channel.invokeMapMethod<String, String?>('paths');
      final key = await _channel.invokeMethod<String>('deviceKey');
      // pt — каталог с pt_config.json для мостов (null, если lyrebird нет в сборке).
      return Device(
        dataDir: paths!['data']!,
        keyConfig: {'device_key': key},
        ptDir: paths['pt'],
        country: paths['country'] ?? _localeCountry(),
      );
    }
    throw UnsupportedError(tr('Опал пока работает на Windows и Android'));
  }

  /// Регион системы: «ru_RU» / «ru-RU» → «ru».
  static String? _localeCountry() {
    final parts = Platform.localeName.split(RegExp('[-_.@]'));
    final region = parts.length > 1 ? parts[1] : '';
    return RegExp(r'^[A-Za-z]{2}$').hasMatch(region) ? region.toLowerCase() : null;
  }

  /// Включён ли VPN. Нужно для подсказки, когда Tor не подключается: многие VPN его режут.
  static Future<bool> vpnActive() async {
    try {
      if (Platform.isAndroid) return await _channel.invokeMethod<bool>('vpn') ?? false;
      if (Platform.isWindows) {
        final list = await NetworkInterface.list(includeLinkLocal: false);
        final vpn = RegExp(r'vpn|tun|tap|wireguard|wg|amnezia|outline|sing|xray|v2ray|happ|clash', caseSensitive: false);
        return list.any((i) => vpn.hasMatch(i.name));
      }
    } catch (_) {}
    return false;
  }

  /// Копирует секрет (ссылку-приглашение) и через минуту убирает его из буфера,
  /// если там всё ещё он. На Android буфер помечается как «чувствительный»:
  /// система не показывает его содержимое во всплывающем превью.
  static Future<void> copySecret(String text) async {
    if (Platform.isAndroid) {
      await _channel.invokeMethod('copySecret', text);
    } else {
      await Clipboard.setData(ClipboardData(text: text));
    }
    _clearTimer?.cancel();
    _clearTimer = Timer(const Duration(minutes: 1), () async {
      try {
        if (Platform.isAndroid) {
          // Сам буфер не читаем (Android сообщил бы о чтении): натив сверяет метку.
          await _channel.invokeMethod('clearSecret');
        } else if ((await Clipboard.getData(Clipboard.kTextPlain))?.text == text) {
          await Clipboard.setData(const ClipboardData(text: ''));
        }
      } catch (_) {}
    });
  }

  static Timer? _clearTimer;

  /// Есть ли сканер QR (камера телефона). На компьютере приглашение вставляют ссылкой.
  static bool get canScanQr => Platform.isAndroid;

  /// Открывает сканер. Текст кода или null, если закрыли; [ScanError] — камера недоступна.
  static Future<String?> scanQr() async {
    // Окно сканера уводит Опал с экрана — автоблокировке это не повод.
    AutoLock.instance.hold = true;
    try {
      return await const MethodChannel('opal/window').invokeMethod<String>('scanQr');
    } on PlatformException catch (e) {
      throw ScanError(
        e.code == 'camera_denied'
            ? tr('Нет разрешения на камеру. Его можно дать в настройках телефона: Приложения → Опал → Разрешения')
            : (e.message ?? tr('Камера недоступна')),
      );
    } finally {
      AutoLock.instance.hold = false;
      AutoLock.instance.activity();
    }
  }

  /// Маскировка значка (только Android): 'opal', 'calc' или 'notes'.
  static bool get canDisguise => Platform.isAndroid;

  static Future<String> disguise() async => await _channel.invokeMethod<String>('disguise') ?? 'opal';

  static Future<void> setDisguise(String kind) => _channel.invokeMethod('setDisguise', kind);

  static String _join(String a, String b) => '$a${Platform.pathSeparator}$b';
}

class ScanError implements Exception {
  ScanError(this.message);
  final String message;

  @override
  String toString() => message;
}
