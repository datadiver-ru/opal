// Фото, видео и файлы: выбор, подготовка к отправке, сохранение.
//
// Фото уходит в ядро пикселями: здесь картинка только раскодируется (с поворотом),
// а новый JPEG без метаданных собирает ядро (opal-media). Видео уходит файлом —
// ядро вычищает из него место съёмки, модель и даты.
//
// Android: системное окно выбора фото (MainActivity.kt, Media.kt) — Опалу не нужен
// доступ ко всей галерее. Windows: обычное окно «Открыть» (comdlg32) — только фото.
// Любой файл: системные окна «Открыть» и «Сохранить как» (на Android — документы,
// без доступа ко всей памяти).

import 'dart:async';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';
import 'dart:ui' as ui;

import 'package:ffi/ffi.dart';
import 'package:flutter/services.dart';

import 'autolock.dart';
import 'i18n.dart';

/// Выбранный файл, готовый к отправке.
class PickedMedia {
  PickedMedia.photo({required this.data, required this.width, required this.height})
    : kind = 'photo',
      durationMs = 0,
      thumb = null,
      thumbWidth = 0,
      thumbHeight = 0;

  PickedMedia.video({
    required this.data,
    required this.width,
    required this.height,
    required this.durationMs,
    this.thumb,
    this.thumbWidth = 0,
    this.thumbHeight = 0,
  }) : kind = 'video';

  /// 'photo' или 'video'.
  final String kind;

  /// Фото — пиксели RGBA `width`×`height`; видео — сам файл.
  final Uint8List data;
  final int width;
  final int height;
  final int durationMs;

  /// Видео: кадр-обложка RGBA.
  final Uint8List? thumb;
  final int thumbWidth;
  final int thumbHeight;

  bool get isPhoto => kind == 'photo';
}

/// Выбранный файл (не фото): имя и содержимое.
class PickedFile {
  PickedFile(this.name, this.data);
  final String name;
  final Uint8List data;
}

/// Больше файл не отправить (как MAX_MEDIA в движке).
const maxFile = 20 * 1024 * 1024;

class MediaError implements Exception {
  MediaError(this.message);
  final String message;
  @override
  String toString() => message;
}

abstract final class MediaPicker {
  static const _window = MethodChannel('opal/window');

  /// Видео выбирается и смотрится пока только на телефоне.
  static bool get videos => Platform.isAndroid;

  /// Открывает выбор файла. null — закрыли.
  static Future<PickedMedia?> pick() async {
    // Окно выбора уводит Опал с экрана — автоблокировке это не повод.
    AutoLock.instance.hold = true;
    try {
      if (Platform.isAndroid) return await _pickAndroid();
      if (Platform.isWindows) return await _pickWindows();
      return null;
    } finally {
      AutoLock.instance.hold = false;
      AutoLock.instance.activity();
    }
  }

  static Future<PickedMedia?> _pickAndroid() async {
    final Map<String, dynamic>? m;
    try {
      m = await _window.invokeMapMethod<String, dynamic>('pickMedia');
    } on PlatformException catch (e) {
      throw MediaError(e.message ?? tr('Не удалось открыть файл'));
    }
    if (m == null) return null;
    final error = m['error'] as String?;
    if (error == 'too_long') {
      throw MediaError(tr('Видео длиннее полутора минут. Пока Опал отправляет видео до 1,5 минуты'));
    }
    if (error == 'too_large') {
      throw MediaError(tr('Видео больше 20 МБ даже после сжатия. Попробуйте покороче'));
    }
    if (error != null) throw MediaError(tr('Не удалось прочитать файл'));
    if (m['kind'] == 'photo') {
      return PickedMedia.photo(data: m['rgba'] as Uint8List, width: m['width'] as int, height: m['height'] as int);
    }
    return PickedMedia.video(
      data: m['data'] as Uint8List,
      width: m['width'] as int,
      height: m['height'] as int,
      durationMs: m['duration_ms'] as int,
      thumb: m['thumb'] as Uint8List?,
      thumbWidth: m['thumb_width'] as int? ?? 0,
      thumbHeight: m['thumb_height'] as int? ?? 0,
    );
  }

