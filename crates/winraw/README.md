# windows-sys (own)

Cascade's own raw Win32 declarations, a stand-in for `windows-sys` covering only what the workspace calls.
No dependencies. License: BSD 3-Clause.

## Mirrored API

Same module paths, type aliases, struct layouts and signatures as windows-sys 0.61:

- `core`: `BOOL`, `HRESULT`, `PCWSTR`, `PWSTR`, `PCSTR`, `PSTR`.
- `Win32::Foundation`: handles, `POINT`, `RECT`, `CloseHandle`, `GetLastError`, `LocalFree`, `SetHandleInformation`,
  `INVALID_HANDLE_VALUE`, `WAIT_TIMEOUT`, `HANDLE_FLAG_INHERIT`.
- `Win32::Graphics::{Gdi, Dwm}`: screen capture (DCs, bitmaps, `GetDIBits`), `DwmGetWindowAttribute`.
- `Win32::NetworkManagement::IpHelper::GetExtendedTcpTable`, `Win32::Networking::WinSock::AF_INET`.
- `Win32::Security` (+ `Authorization`, `Isolation`): restricted tokens, integrity labels, ACL grants, AppContainers.
- `Win32::Storage::{FileSystem, Xps}`: `CreateFileW`, `ReadFile`, access rights, `PrintWindow`.
- `Win32::System::{IO, JobObjects, Pipes, Power, SystemServices, Threading}`: job limits, pipes, process creation
  with attribute lists, `SetThreadExecutionState`.
- `Win32::UI::{Input::KeyboardAndMouse, WindowsAndMessaging}`: `SendInput`, window enumeration and messages.
- Every `Win32_*` feature the workspace names exists (all modules are always compiled).

Checked by compiling the workspace's Win32 code (`harness` security and computer tools, `net` owner lookup, power)
against it for `x86_64-pc-windows-gnu`.

## Known gaps

- Only the items above; everything else in windows-sys is missing.
- Import libraries are named per function group with `#[link]`, not through `windows-targets` raw-dylib.
