// Голосовые сообщения: запись с микрофона и проигрывание — всё в памяти.
//
// Запись — PCM 16 бит, 16 кГц, моно; сжимает ядро (IMA ADPCM, ~8 КБ/с).
// Windows — waveIn из winmm.dll (опрашиваем буферы по таймеру, без обратных вызовов
// из чужого потока); Android — канал «opal/window» (Voice.kt).
// Проигрывание: ядро отдаёт WAV; Windows — PlaySoundW из памяти, Android — AudioTrack.

import 'dart:async';
import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

/// Частота записи (как ждёт ядро).
const voiceRate = 16000;

/// Самое длинное голосовое.
const voiceMax = Duration(minutes: 5);

class MicError implements Exception {
  MicError(this.reason);

  /// `denied` — не разрешили, `none` — микрофона нет или он занят.
  final String reason;
}

const _window = MethodChannel('opal/window');

/// Запись. Одна на всё приложение.
class VoiceRecorder extends ChangeNotifier {
  VoiceRecorder._();
  static final instance = VoiceRecorder._();

  static bool get available => Platform.isWindows || Platform.isAndroid;

  _WinMic? _win;
  bool _android = false;
  DateTime? _since;
  Timer? _tick;
  double _level = 0;

  bool get recording => _since != null;
  Duration get elapsed => _since == null ? Duration.zero : DateTime.now().difference(_since!);

  /// Громкость, 0..1 — для индикатора.
  double get level => _level;

  /// Вызывает [onLimit], когда запись дошла до пяти минут.
  Future<void> start({required VoidCallback onLimit}) async {
    if (recording) return;
    if (Platform.isWindows) {
      final mic = _WinMic.open();
      if (mic == null) throw MicError('none');
      _win = mic;
    } else if (Platform.isAndroid) {
      Object? r = await _window.invokeMethod('micStart');
      // Только что разрешили — начинаем сразу: человек для этого и нажал.
      if (r == 'granted') r = await _window.invokeMethod('micStart');
      if (r == 'denied') throw MicError('denied');
      if (r != true) throw MicError('none');
      _android = true;
    } else {
      throw MicError('none');
    }
    _since = DateTime.now();
    _level = 0;
    _tick = Timer.periodic(const Duration(milliseconds: 60), (_) async {
      if (_win != null) {
        _level = _win!.poll() / 32768;
      } else if (_android) {
        final v = await _window.invokeMethod<int>('micLevel').catchError((_) => 0);
        _level = (v ?? 0) / 32768;
      }
      if (elapsed >= voiceMax) onLimit();
      notifyListeners();
    });
    notifyListeners();
  }

  /// Закончить: PCM целиком (вызывающий затирает его после отправки).
  Future<Uint8List?> stop() async {
    if (!recording) return null;
    _finish();
    if (_win != null) {
      final pcm = _win!.close(keep: true);
      _win = null;
      return pcm;
    }
    _android = false;
    return await _window.invokeMethod<Uint8List>('micStop');
  }

  Future<void> cancel() async {
    if (!recording) return;
    _finish();
    if (_win != null) {
      _win!.close(keep: false);
      _win = null;
      return;
    }
    _android = false;
    await _window.invokeMethod('micCancel').catchError((_) => null);
  }

  void _finish() {
    _tick?.cancel();
    _tick = null;
    _since = null;
    _level = 0;
    notifyListeners();
  }
}

/// Проигрывание: одно голосовое за раз. `playing` — какое (ключ сообщения).
class VoicePlayer extends ChangeNotifier {
  VoicePlayer._();
  static final instance = VoicePlayer._();

  String? _key;
  DateTime? _since;
  Duration _length = Duration.zero;
  Timer? _tick;
  Pointer<Uint8> _buf = nullptr;
  int _bufLen = 0;

  String? get playing => _key;

  /// Сколько проиграно, 0..1.
  double progress(String key) {
    if (_key != key || _since == null || _length == Duration.zero) return 0;
    return (DateTime.now().difference(_since!).inMilliseconds / _length.inMilliseconds).clamp(0, 1);
  }

  Duration position(String key) => _key == key && _since != null ? DateTime.now().difference(_since!) : Duration.zero;

