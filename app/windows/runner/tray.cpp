#include "tray.h"

#include <flutter/standard_method_codec.h>
#include <shellapi.h>

#include <functional>

#include "resource.h"

namespace {

constexpr UINT kTrayCallback = WM_APP + 1;
constexpr UINT kTrayId = 1;
constexpr UINT kMenuOpen = 1;
constexpr UINT kMenuQuit = 2;

std::wstring Widen(const std::string& utf8) {
  if (utf8.empty()) return std::wstring();
  int n = ::MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), nullptr, 0);
  std::wstring out(n, L'\0');
  ::MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), out.data(), n);
  return out;
}

std::wstring Arg(const flutter::EncodableValue* args, const char* key, const wchar_t* fallback) {
  if (const auto* map = std::get_if<flutter::EncodableMap>(args)) {
    auto it = map->find(flutter::EncodableValue(std::string(key)));
    if (it != map->end()) {
      if (const auto* s = std::get_if<std::string>(&it->second)) return Widen(*s);
    }
  }
  return fallback;
}

void Copy(wchar_t* dst, size_t cap, const std::wstring& src) {
  wcsncpy_s(dst, cap, src.c_str(), _TRUNCATE);
}

NOTIFYICONDATAW BaseData(HWND window) {
  NOTIFYICONDATAW nid = {};
  nid.cbSize = sizeof(nid);
  nid.hWnd = window;
  nid.uID = kTrayId;
  return nid;
}

}  // namespace

namespace {

// Debug builds can run several profiles side by side (OPAL_DATA_DIR).
std::wstring InstanceKey() {
  wchar_t buf[1024];
  DWORD n = ::GetEnvironmentVariableW(L"OPAL_DATA_DIR", buf, ARRAYSIZE(buf));
  if (n == 0 || n >= ARRAYSIZE(buf)) return L"default";
  return std::to_wstring(std::hash<std::wstring>{}(std::wstring(buf, n)));
}

}  // namespace

UINT ShowRequestMessage() {
  static const UINT message = ::RegisterWindowMessageW((L"Opal-show-" + InstanceKey()).c_str());
  return message;
}

bool AcquireSingleInstance() {
  // The handle stays open for the life of the process on purpose.
  HANDLE mutex = ::CreateMutexW(nullptr, FALSE, (L"Local\\Opal-" +InstanceKey()).c_str());
  if (mutex != nullptr && ::GetLastError() == ERROR_ALREADY_EXISTS) {
    ::AllowSetForegroundWindow(ASFW_ANY);
    ::PostMessageW(HWND_BROADCAST, ShowRequestMessage(), 0, 0);
    return false;
  }
  return true;
}

Tray::Tray(HWND window, flutter::BinaryMessenger* messenger) : window_(window) {
  taskbar_created_ = ::RegisterWindowMessageW(L"TaskbarCreated");
  channel_ = std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
      messenger, "opal/background", &flutter::StandardMethodCodec::GetInstance());
  channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    const std::string& name = call.method_name();
    const flutter::EncodableValue* args = call.arguments();
    if (name == "start") {
      Start(Arg(args, "tip", L"Opal"), Arg(args, "open", L"Open"), Arg(args, "quit", L"Quit"));
    } else if (name == "stop") {
      Stop();
    } else if (name == "notify") {
      Notify(Arg(args, "title", L"Opal"), Arg(args, "text", L""));
    } else if (name == "clear") {
      ClearNotification();
    } else {
      result->NotImplemented();
      return;
    }
    result->Success();
  });
}

Tray::~Tray() {
  if (active_) {
    NOTIFYICONDATAW nid = BaseData(window_);
    ::Shell_NotifyIconW(NIM_DELETE, &nid);
  }
  if (channel_) channel_->SetMethodCallHandler(nullptr);
}

void Tray::Start(const std::wstring& tip, const std::wstring& open, const std::wstring& quit) {
  tip_ = tip;
  open_label_ = open;
  quit_label_ = quit;
  if (active_) {
    // Language may have changed: refresh the tooltip.
    NOTIFYICONDATAW nid = BaseData(window_);
    nid.uFlags = NIF_TIP | NIF_SHOWTIP;
    Copy(nid.szTip, ARRAYSIZE(nid.szTip), tip_);
    ::Shell_NotifyIconW(NIM_MODIFY, &nid);
    return;
  }
  active_ = true;
  AddIcon();
}

