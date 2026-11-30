// Звуки: перезвон входящего сообщения и стук камешков при наборе.
//
// Windows — PlaySoundW из winmm.dll прямо из памяти (без плагинов). Android — канал
// «opal/sound» (SoundPool в OpalApp.kt); пока его нет, звук просто молчит.
// Настройки — в prefs.json (prefs.dart).

import 'dart:ffi';
import 'dart:io';
import 'dart:math' as math;

import 'package:ffi/ffi.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'prefs.dart';
import 'voice.dart';

enum Cue {
  incoming('incoming'),
  key1('key1'),
  key2('key2'),
  key3('key3'),
  key4('key4'),
  keySpace('key-space');

  const Cue(this.file);
  final String file;
}

class Sounds extends ChangeNotifier {
  Sounds._();

  static Sounds instance = Sounds._();

  /// Звук печати — только на компьютере: на телефоне стучит своя клавиатура.
  static bool get typingAvailable => Platform.isWindows;

  bool _incoming = true;
  bool _typing = true;
  final _rng = math.Random();
  DateTime _chimeAt = DateTime.fromMillisecondsSinceEpoch(0);

  bool get incoming => _incoming;
  bool get typing => typingAvailable && _typing;

  static Future<void> init(String dataDir) async {
    Prefs.init(dataDir);
    final s = Sounds._();
    final j = Prefs.read();
    s._incoming = j['sound_incoming'] as bool? ?? true;
    s._typing = j['sound_typing'] as bool? ?? true;
    instance = s;
    _player = Platform.isWindows ? _WinPlayer.tryOpen() : null;
  }

  set incoming(bool v) {
    _incoming = v;
    _save();
  }

  set typing(bool v) {
    _typing = v;
    _save();
  }

  void _save() {
    notifyListeners();
    Prefs.write({'sound_incoming': _incoming, 'sound_typing': _typing});
  }

  /// Входящее сообщение. Пачка сообщений (догоняем после запуска) — один перезвон.
  void chime() {
    if (!_incoming) return;
    final now = DateTime.now();
    if (now.difference(_chimeAt) < const Duration(milliseconds: 1500)) return;
    _chimeAt = now;
    _play(Cue.incoming);
  }

  /// Нажатие клавиши в поле сообщения.
  void key({bool space = false}) {
    if (!typing) return;
    // PlaySound играет один звук за раз: стук не должен обрывать перезвон.
    if (DateTime.now().difference(_chimeAt) < const Duration(milliseconds: 800)) return;
    _play(space ? Cue.keySpace : const [Cue.key1, Cue.key2, Cue.key3, Cue.key4][_rng.nextInt(4)]);
  }

  /// Проиграть образец (из настроек), даже если звук выключен.
  void preview(Cue cue) => _play(cue);

  static _WinPlayer? _player;
  static const _channel = MethodChannel('opal/sound');

  void _play(Cue cue) {
    if (Platform.isWindows) {
      // PlaySound играет один звук за раз: не обрываем голосовое.
      if (VoicePlayer.instance.playing != null) return;
      _player?.play(cue);
    } else if (Platform.isAndroid) {
      _channel.invokeMethod('play', cue.file).catchError((_) => null);
    }
  }
}

typedef _PlaySoundC = Int32 Function(Pointer<Void> sound, IntPtr module, Uint32 flags);
typedef _PlaySoundDart = int Function(Pointer<Void> sound, int module, int flags);

class _WinPlayer {
  _WinPlayer(this._playSound);
  final _PlaySoundDart _playSound;

  // Звук живёт в памяти, пока играет асинхронно, поэтому буферы не освобождаем:
  // их шесть, вместе меньше 100 КБ.
  final _loaded = <Cue, Pointer<Uint8>>{};

  static const _sndAsync = 0x0001, _sndNoDefault = 0x0002, _sndMemory = 0x0004;

  static _WinPlayer? tryOpen() {
    try {
      final lib = DynamicLibrary.open('winmm.dll');
      return _WinPlayer(lib.lookupFunction<_PlaySoundC, _PlaySoundDart>('PlaySoundW'));
    } catch (_) {
      return null;
    }
  }

  Future<void> play(Cue cue) async {
    var p = _loaded[cue];
    if (p == null) {
      final data = await rootBundle.load('assets/sounds/${cue.file}.wav');
      final bytes = data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes);
      p = _loaded[cue] ??= (malloc<Uint8>(bytes.length)..asTypedList(bytes.length).setAll(0, bytes));
    }
    _playSound(p.cast(), 0, _sndAsync | _sndNoDefault | _sndMemory);
  }
}