  /// `wav` затирается здесь.
  Future<void> play(String key, Uint8List wav, Duration length) async {
    await stop();
    var ok = false;
    if (Platform.isWindows) {
      final p = _winPlay;
      if (p != null) {
        _buf = malloc<Uint8>(wav.length);
        _bufLen = wav.length;
        _buf.asTypedList(wav.length).setAll(0, wav);
        ok = p(_buf.cast(), 0, _sndAsync | _sndNoDefault | _sndMemory) != 0;
        if (!ok) _freeBuf();
      }
    } else if (Platform.isAndroid) {
      ok = await _window.invokeMethod<bool>('voicePlay', wav).catchError((_) => false) ?? false;
    }
    wav.fillRange(0, wav.length, 0);
    if (!ok) return;
    _key = key;
    _since = DateTime.now();
    _length = length;
    _tick = Timer.periodic(const Duration(milliseconds: 100), (_) {
      if (DateTime.now().difference(_since!) >= _length + const Duration(milliseconds: 150)) {
        stop();
      } else {
        notifyListeners();
      }
    });
    notifyListeners();
  }

  Future<void> stop() async {
    if (_key == null) return;
    _tick?.cancel();
    _tick = null;
    _key = null;
    _since = null;
    if (Platform.isWindows) {
      // Сначала остановить звук, потом освободить память, из которой он играет.
      _winPlay?.call(nullptr, 0, 0);
      _freeBuf();
    } else if (Platform.isAndroid) {
      await _window.invokeMethod('voiceStop').catchError((_) => null);
    }
    notifyListeners();
  }

  void _freeBuf() {
    if (_buf == nullptr) return;
    _buf.asTypedList(_bufLen).fillRange(0, _bufLen, 0);
    malloc.free(_buf);
    _buf = nullptr;
    _bufLen = 0;
  }
}

String voiceClock(Duration d) {
  final s = d.inSeconds;
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}

// --- Windows ---------------------------------------------------------------

typedef _PlaySoundC = Int32 Function(Pointer<Void> sound, IntPtr module, Uint32 flags);
typedef _PlaySoundDart = int Function(Pointer<Void> sound, int module, int flags);

const _sndAsync = 0x0001, _sndNoDefault = 0x0002, _sndMemory = 0x0004;

final DynamicLibrary? _winmm = Platform.isWindows
    ? (() {
        try {
          return DynamicLibrary.open('winmm.dll');
        } catch (_) {
          return null;
        }
      })()
    : null;

final _PlaySoundDart? _winPlay = _winmm?.lookupFunction<_PlaySoundC, _PlaySoundDart>('PlaySoundW');

typedef _OpenC = Uint32 Function(Pointer<IntPtr> h, Uint32 device, Pointer<Uint8> fmt, IntPtr cb, IntPtr inst, Uint32 flags);
typedef _OpenD = int Function(Pointer<IntPtr> h, int device, Pointer<Uint8> fmt, int cb, int inst, int flags);
typedef _HdrC = Uint32 Function(IntPtr h, Pointer<Uint8> hdr, Uint32 size);
typedef _HdrD = int Function(int h, Pointer<Uint8> hdr, int size);
typedef _HC = Uint32 Function(IntPtr h);
typedef _HD = int Function(int h);

/// Микрофон через waveIn. Буферы по 100 мс; опрашиваем их из таймера интерфейса.
class _WinMic {
  _WinMic._(this._h, this._hdrs, this._data);

  static const _buffers = 20, _bytes = voiceRate * 2 ~/ 10, _hdrSize = 48;
  static const _whdrDone = 0x1;

  // Смещения в WAVEHDR (x64): lpData 0, dwBufferLength 8, dwBytesRecorded 12, dwFlags 24.
  final int _h;
  final Pointer<Uint8> _hdrs;
  final Pointer<Uint8> _data;
  final _pcm = BytesBuilder(copy: false);
  int _next = 0;

  static final _f = _winmm == null
      ? null
      : (
          open: _winmm!.lookupFunction<_OpenC, _OpenD>('waveInOpen'),
          prepare: _winmm!.lookupFunction<_HdrC, _HdrD>('waveInPrepareHeader'),
          unprepare: _winmm!.lookupFunction<_HdrC, _HdrD>('waveInUnprepareHeader'),
          add: _winmm!.lookupFunction<_HdrC, _HdrD>('waveInAddBuffer'),
          start: _winmm!.lookupFunction<_HC, _HD>('waveInStart'),
          stop: _winmm!.lookupFunction<_HC, _HD>('waveInStop'),
          reset: _winmm!.lookupFunction<_HC, _HD>('waveInReset'),
          close: _winmm!.lookupFunction<_HC, _HD>('waveInClose'),
        );

