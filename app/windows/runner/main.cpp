#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>

#include "flutter_window.h"
#include "tray.h"
#include "utils.h"

// Languages whose speakers usually read Russian (same list as i18n.dart).
static bool SystemReadsRussian() {
  switch (PRIMARYLANGID(::GetUserDefaultUILanguage())) {
    case LANG_RUSSIAN:
    case LANG_BELARUSIAN:
    case LANG_UKRAINIAN:
    case LANG_KAZAK:
    case LANG_KYRGYZ:
    case LANG_UZBEK:
    case LANG_TAJIK:
    case LANG_TURKMEN:
      return true;
    default:
      return false;
  }
}

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Already running (maybe hidden in the tray): show that window instead.
  if (!AcquireSingleInstance()) {
    return EXIT_SUCCESS;
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");

  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);
  Win32Window::Point origin(10, 10);
  Win32Window::Size size(1120, 740);
  // Title follows the Windows language; Opal applies the in-app choice itself.
  if (!window.Create(SystemReadsRussian() ? L"\u041E\u043F\u0430\u043B" : L"Opal", origin, size)) {
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  ::CoUninitialize();
  return EXIT_SUCCESS;
}
