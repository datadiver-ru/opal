// Заголовок окна на Windows. Сначала его ставит runner (main.cpp) по языку
// системы; после выбора языка в настройках Опал меняет его сам.

import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

/// Ставит заголовок всем окнам Flutter этого процесса.
void setWindowTitle(String title) {
  if (!Platform.isWindows) return;
  try {
    final user32 = DynamicLibrary.open('user32.dll');
    final findWindowEx = user32.lookupFunction<
      IntPtr Function(IntPtr, IntPtr, Pointer<Utf16>, Pointer<Utf16>),
      int Function(int, int, Pointer<Utf16>, Pointer<Utf16>)
    >('FindWindowExW');
    final threadProcessId = user32
        .lookupFunction<Uint32 Function(IntPtr, Pointer<Uint32>), int Function(int, Pointer<Uint32>)>(
          'GetWindowThreadProcessId',
        );
    final setText = user32
        .lookupFunction<Int32 Function(IntPtr, Pointer<Utf16>), int Function(int, Pointer<Utf16>)>('SetWindowTextW');
    final cls = 'FLUTTER_RUNNER_WIN32_WINDOW'.toNativeUtf16();
    final text = title.toNativeUtf16();
    final owner = calloc<Uint32>();
    try {
      var hwnd = 0;
      while ((hwnd = findWindowEx(0, hwnd, cls, nullptr)) != 0) {
        threadProcessId(hwnd, owner);
        if (owner.value == pid) setText(hwnd, text);
      }
    } finally {
      calloc.free(cls);
      calloc.free(text);
      calloc.free(owner);
    }
  } catch (_) {
    // Не вышло — останется заголовок от runner.
  }
}