  static _WinMic? open() {
    final f = _f;
    if (f == null) return null;
    // WAVEFORMATEX: PCM, 1 канал, 16 кГц, 32000 байт/с, блок 2, 16 бит.
    final fmt = calloc<Uint8>(18);
    final v = ByteData(18)
      ..setUint16(0, 1, Endian.little)
      ..setUint16(2, 1, Endian.little)
      ..setUint32(4, voiceRate, Endian.little)
      ..setUint32(8, voiceRate * 2, Endian.little)
      ..setUint16(12, 2, Endian.little)
      ..setUint16(14, 16, Endian.little)
      ..setUint16(16, 0, Endian.little);
    fmt.asTypedList(18).setAll(0, v.buffer.asUint8List());
    final ph = calloc<IntPtr>();
    try {
      // WAVE_MAPPER (-1), без обратного вызова.
      if (f.open(ph, 0xFFFFFFFF, fmt, 0, 0, 0) != 0) return null;
      final h = ph.value;
      final hdrs = calloc<Uint8>(_hdrSize * _buffers);
      final data = calloc<Uint8>(_bytes * _buffers);
      final mic = _WinMic._(h, hdrs, data);
      for (var i = 0; i < _buffers; i++) {
        final hdr = mic._hdr(i);
        final view = mic._view(i);
        view.setUint64(0, data.address + i * _bytes, Endian.little);
        view.setUint32(8, _bytes, Endian.little);
        if (f.prepare(h, hdr, _hdrSize) != 0 || f.add(h, hdr, _hdrSize) != 0) {
          mic.close(keep: false);
          return null;
        }
      }
      if (f.start(h) != 0) {
        mic.close(keep: false);
        return null;
      }
      return mic;
    } finally {
      calloc.free(fmt);
      calloc.free(ph);
    }
  }

  Pointer<Uint8> _hdr(int i) => _hdrs + i * _hdrSize;

  ByteData _view(int i) {
    final l = _hdr(i).asTypedList(_hdrSize);
    return ByteData.view(l.buffer, l.offsetInBytes, _hdrSize);
  }

  /// Забрать готовые буферы и вернуть их в очередь. Ответ — пиковая громкость.
  int poll({bool requeue = true}) {
    var peak = 0;
    for (var k = 0; k < _buffers; k++) {
      final i = _next;
      final v = _view(i);
      if (v.getUint32(24, Endian.little) & _whdrDone == 0) break;
      final n = v.getUint32(12, Endian.little);
      if (n > 0) {
        final chunk = Uint8List.fromList((_data + i * _bytes).asTypedList(n));
        final s = ByteData.view(chunk.buffer);
        for (var j = 0; j + 1 < n; j += 2) {
          final x = s.getInt16(j, Endian.little).abs();
          if (x > peak) peak = x;
        }
        _pcm.add(chunk);
      }
      (_data + i * _bytes).asTypedList(_bytes).fillRange(0, _bytes, 0);
      v.setUint32(12, 0, Endian.little);
      v.setUint32(24, v.getUint32(24, Endian.little) & ~_whdrDone, Endian.little);
      if (requeue) _f!.add(_h, _hdr(i), _hdrSize);
      _next = (_next + 1) % _buffers;
    }
    return peak;
  }

  /// Остановить и освободить всё. `keep` — вернуть записанное.
  Uint8List? close({required bool keep}) {
    final f = _f!;
    f.stop(_h);
    // После reset все буферы помечены готовыми — забираем последние кусочки.
    f.reset(_h);
    poll(requeue: false);
    for (var i = 0; i < _buffers; i++) {
      f.unprepare(_h, _hdr(i), _hdrSize);
    }
    f.close(_h);
    _data.asTypedList(_bytes * _buffers).fillRange(0, _bytes * _buffers, 0);
    calloc.free(_data);
    calloc.free(_hdrs);
    final pcm = _pcm.takeBytes();
    if (keep) return pcm;
    pcm.fillRange(0, pcm.length, 0);
    return null;
  }
}
