#ifndef RUNNER_TRAY_H_
#define RUNNER_TRAY_H_

#include <flutter/binary_messenger.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>
#include <windows.h>

#include <memory>
#include <string>

// Background mode on Windows: an icon in the notification area, the window
// hides there on close, and new messages show a system notification.
//
// Dart drives it over the "opal/background" channel (same as Android):
//   start {tip, open, quit}  - show the icon; closing the window hides it
//   stop                     - remove the icon; closing the window quits
//   notify {title, text}     - show a notification (only while the icon is up)
//   clear                    - remove the current notification
class Tray {
 public:
  Tray(HWND window, flutter::BinaryMessenger* messenger);
  ~Tray();

  // Handles tray-related window messages. Returns true when consumed.
  bool HandleMessage(UINT message, WPARAM wparam, LPARAM lparam, LRESULT* result);

  // Brings the window back from the tray (or from minimized).
  void ShowWindowFront();

 private:
  void Start(const std::wstring& tip, const std::wstring& open, const std::wstring& quit);
  void Stop();
  void Notify(const std::wstring& title, const std::wstring& text);
  void ClearNotification();
  void AddIcon();
  void ShowMenu();
  void Quit();

  HWND window_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  bool active_ = false;
  bool quitting_ = false;
  std::wstring tip_;
  std::wstring open_label_;
  std::wstring quit_label_;
  UINT taskbar_created_ = 0;
};

// One Opal per data folder: a second launch asks the first one to show its
// window and exits. Returns false when another instance already runs.
bool AcquireSingleInstance();

// Message the first instance receives when a second launch asks it to show up.
UINT ShowRequestMessage();

#endif  // RUNNER_TRAY_H_