void Tray::AddIcon() {
  NOTIFYICONDATAW nid = BaseData(window_);
  nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
  nid.uCallbackMessage = kTrayCallback;
  nid.hIcon = static_cast<HICON>(::LoadImageW(::GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDI_APP_ICON), IMAGE_ICON,
                                              ::GetSystemMetrics(SM_CXSMICON), ::GetSystemMetrics(SM_CYSMICON), 0));
  Copy(nid.szTip, ARRAYSIZE(nid.szTip), tip_);
  ::Shell_NotifyIconW(NIM_ADD, &nid);
  nid.uVersion = NOTIFYICON_VERSION_4;
  ::Shell_NotifyIconW(NIM_SETVERSION, &nid);
}

void Tray::Stop() {
  if (!active_) return;
  active_ = false;
  NOTIFYICONDATAW nid = BaseData(window_);
  ::Shell_NotifyIconW(NIM_DELETE, &nid);
  // Never leave a hidden window without a way back.
  if (!::IsWindowVisible(window_)) ShowWindowFront();
}

void Tray::Notify(const std::wstring& title, const std::wstring& text) {
  if (!active_) return;
  NOTIFYICONDATAW nid = BaseData(window_);
  nid.uFlags = NIF_INFO;
  nid.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
  Copy(nid.szInfoTitle, ARRAYSIZE(nid.szInfoTitle), title);
  Copy(nid.szInfo, ARRAYSIZE(nid.szInfo), text);
  ::Shell_NotifyIconW(NIM_MODIFY, &nid);
}

void Tray::ClearNotification() {
  if (!active_) return;
  NOTIFYICONDATAW nid = BaseData(window_);
  nid.uFlags = NIF_INFO;  // Empty text removes the balloon.
  ::Shell_NotifyIconW(NIM_MODIFY, &nid);
}

void Tray::ShowWindowFront() {
  ::ShowWindow(window_, ::IsIconic(window_) ? SW_RESTORE : SW_SHOW);
  ::SetForegroundWindow(window_);
}

void Tray::ShowMenu() {
  HMENU menu = ::CreatePopupMenu();
  ::AppendMenuW(menu, MF_STRING, kMenuOpen, open_label_.c_str());
  ::AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
  ::AppendMenuW(menu, MF_STRING, kMenuQuit, quit_label_.c_str());
  ::SetMenuDefaultItem(menu, kMenuOpen, FALSE);
  POINT pt;
  ::GetCursorPos(&pt);
  ::SetForegroundWindow(window_);  // Otherwise the menu does not close on outside click.
  UINT cmd = ::TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, window_, nullptr);
  ::DestroyMenu(menu);
  ::PostMessageW(window_, WM_NULL, 0, 0);
  if (cmd == kMenuOpen) ShowWindowFront();
  if (cmd == kMenuQuit) Quit();
}

void Tray::Quit() {
  quitting_ = true;
  ::PostMessageW(window_, WM_CLOSE, 0, 0);
}

bool Tray::HandleMessage(UINT message, WPARAM wparam, LPARAM lparam, LRESULT* result) {
  if (message == ShowRequestMessage()) {
    ShowWindowFront();
    *result = 0;
    return true;
  }
  if (message == taskbar_created_ && taskbar_created_ != 0) {
    if (active_) AddIcon();  // Explorer restarted: the icon is gone.
    return false;
  }
  switch (message) {
    case WM_CLOSE:
      if (active_ && !quitting_) {
        ::ShowWindow(window_, SW_HIDE);
        *result = 0;
        return true;
      }
      return false;
    case kTrayCallback:
      switch (LOWORD(lparam)) {
        case NIN_SELECT:
        case NIN_KEYSELECT:
        case NIN_BALLOONUSERCLICK:
        case WM_LBUTTONDBLCLK:
          ShowWindowFront();
          break;
        case WM_CONTEXTMENU:
          ShowMenu();
          break;
      }
      *result = 0;
      return true;
  }
  (void)wparam;
  return false;
}
