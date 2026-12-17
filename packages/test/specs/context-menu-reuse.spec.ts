import { expect, test } from "bun:test";
import { dlopen, FFIType, ptr } from "bun:ffi";
import { launch, WINDOWS } from "../src/index";

test.if(WINDOWS)(
  "closed menu HWNDs stay hidden, reopen with new content, and expire when idle",
  async () => {
    const app = await launch({
      app: "packages/test/fixtures/context-menu/src/main.ts",
      label: "menu-reuse",
      env: { SK_TEST_SCRIPTED_POPUPS: "1" },
    });
    const user32 = dlopen("user32.dll", {
      GetWindow: { args: [FFIType.u64, FFIType.u32], returns: FFIType.u64 },
      GetWindowRect: { args: [FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
      SendMessageW: { args: [FFIType.u64, FFIType.u32, FFIType.u64, FFIType.i64], returns: FFIType.i64 },
      IsWindow: { args: [FFIType.u64], returns: FFIType.bool },
      IsWindowVisible: { args: [FFIType.u64], returns: FFIType.bool },
    });
    const dwm = dlopen("dwmapi.dll", {
      DwmGetWindowAttribute: { args: [FFIType.u64, FFIType.u32, FFIType.ptr, FFIType.u32], returns: FFIType.i32 },
    });
    const desktopHit = (hwnd: bigint) => {
      const rect = new Int32Array(4);
      expect(user32.symbols.GetWindowRect(hwnd, ptr(rect))).toBeTruthy();
      const x = (rect[0]! + rect[2]!) >> 1;
      const y = (rect[1]! + rect[3]!) >> 1;
      return Number(user32.symbols.SendMessageW(hwnd, 0x0084, 0n, BigInt((x & 0xffff) | (y << 16))));
    };
    const material = (hwnd: bigint) => {
      const value = new Uint32Array(1);
      const hr = dwm.symbols.DwmGetWindowAttribute(hwnd, 38, ptr(value), value.byteLength);
      return hr >= 0 ? value[0] : undefined;
    };
    const { GetWindow, IsWindow, IsWindowVisible } = user32.symbols;
    try {
      const owner = await app.hwnd();
      const visiblePopup = () => {
        for (let hwnd = BigInt(GetWindow(owner, 3)); hwnd; hwnd = BigInt(GetWindow(hwnd, 3))) {
          if (BigInt(GetWindow(hwnd, 4)) === owner && IsWindowVisible(hwnd)) return hwnd;
        }
        return 0n;
      };
      const until = async (check: () => boolean) => {
        const deadline = Date.now() + 5000;
        while (!check() && Date.now() < deadline) await Bun.sleep(20);
        expect(check()).toBe(true);
      };
      await app.eval('document.querySelector("button").click()');
      await until(() => !!visiblePopup());
      const menu = visiblePopup();
      expect(desktopHit(menu)).toBe(-1); // WM_NCHITTEST returns HTTRANSPARENT for scripted menus.
      const acrylic = material(menu);
      await app.eval("closeMenu()");
      await until(() => !IsWindowVisible(menu));
      expect(IsWindow(menu)).toBe(true);
      await app.eval('setMenuBackdrop("transparent")');
      await app.eval('document.querySelectorAll("button")[1].click()');
      await until(() => visiblePopup() === menu);
      expect(desktopHit(menu)).toBe(-1);
      // DWMWA_SYSTEMBACKDROP_TYPE is readable starting with Windows 11 build 22621.
      if (acrylic !== undefined) {
        expect(acrylic).toBe(3);
        await until(() => material(menu) === 1);
      }
      await app.press("Home");
      await app.press("Enter");
      expect(await app.eval('document.querySelector("output").textContent')).toBe("Opened Draft.txt");
      await until(() => !IsWindow(menu));
    } finally {
      dwm.close();
      user32.close();
      await app.close();
    }
  },
  120_000,
);
