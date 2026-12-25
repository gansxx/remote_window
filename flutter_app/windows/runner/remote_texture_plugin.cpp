#include "remote_texture_plugin.h"

#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>
#include <flutter/plugin_registrar_windows.h>
#include <flutter/standard_method_codec.h>
#include <flutter/texture_registrar.h>

#include <commctrl.h>
#include <shellapi.h>
#include <windows.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {

using FnPollFrameRgba = int32_t (*)(uint64_t last_seq, uint8_t* out_buf,
                                    uint32_t buf_cap, uint64_t* out_seq,
                                    uint32_t* out_w, uint32_t* out_h,
                                    uint32_t* out_cap_w, uint32_t* out_cap_h);
using FnSendMouseRel = void (*)(int32_t dx, int32_t dy);
using FnSendMouseBtn = void (*)(uint8_t button, uint8_t pressed);
using FnSendMouseWheel = void (*)(float delta_x, float delta_y);
using FnSendKey = void (*)(uint16_t vk, uint8_t pressed);
using FnReleaseAllKeys = void (*)();
using FnShutdown = void (*)();

struct CoreFns {
  HMODULE dll = nullptr;
  FnPollFrameRgba poll_frame_rgba = nullptr;
  FnSendMouseRel send_mouse_rel = nullptr;
  FnSendMouseBtn send_mouse_btn = nullptr;
  FnSendMouseWheel send_mouse_wheel = nullptr;
  FnSendKey send_key = nullptr;
  FnReleaseAllKeys release_all_keys = nullptr;
  FnShutdown shutdown = nullptr;

  void EnsureLoaded() {
    if (dll != nullptr) return;
    wchar_t exe_path[MAX_PATH] = {0};
    GetModuleFileNameW(nullptr, exe_path, MAX_PATH);
    std::filesystem::path dir = std::filesystem::path(exe_path).parent_path();
    std::filesystem::path local_dll = dir / L"remote_window.dll";
    if (std::filesystem::exists(local_dll)) {
      dll = LoadLibraryW(local_dll.c_str());
    }
    if (dll == nullptr) {
      dll = LoadLibraryW(L"remote_window.dll");
    }
    if (dll != nullptr) {
      poll_frame_rgba = reinterpret_cast<FnPollFrameRgba>(
          GetProcAddress(dll, "rw_client_poll_frame_rgba"));
      send_mouse_rel = reinterpret_cast<FnSendMouseRel>(
          GetProcAddress(dll, "rw_client_send_mouse_rel"));
      send_mouse_btn = reinterpret_cast<FnSendMouseBtn>(
          GetProcAddress(dll, "rw_client_send_mouse_btn"));
      send_mouse_wheel = reinterpret_cast<FnSendMouseWheel>(
          GetProcAddress(dll, "rw_client_send_mouse_wheel"));
      send_key = reinterpret_cast<FnSendKey>(
          GetProcAddress(dll, "rw_client_send_key"));
      release_all_keys = reinterpret_cast<FnReleaseAllKeys>(
          GetProcAddress(dll, "rw_client_release_all_keys"));
      shutdown = reinterpret_cast<FnShutdown>(
          GetProcAddress(dll, "rw_shutdown"));
    }
  }
};

struct FrameBuffer {
  uint32_t width = 0;
  uint32_t height = 0;
  std::vector<uint8_t> rgba;
  FlutterDesktopPixelBuffer descriptor = {};
};

constexpr UINT_PTR kSubclassId = 0x5257464C;  // "RWFL"

class RemoteTexturePlugin;
RemoteTexturePlugin* g_instance = nullptr;
HHOOK g_kb_hook = nullptr;

class RemoteTexturePlugin {
 public:
  RemoteTexturePlugin(flutter::PluginRegistrarWindows* registrar, HWND hwnd)
      : registrar_(registrar),
        texture_registrar_(registrar->texture_registrar()),
        hwnd_(hwnd) {
    core_.EnsureLoaded();
    if (hwnd_ != nullptr) {
      subclass_attached_ = SetWindowSubclass(
          hwnd_, &RemoteTexturePlugin::SubclassProc, kSubclassId,
          reinterpret_cast<DWORD_PTR>(this));
    }

    channel_ = std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
        registrar_->messenger(), "com.gansxx.remotewindow/native",
        &flutter::StandardMethodCodec::GetInstance());

