import ctypes
import json
import sys
import time
from ctypes import wintypes


def resize(pid, steps, paced):
    user = ctypes.WinDLL("user32", use_last_error=True)
    enum_proc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user.EnumWindows.argtypes = [enum_proc, wintypes.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user.IsWindowVisible.argtypes = [wintypes.HWND]
    user.GetClientRect.argtypes = user.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    user.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    user.SendMessageW.restype = ctypes.c_ssize_t
    user.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int,
                                  ctypes.c_int, ctypes.c_int, wintypes.UINT]
    user.SetProcessDPIAware()
    windows = []

    @enum_proc
    def collect(hwnd, _):
        owner = wintypes.DWORD()
        rect = wintypes.RECT()
        user.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user.IsWindowVisible(hwnd) and user.GetClientRect(hwnd, ctypes.byref(rect)):
            windows.append((rect.right * rect.bottom, hwnd))
        return True

    user.EnumWindows(collect, 0)
    if not windows:
        raise RuntimeError(f"No visible window for benchmark process {pid}")
    _, hwnd = max(windows)
    rect = wintypes.RECT()
    if not user.GetWindowRect(hwnd, ctypes.byref(rect)):
        raise ctypes.WinError(ctypes.get_last_error())
    width, height = rect.right - rect.left, rect.bottom - rect.top
    samples = []
    user.SendMessageW(hwnd, 0x0231, 0, 0)  # WM_ENTERSIZEMOVE
    try:
        for i in range(40 + steps):
            offset = 20 - abs(20 - i % 40)
            start = time.perf_counter()
            # SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
            if not user.SetWindowPos(hwnd, None, 0, 0, width + 4 * offset, height + offset, 0x16):
                raise ctypes.WinError(ctypes.get_last_error())
            duration = time.perf_counter() - start
            if i >= 40:
                samples.append(duration * 1000)
            if paced:
                time.sleep(max(0, 1 / 60 - duration))
    finally:
        user.SendMessageW(hwnd, 0x0232, 0, 0)  # WM_EXITSIZEMOVE
    return samples


if __name__ == "__main__":
    print(json.dumps(resize(int(sys.argv[1]), int(sys.argv[2]), "--burst" not in sys.argv[3:])))