  static Future<PickedMedia?> _pickWindows() async {
    final owner = _owner();
    // Перевод — здесь: у отдельного потока свой, ненастроенный язык.
    final images = tr('Изображения');
    final filter = '$images\u0000*.jpg;*.jpeg;*.png;*.webp;*.gif;*.bmp;*.heic\u0000\u0000';
    final title = tr('Фото для отправки');
    final path = await Isolate.run(() => _fileDialog(owner, filter, title));
    if (path == null) return null;
    final file = File(path);
    if (await file.length() > 60 * 1024 * 1024) throw MediaError(tr('Файл слишком большой для фото'));
    final bytes = await file.readAsBytes();
    try {
      return await _decode(bytes);
    } catch (_) {
      throw MediaError(tr('Это не похоже на картинку, которую можно открыть'));
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }

  /// JPEG или PNG → пиксели (для пересылки фото: ядро соберёт новый JPEG).
  static Future<PickedMedia> decodePhoto(Uint8List bytes) => _decode(bytes);

  /// Картинка → пиксели. Огромные снимки сразу уменьшаются (до 4000 по большей
  /// стороне, пропорции сохраняются), окончательно — до 1600 в ядре.
  static Future<PickedMedia> _decode(Uint8List bytes) async {
    final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
    final descriptor = await ui.ImageDescriptor.encoded(buffer);
    final side = descriptor.width > descriptor.height ? descriptor.width : descriptor.height;
    final codec = side > 4000
        ? await descriptor.instantiateCodec(targetWidth: (descriptor.width * 4000 / side).round())
        : await descriptor.instantiateCodec();
    final frame = await codec.getNextFrame();
    final image = frame.image;
    try {
      final data = await image.toByteData(format: ui.ImageByteFormat.rawStraightRgba);
      if (data == null) throw MediaError(tr('Не удалось раскодировать картинку'));
      return PickedMedia.photo(data: data.buffer.asUint8List(), width: image.width, height: image.height);
    } finally {
      image.dispose();
      codec.dispose();
      descriptor.dispose();
      buffer.dispose();
    }
  }

  /// Любой файл для отправки. null — закрыли.
  static Future<PickedFile?> pickFile() async {
    AutoLock.instance.hold = true;
    try {
      if (Platform.isAndroid) {
        final Map<String, dynamic>? m;
        try {
          m = await _window.invokeMapMethod<String, dynamic>('pickFile');
        } on PlatformException catch (e) {
          throw MediaError(e.message ?? tr('Не удалось открыть файл'));
        }
        if (m == null) return null;
        if (m['error'] == 'too_large') throw MediaError(tr('Файл больше 20 МБ — такой Опал пока не отправит'));
        if (m['error'] != null) throw MediaError(tr('Не удалось прочитать файл'));
        return PickedFile(m['name'] as String? ?? 'file', m['data'] as Uint8List);
      }
      if (!Platform.isWindows) return null;
      final owner = _owner();
      final all = tr('Все файлы');
      final filter = '$all\u0000*.*\u0000\u0000';
      final title = tr('Файл для отправки');
      final path = await Isolate.run(() => _fileDialog(owner, filter, title));
      if (path == null) return null;
      final file = File(path);
      if (await file.length() > maxFile) throw MediaError(tr('Файл больше 20 МБ — такой Опал пока не отправит'));
      try {
        return PickedFile(path.split(RegExp(r'[\\/]')).last, await file.readAsBytes());
      } on FileSystemException {
        throw MediaError(tr('Не удалось прочитать файл'));
      }
    } finally {
      AutoLock.instance.hold = false;
      AutoLock.instance.activity();
    }
  }

  /// Сохранить полученный файл туда, куда скажут. true — сохранили.
  static Future<bool> saveFile(String name, Uint8List data) async {
    AutoLock.instance.hold = true;
    try {
      if (Platform.isAndroid) {
        try {
          return await _window.invokeMethod<bool>('saveFile', {'name': name, 'data': data}) ?? false;
        } on PlatformException {
          return false;
        }
      }
      if (!Platform.isWindows) return false;
      final owner = _owner();
      final all = tr('Все файлы');
      final filter = '$all\u0000*.*\u0000\u0000';
      final title = tr('Сохранить файл');
      final path = await Isolate.run(() => _fileDialog(owner, filter, title, save: name));
      if (path == null) return false;
      try {
        await File(path).writeAsBytes(data, flush: true);
        return true;
      } on FileSystemException {
        throw MediaError(tr('Не удалось сохранить файл'));
      }
    } finally {
      AutoLock.instance.hold = false;
      AutoLock.instance.activity();
    }
  }

  static int _owner() => _user32.lookupFunction<IntPtr Function(), int Function()>('GetForegroundWindow')();

  /// Видео из памяти — в свой плеер (Android). Пока он открыт, Опал не запирается.
  static Future<void> playVideo(Uint8List bytes) async {
    AutoLock.instance.holdUntilBack();
    await _window.invokeMethod('playVideo', bytes);
  }

  /// Пиксели RGBA → картинка для предпросмотра.
  static Future<ui.Image> image(Uint8List rgba, int width, int height) {
    final done = Completer<ui.Image>();
    ui.decodeImageFromPixels(rgba, width, height, ui.PixelFormat.rgba8888, done.complete);
    return done.future;
  }
}

// --- Окно «Открыть» на Windows ---

final DynamicLibrary _user32 = DynamicLibrary.open('user32.dll');

final class _OpenFileName extends Struct {
  @Uint32()
  external int lStructSize;
  @IntPtr()
  external int hwndOwner;
  @IntPtr()
  external int hInstance;
  external Pointer<Utf16> lpstrFilter;
  external Pointer<Utf16> lpstrCustomFilter;
  @Uint32()
  external int nMaxCustFilter;
  @Uint32()
  external int nFilterIndex;
  external Pointer<Utf16> lpstrFile;
  @Uint32()
  external int nMaxFile;
  external Pointer<Utf16> lpstrFileTitle;
  @Uint32()
  external int nMaxFileTitle;
  external Pointer<Utf16> lpstrInitialDir;
  external Pointer<Utf16> lpstrTitle;
  @Uint32()
  external int flags;
  @Uint16()
  external int nFileOffset;
  @Uint16()
  external int nFileExtension;
  external Pointer<Utf16> lpstrDefExt;
  @IntPtr()
  external int lCustData;
  external Pointer<Void> lpfnHook;
  external Pointer<Utf16> lpTemplateName;
  external Pointer<Void> pvReserved;
  @Uint32()
  external int dwReserved;
  @Uint32()
  external int flagsEx;
}

const _ofnFileMustExist = 0x1000;
const _ofnPathMustExist = 0x800;
const _ofnNoChangeDir = 0x8;
const _ofnExplorer = 0x80000;
const _ofnOverwritePrompt = 0x2;
// Не добавлять файл в «Недавние документы» Windows: никаких следов, что его открывали в Опале.
const _ofnDontAddToRecent = 0x02000000;

/// Окно «Открыть» (или «Сохранить как», если задано имя [save]) в отдельном потоке:
/// у окна свой цикл сообщений. [filter] — «название\0маски\0\0». null — отмена.
String? _fileDialog(int owner, String filter, String title, {String? save}) {
  final ole32 = DynamicLibrary.open('ole32.dll');
  final coInit = ole32.lookupFunction<Int32 Function(Pointer<Void>, Uint32), int Function(Pointer<Void>, int)>('CoInitializeEx');
  final coUninit = ole32.lookupFunction<Void Function(), void Function()>('CoUninitialize');
  final open = DynamicLibrary.open('comdlg32.dll').lookupFunction<
    Int32 Function(Pointer<_OpenFileName>),
    int Function(Pointer<_OpenFileName>)
  >(save == null ? 'GetOpenFileNameW' : 'GetSaveFileNameW');
  coInit(nullptr, 2); // однопоточный апартамент — так нужно окнам выбора файла
  const max = 4096;
  final ofn = calloc<_OpenFileName>();
  final buffer = calloc<Uint16>(max);
  final file = buffer.cast<Utf16>();
  if (save != null) {
    // Предложенное имя — в поле «Имя файла».
    final units = save.codeUnits;
    for (var i = 0; i < units.length && i < max - 1; i++) {
      buffer[i] = units[i];
    }
  }
  final filterN = filter.toNativeUtf16();
  final titleN = title.toNativeUtf16();
  final flags = save == null
      ? _ofnFileMustExist | _ofnPathMustExist
      : _ofnOverwritePrompt | _ofnPathMustExist;
  try {
    ofn.ref
      ..lStructSize = sizeOf<_OpenFileName>()
      ..hwndOwner = owner
      ..lpstrFilter = filterN
      ..nFilterIndex = 1
      ..lpstrFile = file
      ..nMaxFile = max
      ..lpstrTitle = titleN
      ..flags = flags | _ofnNoChangeDir | _ofnExplorer | _ofnDontAddToRecent;
    if (open(ofn) == 0) return null;
    return file.toDartString();
  } finally {
    calloc.free(ofn);
    calloc.free(buffer);
    calloc.free(filterN);
    calloc.free(titleN);
    coUninit();
  }
}
