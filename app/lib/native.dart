// Связь с движком на Rust (библиотека opal_ffi) через dart:ffi.
//
// Весь обмен — строки JSON. Вызовы блокирующие, поэтому каждый идёт в отдельном
// изоляте (Isolate.run), а события читает свой долгоживущий изолят.

import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';
import 'i18n.dart';

typedef _StateN = Int32 Function(Pointer<Utf8>);
typedef _StateD = int Function(Pointer<Utf8>);
typedef _OpenN = Pointer<Utf8> Function(Pointer<Utf8>);
typedef _CallN = Pointer<Utf8> Function(Uint64, Pointer<Utf8>);
typedef _CallD = Pointer<Utf8> Function(int, Pointer<Utf8>);
typedef _NextN = Pointer<Utf8> Function(Uint64, Uint32);
typedef _NextD = Pointer<Utf8> Function(int, int);
typedef _CloseN = Void Function(Uint64);
typedef _CloseD = void Function(int);
typedef _FreeN = Void Function(Pointer<Utf8>);
typedef _FreeD = void Function(Pointer<Utf8>);
typedef _SendMediaN = Pointer<Utf8> Function(Uint64, Pointer<Utf8>, Pointer<Uint8>, Size, Pointer<Uint8>, Size);
typedef _SendMediaD = Pointer<Utf8> Function(int, Pointer<Utf8>, Pointer<Uint8>, int, Pointer<Uint8>, int);
typedef _MediaN = Pointer<Uint8> Function(Uint64, Pointer<Utf8>, Pointer<Uint64>);
typedef _MediaD = Pointer<Uint8> Function(int, Pointer<Utf8>, Pointer<Uint64>);
typedef _FreeBytesN = Void Function(Pointer<Uint8>, Uint64);
typedef _FreeBytesD = void Function(Pointer<Uint8>, int);

/// Функции библиотеки. В каждом изоляте свои (DynamicLibrary кешируется ОС).
class _Lib {
  _Lib._(DynamicLibrary l)
    : storeState = l.lookupFunction<_StateN, _StateD>('opal_store_state'),
      open = l.lookupFunction<_OpenN, _OpenN>('opal_open'),
      call = l.lookupFunction<_CallN, _CallD>('opal_call'),
      next = l.lookupFunction<_NextN, _NextD>('opal_next_event'),
      close = l.lookupFunction<_CloseN, _CloseD>('opal_close'),
      free = l.lookupFunction<_FreeN, _FreeD>('opal_free'),
      sendMedia = l.lookupFunction<_SendMediaN, _SendMediaD>('opal_send_media'),
      media = l.lookupFunction<_MediaN, _MediaD>('opal_media'),
      freeBytes = l.lookupFunction<_FreeBytesN, _FreeBytesD>('opal_free_bytes');

  static final _Lib instance = _Lib._(DynamicLibrary.open(Platform.isWindows ? 'opal_ffi.dll' : 'libopal_ffi.so'));

  final _StateD storeState;
  final Pointer<Utf8> Function(Pointer<Utf8>) open;
  final _CallD call;
  final _NextD next;
  final _CloseD close;
  final _FreeD free;
  final _SendMediaD sendMedia;
  final _MediaD media;
  final _FreeBytesD freeBytes;

  /// Забирает строку у Rust и освобождает её.
  String? take(Pointer<Utf8> p) {
    if (p == nullptr) return null;
    try {
      return p.toDartString();
    } finally {
      free(p);
    }
  }
}

/// Ошибка движка: вид (`kind`) — для логики, `message` — по-русски для человека.
class OpalError implements Exception {
  OpalError(this.kind, this.message);
  final String kind;
  final String message;
  @override
  String toString() => message;
}

dynamic _unwrap(String? json) {
  if (json == null) throw OpalError('internal', tr('пустой ответ движка'));
  final v = jsonDecode(json) as Map<String, dynamic>;
  if (v.containsKey('err')) {
    final e = v['err'] as Map<String, dynamic>;
    throw OpalError(e['kind'] as String, e['message'] as String);
  }
  return v['ok'];
}

/// Есть ли хранилище: 0 — нет, 1 — без PIN, 2 — с PIN.
Future<int> storeState(String path) => Isolate.run(() {
  final p = path.toNativeUtf8();
  try {
    return _Lib.instance.storeState(p);
  } finally {
    malloc.free(p);
  }
});

