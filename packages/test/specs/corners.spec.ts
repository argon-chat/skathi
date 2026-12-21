// `appWindow.corner` as a radius: the window is cut to it, and the cut belongs to the frame.

import { afterAll, describe, expect, test } from "bun:test";
import { dlopen, FFIType, ptr } from "bun:ffi";
import { release } from "node:os";
import { launch, readPng } from "../src/index";
import { printWindow, requires } from "./_capabilities";

/** Windows 10 keeps its square corners. */
if (process.platform === "win32" && Number(release().split(".")[2]) >= 22000) {
  const user32 = dlopen("user32.dll", {
    SendMessageW: { args: [FFIType.u64, FFIType.u32, FFIType.u64, FFIType.i64], returns: FFIType.i64 },
    ClientToScreen: { args: [FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
    GetClientRect: { args: [FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
  });
  const WM_NCHITTEST = 0x0084;
  const WM_NCRBUTTONDOWN = 0x00a4;
  const HT = { client: 1, topLeft: 13, topRight: 14, bottomLeft: 16, bottomRight: 17 };

  const app = await launch({ app: "packages/test/fixtures/corners/src/main.ts", label: "corners" });
  afterAll(async () => {
    user32.close();
    await app.close();
  });

  const T = 30_000;
  const hwnd = await app.hwnd();
  const scale = Number(await app.eval("devicePixelRatio"));
  const set = async (code: string) => {
    await app.eval(`{ const w = __SK_WINDOW__.appWindow; ${code}; } "ok"`);
    await Bun.sleep(500);
  };
  const corner = () => app.eval("JSON.stringify(__SK_WINDOW__.appWindow.corner)");

  /** Sends a mouse message 3 device px in from each corner, clockwise from the top left. */
  const atCorners = (message: number, code = 0) => {
    const size = new Int32Array(4);
    const at = new Int32Array(2);
    user32.symbols.GetClientRect(hwnd, ptr(size));
    user32.symbols.ClientToScreen(hwnd, ptr(at));
    const [right, bottom] = [size[2]! - 4, size[3]! - 4];
    return [
      [3, 3],
      [right, 3],
      [right, bottom],
      [3, bottom],
    ].map(([x, y]) => {
      const point = ((BigInt(at[1]! + y!) & 0xffffn) << 16n) | (BigInt(at[0]! + x!) & 0xffffn);
      return Number(user32.symbols.SendMessageW(hwnd, message, BigInt(code), point));
    });
  };
  const hits = () => atCorners(WM_NCHITTEST);
  const CUT = [HT.topLeft, HT.topRight, HT.bottomRight, HT.bottomLeft];

  const composed = requires(await printWindow());
  describe("appWindow.corner", () => {
    test(
      "a radius reads back and hands the cut to the frame; a name gives it back",
      async () => {
        expect(await corner()).toBe('"system"');
        const stock = hits();
        expect(stock[2]).toBe(HT.client);
        await set("w.corner = 26");
        expect(await corner()).toBe("26");
        expect(hits()).toEqual(CUT);
        await set('w.corner = "none"');
        expect(await corner()).toBe('"none"');
        expect(hits()).toEqual(stock);
      },
      T,
    );

    test(
      "a value it does not know changes nothing",
      async () => {
        await set("w.corner = 26");
        await set("w.corner = -4");
        await set('w.corner = "26px"');
        expect(await corner()).toBe("26");
        expect(hits()).toEqual(CUT);
      },
      T,
    );

    test(
      "a maximized window is square, and a restored one is cut again",
      async () => {
        await set("w.corner = 26");
        await set("w.maximize()");
        expect(hits()[2]).toBe(HT.client);
        await set("w.unmaximize()");
        expect(hits()).toEqual(CUT);
      },
      T,
    );

    test(
      "a system backdrop keeps the system's corner",
      async () => {
        await set('w.corner = 26; w.backdrop = "acrylic"');
        expect(hits()[2]).toBe(HT.client);
        await set('w.backdrop = "transparent"');
        expect(hits()).toEqual(CUT);
      },
      T,
    );

    test(
      "square is square, whatever the backdrop",
      async () => {
        await set('w.corner = 0; w.backdrop = "acrylic"');
        expect(await corner()).toBe("0");
        expect(hits()[2]).toBe(HT.client);
        await set('w.backdrop = "transparent"');
        expect(hits()[2]).toBe(HT.client);
      },
      T,
    );

    test(
      "a press in the cut is not on the page",
      async () => {
        await set("w.corner = 26");
        await app.eval(
          'globalThis.pressed = 0; document.getElementById("page").addEventListener("mousedown", () => { globalThis.pressed++; }); "ok"',
        );
        atCorners(WM_NCRBUTTONDOWN, HT.bottomRight);
        await Bun.sleep(200);
        expect(await app.eval("String(globalThis.pressed)")).toBe("0");
      },
      T,
    );

    composed(
      "the page is cut to the arc",
      async () => {
        await set('w.corner = 26; setPage("#00ff00")');
        const shot = await app.send("screenshot", { backend: "print_window" });
        const png = readPng(shot.path);
        const green = (css: number) => {
          const [r, g, b] = png.at(Math.round(css * scale + shot.clientX), Math.round(css * scale + shot.clientY));
          return g > 200 && r < 60 && b < 60;
        };
        // The arc crosses the diagonal at 26 * (1 - 1 / sqrt(2)) = 7.6 px.
        expect([5, 11].map(green)).toEqual([false, true]);
      },
      T,
    );
  });
}