    channel_->SetMethodCallHandler(
        [this](const flutter::MethodCall<flutter::EncodableValue>& call,
               std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>
                   result) { HandleMethodCall(call, std::move(result)); });
  }

  ~RemoteTexturePlugin() {
    SetKeyboardHookEnabled(false);
    SetMouseCaptureEnabled(false);
    StopTexture();
    if (subclass_attached_ && hwnd_ != nullptr) {
      RemoveWindowSubclass(hwnd_, &RemoteTexturePlugin::SubclassProc, kSubclassId);
      subclass_attached_ = false;
    }
  }

  void NotifyHotkey(const char* name) {
    if (channel_) {
      channel_->InvokeMethod(
          "onHotkey",
          std::make_unique<flutter::EncodableValue>(std::string(name)));
    }
  }

  void NotifyFocusLost() {
    if (channel_) {
      channel_->InvokeMethod("onFocusLost", nullptr);
    }
  }

  HWND hwnd() const { return hwnd_; }
  bool keyboard_hook_active() const { return kb_hook_enabled_.load(); }
  bool control_active() const { return control_active_.load(); }
  CoreFns& core() { return core_; }

  static bool IsLocalEscapeHotkey(DWORD vk) {
    if (vk == VK_F11) return true;
    bool ctrl = (GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0;
    bool alt = (GetAsyncKeyState(VK_MENU) & 0x8000) != 0;
    bool shift = (GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0;
    if (ctrl && alt && shift && (vk == 'M' || vk == 'Z')) {
      return true;
    }
    return false;
  }

 private:
  static LRESULT CALLBACK LowLevelKeyboardProc(int nCode, WPARAM wParam,
                                               LPARAM lParam) {
    if (nCode == HC_ACTION && g_instance != nullptr &&
        g_instance->keyboard_hook_active() &&
        GetForegroundWindow() == g_instance->hwnd()) {
      auto* kbd = reinterpret_cast<KBDLLHOOKSTRUCT*>(lParam);
      if (kbd != nullptr) {
        bool pressed = (wParam == WM_KEYDOWN || wParam == WM_SYSKEYDOWN);
        bool released = (wParam == WM_KEYUP || wParam == WM_SYSKEYUP);
        if (pressed || released) {
          DWORD vk = kbd->vkCode;
          // Always allow local escape hotkeys to pass through so user is never trapped.
          if (IsLocalEscapeHotkey(vk)) {
            if (pressed) {
              if (vk == VK_F11) g_instance->NotifyHotkey("fullscreen");
              else if (vk == 'M') g_instance->NotifyHotkey("menu");
              else if (vk == 'Z') g_instance->NotifyHotkey("mouse_mode");
            }
            return 1;
          }
          bool alt = (GetAsyncKeyState(VK_MENU) & 0x8000) != 0 ||
                     (kbd->flags & LLKHF_ALTDOWN) != 0;
          bool win = (GetAsyncKeyState(VK_LWIN) & 0x8000) != 0 ||
                     (GetAsyncKeyState(VK_RWIN) & 0x8000) != 0;
          bool ctrl = (GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0;
          bool shift = (GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0;

          bool is_system_combo =
              (vk == VK_LWIN || vk == VK_RWIN) ||
              win ||
              (alt && (vk == VK_TAB || vk == VK_F4 || vk == VK_ESCAPE ||
                       vk == VK_SPACE)) ||
              (ctrl && shift && vk == VK_ESCAPE);

          if (is_system_combo && g_instance->core().send_key != nullptr) {
            g_instance->core().send_key(static_cast<uint16_t>(vk),
                                        pressed ? 1 : 0);
            return 1;
          }
        }
      }
    }
    return CallNextHookEx(g_kb_hook, nCode, wParam, lParam);
  }

  static LRESULT CALLBACK SubclassProc(HWND hWnd, UINT uMsg, WPARAM wParam,
                                       LPARAM lParam, UINT_PTR uIdSubclass,
                                       DWORD_PTR dwRefData) {
    auto* self = reinterpret_cast<RemoteTexturePlugin*>(dwRefData);
    if (self != nullptr) {
      switch (uMsg) {
        case WM_SETCURSOR:
          if (self->mouse_capture_enabled_.load() &&
              LOWORD(lParam) == HTCLIENT) {
            SetCursor(nullptr);
            return 1;
          }
          break;
        case WM_INPUT:
          if (self->mouse_capture_enabled_.load() &&
              self->control_active_.load() && GetForegroundWindow() == hWnd) {
            self->ProcessRawMouse(reinterpret_cast<HRAWINPUT>(lParam));
            return 0;
          }
          break;
        case WM_ACTIVATE:
          if (LOWORD(wParam) == WA_INACTIVE) {
            self->OnFocusLostSafety();
          } else if (self->mouse_capture_enabled_.load()) {
            self->ApplyClipCursor();
          }
          break;
        case WM_KILLFOCUS:
          self->OnFocusLostSafety();
          break;
        case WM_KEYDOWN:
        case WM_SYSKEYDOWN: {
          DWORD vk = static_cast<DWORD>(wParam & 0xFFFF);
          bool is_repeat = (lParam & (1LL << 30)) != 0;
          if (IsLocalEscapeHotkey(vk)) {
            if (!is_repeat) {
              if (vk == VK_F11) self->NotifyHotkey("fullscreen");
              else if (vk == 'M') self->NotifyHotkey("menu");
              else if (vk == 'Z') self->NotifyHotkey("mouse_mode");
            }
            return 0;
          }
          // Pass through isRepeat so remote long-press auto-repeat works!
          if (self->control_active_.load() && self->core_.send_key != nullptr) {
            self->core_.send_key(static_cast<uint16_t>(vk), 1);
          }
          break;
        }
        case WM_KEYUP:
        case WM_SYSKEYUP: {
          DWORD vk = static_cast<DWORD>(wParam & 0xFFFF);
          if (self->control_active_.load() && !IsLocalEscapeHotkey(vk) &&
              self->core_.send_key != nullptr) {
            self->core_.send_key(static_cast<uint16_t>(vk), 0);
          }
          break;
        }
      }
    }
    return DefSubclassProc(hWnd, uMsg, wParam, lParam);
  }

  void HandleMethodCall(
      const flutter::MethodCall<flutter::EncodableValue>& call,
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
    const auto& method = call.method_name();
    if (method == "initTexture") {
      int64_t tid = StartTexture();
      result->Success(flutter::EncodableValue(tid));
    } else if (method == "disposeTexture") {
      StopTexture();
      result->Success(flutter::EncodableValue(true));
    } else if (method == "setMouseCapture") {
      bool enabled = false;
      bool control = true;
      if (const auto* map = std::get_if<flutter::EncodableMap>(call.arguments())) {
        auto it_e = map->find(flutter::EncodableValue("enabled"));
        if (it_e != map->end()) {
          if (const auto* b = std::get_if<bool>(&it_e->second)) enabled = *b;
        }
        auto it_c = map->find(flutter::EncodableValue("control"));
        if (it_c != map->end()) {
          if (const auto* b = std::get_if<bool>(&it_c->second)) control = *b;
        }
      }
      control_active_.store(control);
      SetMouseCaptureEnabled(enabled);
      result->Success(flutter::EncodableValue(true));
    } else if (method == "setKeyboardHook") {
      bool enabled = false;
      if (const auto* map = std::get_if<flutter::EncodableMap>(call.arguments())) {
        auto it_e = map->find(flutter::EncodableValue("enabled"));
        if (it_e != map->end()) {
          if (const auto* b = std::get_if<bool>(&it_e->second)) enabled = *b;
        }
      }
      SetKeyboardHookEnabled(enabled);
      result->Success(flutter::EncodableValue(true));
    } else if (method == "setFullscreen") {
      bool enabled = false;
      if (const auto* map = std::get_if<flutter::EncodableMap>(call.arguments())) {
        auto it_e = map->find(flutter::EncodableValue("enabled"));
        if (it_e != map->end()) {
          if (const auto* b = std::get_if<bool>(&it_e->second)) enabled = *b;
        }
      }
      SetFullscreen(enabled);
      result->Success(flutter::EncodableValue(true));
    } else if (method == "launchWindowsUpdater") {
      std::string zip_path;
      std::string target_dir;
      std::string exe_name;
      if (const auto* map = std::get_if<flutter::EncodableMap>(call.arguments())) {
        auto get_str = [&](const char* key) -> std::string {
          auto it = map->find(flutter::EncodableValue(key));
          if (it != map->end()) {
            if (const auto* s = std::get_if<std::string>(&it->second)) return *s;
          }
          return "";
        };
        zip_path = get_str("zipPath");
        target_dir = get_str("targetDir");
        exe_name = get_str("exeName");
      }
      bool ok = LaunchWindowsUpdater(zip_path, target_dir, exe_name);
      result->Success(flutter::EncodableValue(ok));
    } else if (method == "getAppDir") {
      wchar_t exe_path[MAX_PATH] = {0};
      GetModuleFileNameW(nullptr, exe_path, MAX_PATH);
      std::filesystem::path p(exe_path);
      result->Success(flutter::EncodableValue(p.parent_path().u8string()));
    } else if (method == "getExeName") {
      wchar_t exe_path[MAX_PATH] = {0};
      GetModuleFileNameW(nullptr, exe_path, MAX_PATH);
      std::filesystem::path p(exe_path);
      result->Success(flutter::EncodableValue(p.filename().u8string()));
    } else {
      result->NotImplemented();
    }
  }

  int64_t StartTexture() {
    StopTexture();
    core_.EnsureLoaded();
    if (!texture_registrar_) return -1;

    texture_ = std::make_unique<flutter::TextureVariant>(
        flutter::PixelBufferTexture(
            [this](size_t /*w*/, size_t /*h*/) -> const FlutterDesktopPixelBuffer* {
              std::shared_ptr<FrameBuffer> snap;
              {
                std::lock_guard<std::mutex> lock(frame_mutex_);
                snap = front_frame_;
              }
              if (!snap || snap->width == 0 || snap->height == 0 ||
                  snap->rgba.empty()) {
                return nullptr;
              }
              // Keep shared_ptr alive until Flutter raster thread calls release_callback
              auto* holder = new std::shared_ptr<FrameBuffer>(snap);
              auto* desc = new FlutterDesktopPixelBuffer();
              desc->buffer = (*holder)->rgba.data();
              desc->width = (*holder)->width;
              desc->height = (*holder)->height;
              desc->release_context = holder;
              desc->release_callback = [](void* ctx) {
                delete static_cast<std::shared_ptr<FrameBuffer>*>(ctx);
              };
              // Note: PixelBufferTexture expects a stable pointer until release_callback.
              // Store last_desc_ cleanup inside holder? Even simpler: allocate holder+desc in one struct.
              struct HeldBuffer {
                std::shared_ptr<FrameBuffer> frame;
                FlutterDesktopPixelBuffer desc;
              };
              delete holder;
              delete desc;
              auto* held = new HeldBuffer();
              held->frame = snap;
              held->desc.buffer = held->frame->rgba.data();
              held->desc.width = held->frame->width;
              held->desc.height = held->frame->height;
              held->desc.release_context = held;
              held->desc.release_callback = [](void* ctx) {
                delete static_cast<HeldBuffer*>(ctx);
              };
              return &held->desc;
            }));

    texture_id_ = texture_registrar_->RegisterTexture(texture_.get());
    polling_stop_.store(false);
    last_seq_ = 0;
    poll_thread_ = std::thread([this]() { PollLoop(); });
    return texture_id_;
  }

  void StopTexture() {
    polling_stop_.store(true);
    if (poll_thread_.joinable()) {
      poll_thread_.join();
    }
    if (texture_id_ >= 0 && texture_registrar_) {
      texture_registrar_->UnregisterTexture(texture_id_);
      texture_id_ = -1;
    }
    texture_.reset();
    std::lock_guard<std::mutex> lock(frame_mutex_);
    front_frame_.reset();
  }

  void PollLoop() {
    auto back = std::make_shared<FrameBuffer>();
    while (!polling_stop_.load()) {
      if (core_.poll_frame_rgba == nullptr) {
        core_.EnsureLoaded();
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
        continue;
      }

      uint64_t seq = 0;
      uint32_t w = 0, h = 0, cw = 0, ch = 0;
      int32_t rc = core_.poll_frame_rgba(
          last_seq_, back->rgba.empty() ? nullptr : back->rgba.data(),
          static_cast<uint32_t>(back->rgba.size()), &seq, &w, &h, &cw, &ch);

      if (rc == -2 && w > 0 && h > 0) {
        size_t needed = static_cast<size_t>(w) * static_cast<size_t>(h) * 4;
        back = std::make_shared<FrameBuffer>();
        back->rgba.resize(needed);
        rc = core_.poll_frame_rgba(last_seq_, back->rgba.data(),
                                   static_cast<uint32_t>(needed), &seq, &w, &h,
                                   &cw, &ch);
      }

      if (rc == 1 && w > 0 && h > 0) {
        back->width = w;
        back->height = h;
        last_seq_ = seq;

        std::shared_ptr<FrameBuffer> next_front = back;
        {
          std::lock_guard<std::mutex> lock(frame_mutex_);
          front_frame_ = next_front;
        }
        if (texture_registrar_ && texture_id_ >= 0) {
          texture_registrar_->MarkTextureFrameAvailable(texture_id_);
        }
        // Allocate a fresh back buffer only if the previous one is still held by rasterizer
        if (back.use_count() > 1) {
          back = std::make_shared<FrameBuffer>();
          back->rgba.resize(static_cast<size_t>(w) * static_cast<size_t>(h) * 4);
        } else {
          // Safe to wait slightly for next frame without busy-looping
          std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
      } else {
        std::this_thread::sleep_for(std::chrono::milliseconds(2));
      }
    }
  }

  void SetMouseCaptureEnabled(bool enabled) {
    bool prev = mouse_capture_enabled_.exchange(enabled);
    if (prev == enabled) {
      if (enabled) ApplyClipCursor();
      return;
    }
    if (enabled) {
      RegisterRawMouse(true);
      ApplyClipCursor();
      SetCursor(nullptr);
    } else {
      ClipCursor(nullptr);
      RegisterRawMouse(false);
    }
  }

  void SetKeyboardHookEnabled(bool enabled) {
    kb_hook_enabled_.store(enabled);
    if (enabled && g_kb_hook == nullptr) {
      g_kb_hook = SetWindowsHookExW(WH_KEYBOARD_LL,
                                    &RemoteTexturePlugin::LowLevelKeyboardProc,
                                    GetModuleHandleW(nullptr), 0);
    } else if (!enabled && g_kb_hook != nullptr) {
      UnhookWindowsHookEx(g_kb_hook);
      g_kb_hook = nullptr;
    }
  }

  void OnFocusLostSafety() {
    SetMouseCaptureEnabled(false);
    SetKeyboardHookEnabled(false);
    if (core_.release_all_keys != nullptr) {
      core_.release_all_keys();
    }
    NotifyFocusLost();
  }

  void ApplyClipCursor() {
    if (!mouse_capture_enabled_.load() || GetForegroundWindow() != hwnd_) return;
    RECT rc = {};
    if (GetClientRect(hwnd_, &rc)) {
      POINT tl = {rc.left, rc.top};
      POINT br = {rc.right, rc.bottom};
      ClientToScreen(hwnd_, &tl);
      ClientToScreen(hwnd_, &br);
      RECT clip = {tl.x, tl.y, br.x, br.y};
      ClipCursor(&clip);
      SetCursorPos((tl.x + br.x) / 2, (tl.y + br.y) / 2);
    }
  }

  void RegisterRawMouse(bool enable) {
    if (enable == raw_input_registered_) return;
    RAWINPUTDEVICE rid = {};
    rid.usUsagePage = 0x01;
    rid.usUsage = 0x02;
    rid.dwFlags = enable ? RIDEV_INPUTSINK : RIDEV_REMOVE;
    rid.hwndTarget = enable ? hwnd_ : nullptr;
    if (RegisterRawInputDevices(&rid, 1, sizeof(RAWINPUTDEVICE))) {
      raw_input_registered_ = enable;
    }
  }

  void ProcessRawMouse(HRAWINPUT hraw) {
    UINT size = 0;
    GetRawInputData(hraw, RID_INPUT, nullptr, &size, sizeof(RAWINPUTHEADER));
    if (size == 0 || size > 1024) return;
    std::vector<uint8_t> buf(size);
    if (GetRawInputData(hraw, RID_INPUT, buf.data(), &size,
                        sizeof(RAWINPUTHEADER)) != size) {
      return;
    }
    auto* raw = reinterpret_cast<RAWINPUT*>(buf.data());
    if (raw->header.dwType != RIM_TYPEMOUSE) return;
    const RAWMOUSE& m = raw->data.mouse;
    if ((m.usFlags & MOUSE_MOVE_ABSOLUTE) == 0 &&
        (m.lLastX != 0 || m.lLastY != 0) && core_.send_mouse_rel != nullptr) {
      core_.send_mouse_rel(m.lLastX, m.lLastY);
    }
    USHORT bf = m.usButtonFlags;
    if (core_.send_mouse_btn != nullptr) {
      if (bf & RI_MOUSE_LEFT_BUTTON_DOWN) core_.send_mouse_btn(0, 1);
      if (bf & RI_MOUSE_LEFT_BUTTON_UP) core_.send_mouse_btn(0, 0);
      if (bf & RI_MOUSE_RIGHT_BUTTON_DOWN) core_.send_mouse_btn(1, 1);
      if (bf & RI_MOUSE_RIGHT_BUTTON_UP) core_.send_mouse_btn(1, 0);
      if (bf & RI_MOUSE_MIDDLE_BUTTON_DOWN) core_.send_mouse_btn(2, 1);
      if (bf & RI_MOUSE_MIDDLE_BUTTON_UP) core_.send_mouse_btn(2, 0);
    }
    if (core_.send_mouse_wheel != nullptr) {
      if (bf & RI_MOUSE_WHEEL) {
        short delta = static_cast<short>(m.usButtonData);
        core_.send_mouse_wheel(0.0f, static_cast<float>(delta) / 120.0f);
      }
      if (bf & RI_MOUSE_HWHEEL) {
        short delta = static_cast<short>(m.usButtonData);
        core_.send_mouse_wheel(static_cast<float>(delta) / 120.0f, 0.0f);
      }
    }
  }

  void SetFullscreen(bool fullscreen) {
    if (hwnd_ == nullptr || is_fullscreen_ == fullscreen) return;
    DWORD style = static_cast<DWORD>(GetWindowLongPtrW(hwnd_, GWL_STYLE));
    if (fullscreen) {
      MONITORINFO mi = {sizeof(mi)};
      if (GetWindowPlacement(hwnd_, &prev_placement_) &&
          GetMonitorInfoW(MonitorFromWindow(hwnd_, MONITOR_DEFAULTTOPRIMARY),
                          &mi)) {
        SetWindowLongPtrW(hwnd_, GWL_STYLE, style & ~WS_OVERLAPPEDWINDOW);
        SetWindowPos(hwnd_, HWND_TOP, mi.rcMonitor.left, mi.rcMonitor.top,
                     mi.rcMonitor.right - mi.rcMonitor.left,
                     mi.rcMonitor.bottom - mi.rcMonitor.top,
                     SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
        is_fullscreen_ = true;
      }
    } else {
      SetWindowLongPtrW(hwnd_, GWL_STYLE, style | WS_OVERLAPPEDWINDOW);
      SetWindowPlacement(hwnd_, &prev_placement_);
      SetWindowPos(hwnd_, nullptr, 0, 0, 0, 0,
                   SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER |
                       SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
      is_fullscreen_ = false;
    }
  }

  bool LaunchWindowsUpdater(const std::string& zip_path,
                            const std::string& target_dir,
                            const std::string& exe_name) {
    if (zip_path.empty() || target_dir.empty() || exe_name.empty()) {
      return false;
    }
    DWORD pid = GetCurrentProcessId();
    wchar_t temp_dir[MAX_PATH] = {0};
    GetTempPathW(MAX_PATH, temp_dir);
    std::filesystem::path script_path =
        std::filesystem::path(temp_dir) / L"rw_apply_update.ps1";

    std::ofstream ofs(script_path, std::ios::trunc);
    if (!ofs.is_open()) return false;
    ofs << "$ErrorActionPreference = 'Stop'\n"
        << "$pidToWait = " << pid << "\n"
        << "$zipPath = '" << EscapePs(zip_path) << "'\n"
        << "$targetDir = '" << EscapePs(target_dir) << "'\n"
        << "$exeName = '" << EscapePs(exe_name) << "'\n"
        << "$bakDir = Join-Path $env:TEMP ('rw_bak_' + $pidToWait)\n"
        << "$stageDir = Join-Path $env:TEMP ('rw_stage_' + $pidToWait)\n"
        << "for ($i = 0; $i -lt 60; $i++) {\n"
        << "  if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) { break }\n"
        << "  Start-Sleep -Milliseconds 250\n"
        << "}\n"
        << "try {\n"
        << "  if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }\n"
        << "  Expand-Archive -Path $zipPath -DestinationPath $stageDir -Force\n"
        << "  if (Test-Path $bakDir) { Remove-Item $bakDir -Recurse -Force }\n"
        << "  New-Item -ItemType Directory -Force -Path $bakDir | Out-Null\n"
        << "  Copy-Item (Join-Path $targetDir '*') $bakDir -Recurse -Force\n"
        << "  Copy-Item (Join-Path $stageDir '*') $targetDir -Recurse -Force\n"
        << "} catch {\n"
        << "  if (Test-Path $bakDir) { Copy-Item (Join-Path $bakDir '*') $targetDir -Recurse -Force }\n"
        << "} finally {\n"
        << "  $exe = Join-Path $targetDir $exeName\n"
        << "  if (Test-Path $exe) { Start-Process -FilePath $exe }\n"
        << "  if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force -ErrorAction SilentlyContinue }\n"
        << "}\n";
    ofs.close();

    if (core_.shutdown != nullptr) {
      core_.shutdown();
    }

    std::wstring params = L"-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"" +
                          script_path.wstring() + L"\"";
    HINSTANCE res = ShellExecuteW(nullptr, L"open", L"powershell.exe",
                                  params.c_str(), nullptr, SW_HIDE);
    return reinterpret_cast<intptr_t>(res) > 32;
  }

  static std::string EscapePs(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (char c : s) {
      if (c == '\'') out += "''";
      else out += c;
    }
    return out;
  }

  flutter::PluginRegistrarWindows* registrar_;
  flutter::TextureRegistrar* texture_registrar_;
  HWND hwnd_;
  CoreFns core_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  std::unique_ptr<flutter::TextureVariant> texture_;
  int64_t texture_id_ = -1;
  bool subclass_attached_ = false;
  bool raw_input_registered_ = false;
  bool is_fullscreen_ = false;
  WINDOWPLACEMENT prev_placement_ = {sizeof(WINDOWPLACEMENT)};

  std::atomic<bool> mouse_capture_enabled_{false};
  std::atomic<bool> kb_hook_enabled_{false};
  std::atomic<bool> control_active_{true};
  std::atomic<bool> polling_stop_{false};
  uint64_t last_seq_ = 0;
  std::thread poll_thread_;
  std::mutex frame_mutex_;
  std::shared_ptr<FrameBuffer> front_frame_;
};

std::unique_ptr<RemoteTexturePlugin> g_owned_plugin;

}  // namespace

void RegisterRemoteTexturePlugin(flutter::FlutterEngine* engine,
                                 HWND top_level_hwnd) {
  auto ref = engine->GetRegistrarForPlugin("RemoteTexturePlugin");
  auto* registrar =
      flutter::PluginRegistrarManager::GetInstance()
          ->GetRegistrar<flutter::PluginRegistrarWindows>(ref);
  if (registrar == nullptr) return;
  g_owned_plugin = std::make_unique<RemoteTexturePlugin>(registrar, top_level_hwnd);
  g_instance = g_owned_plugin.get();
}

void UnregisterRemoteTexturePlugin() {
  g_instance = nullptr;
  g_owned_plugin.reset();
}