/// Запущенный движок.
class OpalEngine {
  OpalEngine._(this.handle);
  final int handle;
  Isolate? _events;
  final _stream = StreamController<Map<String, dynamic>>.broadcast();

  /// События движка (сеть, сообщения, доставка, контакты).
  Stream<Map<String, dynamic>> get events => _stream.stream;

  static Future<OpalEngine> open(Map<String, dynamic> config) async {
    final text = jsonEncode(config);
    final res = await Isolate.run(() {
      final lib = _Lib.instance;
      final p = text.toNativeUtf8();
      try {
        return lib.take(lib.open(p));
      } finally {
        malloc.free(p);
      }
    });
    final engine = OpalEngine._((_unwrap(res) as Map<String, dynamic>)['handle'] as int);
    await engine._listen();
    return engine;
  }

  Future<void> _listen() async {
    final port = ReceivePort();
    port.listen((m) {
      if (m is String) _stream.add(jsonDecode(m) as Map<String, dynamic>);
    });
    _events = await Isolate.spawn(_eventLoop, (port.sendPort, handle));
  }

  static void _eventLoop((SendPort, int) args) {
    final (port, handle) = args;
    final lib = _Lib.instance;
    while (true) {
      final e = lib.take(lib.next(handle, 500));
      if (e == null) continue;
      port.send(e);
      if (e.contains('"type":"stopped"')) return;
    }
  }

  /// Вызов метода движка. Бросает [OpalError].
  Future<dynamic> call(String method, [Map<String, dynamic> args = const {}]) async {
    final text = jsonEncode({'method': method, ...args});
    final h = handle;
    final res = await Isolate.run(() {
      final lib = _Lib.instance;
      final p = text.toNativeUtf8();
      try {
        return lib.take(lib.call(h, p));
      } finally {
        malloc.free(p);
      }
    });
    return _unwrap(res);
  }

  /// Отправить фото (`data` — пиксели RGBA) или видео (`data` — MP4, `extra` — кадр-обложка RGBA).
  /// Метаданные вычищает ядро. Возвращает сообщение (JSON).
  Future<dynamic> sendMedia(Map<String, dynamic> args, Uint8List data, [Uint8List? extra]) async {
    final text = jsonEncode(args);
    final h = handle;
    final res = await Isolate.run(() {
      final lib = _Lib.instance;
      final p = text.toNativeUtf8();
      final d = _copyIn(data);
      final x = extra == null ? nullptr : _copyIn(extra);
      try {
        return lib.take(lib.sendMedia(h, p, d, data.length, x, extra?.length ?? 0));
      } finally {
        malloc.free(p);
        _wipeFree(d, data.length);
        if (x != nullptr) _wipeFree(x, extra!.length);
      }
    });
    return _unwrap(res);
  }

  /// Файл сообщения целиком (JPEG, MP4, файл) или null, если он ещё не пришёл.
  /// Голосовое с `wav` — сразу WAV для проигрывания.
  Future<Uint8List?> media(String contact, int seq, {bool wav = false}) async {
    final text = jsonEncode({'contact': contact, 'seq': seq, 'wav': wav});
    final h = handle;
    return Isolate.run(() {
      final lib = _Lib.instance;
      final p = text.toNativeUtf8();
      final len = malloc<Uint64>();
      try {
        final ptr = lib.media(h, p, len);
        if (ptr == nullptr) return null;
        final out = Uint8List.fromList(ptr.asTypedList(len.value));
        lib.freeBytes(ptr, len.value);
        return out;
      } finally {
        malloc.free(p);
        malloc.free(len);
      }
    });
  }

  static Pointer<Uint8> _copyIn(Uint8List data) {
    final p = malloc<Uint8>(data.isEmpty ? 1 : data.length);
    p.asTypedList(data.length).setAll(0, data);
    return p;
  }

  /// Пиксели фото — тоже личное: затираем копию перед тем, как отдать память.
  static void _wipeFree(Pointer<Uint8> p, int len) {
    p.asTypedList(len).fillRange(0, len, 0);
    malloc.free(p);
  }

  /// Остановить движок и закрыть хранилище.
  Future<void> close() async {
    final h = handle;
    await Isolate.run(() => _Lib.instance.close(h));
    _events = null;
  }

  /// Уничтожить все данные.
  Future<void> wipe() async {
    await call('wipe');
    _events = null;
  }

  bool get running => _events != null;
}
