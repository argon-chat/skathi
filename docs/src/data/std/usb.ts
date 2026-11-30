import { importLine, section } from "./shared";

const PERMISSION =
  'A device opens only if a rule of [`"permissions.usb"`](/sk-config/#permissions) in sk.config.json names it: `{ "vendorId": "1209", "productId": "0001", "serialNumber": "SKPROBE01" }`, with the ids as four hex digits, as lsusb and Device Manager print them. `productId` and `serialNumber` may be left out, and `"interfaces": [3]` limits which interfaces the app may claim. A rule with no `productId` allows any device with that vendor id, whatever `interfaces` it gives, which `sk check` warns about (SK6011): ids such as `1209` (pid.codes), `16c0` (V-USB), `0483` (STM32) and `303a` (Espressif) are shared by many unrelated boards. `serialNumber` is compared exactly as the device reports it, except on Windows, which reports it in capitals and compares it without case. The rules are the same under `sk dev`. An app embedded in another program opens what that program allows with `Builder::allow_usb()`, and the `usb` feature of the `skathi` crate must be on.';
const PROTECTED =
  'Interfaces of some classes have a module or a permission of their own, and `claimInterface()` refuses them with `EFORBIDDEN` unless the rule names the class in `"protectedInterfaces"`, every class among the alternate settings of the interface: `"audio"`, `"cdc"` (classes `02` and `0A`), `"dfu"`, `"hid"`, `"mass-storage"`, `"printer"`, `"smart-card"`, `"video"` and `"wireless"`. Each reaches past something else: a disk read block by block past `"permissions.fs"`, a serial port past `"permissions.serial"`, a firmware that replaces itself. `sk check` warns about every class a rule opens (SK6012). Prefer [`skathi:serial`](/std/serial-open/) for a CDC port and [`skathi:hid`](/std/hid-open/) for a HID interface.';
const NEVER =
  'Some devices never open, whatever the rules say: hubs, and security keys (YubiKey, Nitrokey, SoloKey, Titan, OnlyKey, Feitian and the like), which are not listed either. A HID interface with a keyboard, a pointer, a touch screen or a security key among its collections is refused with `EFORBIDDEN` even with `"hid"` in `protectedInterfaces`, as it is in [`skathi:hid`](/std/hid-open/).';
const SHARED =
  "A device is open once in this app: a second `open()` of it rejects with `EBUSY` until the first is closed. An interface is this app's alone while it is claimed; one a driver of the system or another program holds rejects with `EBUSY`.";
const ERRORS =
  'A call rejects with an `Error` whose `code` says what happened and `osError` the system\'s own number: `"EFORBIDDEN"` (`NotAllowedError`: no rule names the device or the interface, the class is protected, or the request is one the device\'s setup keeps), `"ENOENT"` (`NotFoundError`: the device is gone, or no device fits the filter), `"EBUSY"` (`NoModificationAllowedError`: this app has it open, or a driver holds the interface), `"EACCES"` (the system does not let the user open it), `"EINVAL"` (`TypeError`: an interface that is not claimed, an endpoint it does not have, or 64 transfers already waiting on one), `"ENOTSUP"` (`NotSupportedError`), `"EMFILE"` (16 devices are open), `"ENODEV"` (`NetworkError`: the device was unplugged or reset), `"ETIMEDOUT"` (`TimeoutError`), `"ECANCELED"` (`AbortError`: the signal aborted the transfer, or the interface was released), `"EPIPE"` (the endpoint stalled) and `"EIO"` (`InvalidStateError`: a call after `close()`).';
const WINDOWS =
  "On Windows an interface can be claimed only while WinUSB is its driver; any other driver rejects with `ENOTSUP`, and `UsbInterfaceInfo.driver` says which one it has. A device of your own gets WinUSB without an installer when its firmware answers the Microsoft OS 2.0 descriptors with the compatible id `WINUSB`; TinyUSB, the ESP-IDF and Zephyr can do that. For a device whose firmware you cannot change, Zadig installs WinUSB for one interface. `reset()` rejects with `ENOTSUP`, as WinUSB has no reset of the whole device.";
const LINUX =
  'On Linux the device opens through its node in `/dev/bus/usb`, which most systems let only root write. A udev rule gives the user at the seat access: `SUBSYSTEM=="usb", ATTR{idVendor}=="1209", ATTR{idProduct}=="0001", TAG+="uaccess"` in `/etc/udev/rules.d/70-my-device.rules`, then `udevadm control --reload`, `udevadm trigger` and plug the device in again. `EACCES` names the rule the device needs. An interface a kernel driver holds rejects with `EBUSY` unless it is claimed with `{ detachKernelDriver: true }`; the driver gets it back on release or close. A mass-storage interface is refused with `EBUSY` either way while one of its disks is mounted, held by device-mapper, md or swap, or cannot be opened to check.';
const MACOS =
  "On macOS an interface a driver of the system holds cannot be taken, and `detachKernelDriver` does nothing: claim rejects with `EBUSY`. Interfaces with no driver, as a vendor interface has, are claimed as they are.";
const RELOAD =
  "A reload of the page closes every device the page opened, and an `open()` that finishes after it closes its device and rejects with `AbortError`. A device whose object is collected with no call waiting and no listener is closed then; `await using` closes one at the end of its block.";

export const usb = section("skathi:usb", [
  {
    slug: "usb-open",
    name: "usb.open()",
    kind: "function",
    since: "Unreleased",
    summary:
      "Opens a USB device sk.config.json allows, for control, bulk and interrupt transfers through the interfaces the app claims.",
    syntax: `${importLine("skathi:usb", "usb")}

usb.open(device: UsbDeviceInfo | UsbFilter): Promise<UsbDevice>

interface UsbFilter {
  vendorId?: number
  productId?: number
  serialNumber?: string
  classCode?: number      // the device's class or that of one of its interfaces
}`,
    params: [
      {
        name: "device",
        type: "UsbDeviceInfo | UsbFilter",
        description:
          "A [`UsbDeviceInfo`](/std/usb-device-info/) from `usb.list()` or a `connect` event, or a filter that picks exactly one of the devices the rules allow. A filter never allows more than the rules do.",
      },
    ],
    returns: "A [`UsbDevice`](/std/usb-device/) with no interface claimed yet.",
    notes: [
      PERMISSION,
      PROTECTED,
      NEVER,
      SHARED,
      "The device is looked up again once it is open, and one with other ids or another serial number than the listed one is refused with `EFORBIDDEN`.",
      "At most 16 devices are open at once; the next `open()` rejects with `EMFILE`.",
      LINUX,
      ERRORS,
      '`sk check` reports an import of `skathi:usb` in an app with no `"permissions.usb"` as the error SK6001, a rule without `productId` as the warning SK6011, a rule with `protectedInterfaces` as the warning SK6012, and a package in node_modules that imports it as the warning SK6005.',
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: no rule names the device, or what opened is not the device that was listed.',
      "`NotFoundError`: the device is gone, or no device fits the filter.",
      '`TypeError` with `code` `"EINVAL"`: the filter fits several devices; the message lists them. Add `serialNumber`.',
      '`NoModificationAllowedError` with `code` `"EBUSY"`: this app has the device open.',
      "`NotSupportedError`: the host was built without the `usb` feature. Hosts that `sk build` uses have the feature.",
    ],
    examples: [
      {
        title: "Open a device and claim its vendor interface",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "usb": [{ "vendorId": "1209", "productId": "0001" }] }',
        code: `import { usb } from "skathi:usb";

await using device = await usb.open({ vendorId: 0x1209, productId: 0x0001 });
await device.claimInterface(3);
await device.transferOut(1, Uint8Array.of(0x01, 0x80));
const answer = await device.transferIn(1, 64, { timeout: 1000 });`,
      },
    ],
    related: ["usb-device", "usb-list", "usb-events"],
    aliases: [
      "usb",
      "USB",
      "WebUSB",
      "libusb",
      "WinUSB",
      "UsbFilter",
      "vendor interface",
      "USB vendor id",
      "VID PID",
      "udev",
      "protectedInterfaces",
    ],
  },
  {
    slug: "usb-list",
    name: "usb.list()",
    kind: "function",
    since: "Unreleased",
    summary: "The USB devices there are that sk.config.json allows, with their interfaces and drivers.",
    syntax: `${importLine("skathi:usb", "usb")}

usb.list(filter?: UsbFilter): Promise<UsbDeviceInfo[]>`,
    returns:
      'A [`UsbDeviceInfo`](/std/usb-device-info/) for each device a rule of `"permissions.usb"` allows, and only those `filter` picks.',
    notes: [
      'Without `"permissions.usb"` the list is empty. Hubs and security keys are never listed.',
      "Listing opens no device, so a device the user may not open is listed all the same, and `open()` answers `EACCES`.",
      "The system is asked on a thread of its own; the page goes on meanwhile.",
    ],
    edgeCases: ["`NotSupportedError`: the host was built without the `usb` feature."],
    examples: [
      {
        title: "Find a device by an interface class",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "usb": [{ "vendorId": "1209", "productId": "0001" }] }',
        code: `import { usb } from "skathi:usb";

const [found] = await usb.list({ classCode: 0xff });
if (!found) throw new Error("plug the device in");
await using device = await usb.open(found);`,
      },
    ],
    related: ["usb-device-info", "usb-events", "usb-open"],
    aliases: ["list devices", "enumerate USB devices", "getDevices"],
  },
  {
    slug: "usb-events",
    name: "usb.onconnect",
    kind: "object",
    since: "Unreleased",
    summary: "`connect` and `disconnect` on the `usb` object, as a device sk.config.json allows comes and goes.",
    syntax: `${importLine("skathi:usb", "usb")}

usb.onconnect: ((event: UsbDeviceEvent) => void) | null
usb.ondisconnect: ((event: UsbDeviceEvent) => void) | null
usb.addEventListener(type: "connect" | "disconnect", listener: (event: UsbDeviceEvent) => void): void

interface UsbDeviceEvent extends Event {
  readonly device: UsbDeviceInfo
}`,
    notes: [
      "An event fires only for a device `usb.list()` would show. `event.device` is a [`UsbDeviceInfo`](/std/usb-device-info/), and `usb.open(event.device)` opens it. A `disconnect` carries what its `connect` did.",
      "The system is watched from the first listener or handler to the last. A reload of the page removes the page's listeners and handlers, and the watch stops with them.",
      "`disconnect` on the module is about the system's devices. An open [`UsbDevice`](/std/usb-device/) fires its own `disconnect` when it goes.",
    ],
    examples: [
      {
        title: "Reopen a device when it is plugged back in",
        lang: "ts",
        code: `import { usb, type UsbDevice, type UsbDeviceInfo } from "skathi:usb";

let device: UsbDevice | null = null;
let turn = Promise.resolve();

// One open at a time: a device reported meanwhile waits its turn, and is skipped if one is open by then.
function attach(info: UsbDeviceInfo) {
  turn = turn
    .then(async () => {
      if (device) return;
      const opened = await usb.open(info);
      await opened.claimInterface(3).catch(async (e: unknown) => {
        await opened.close();
        throw e;
      });
      opened.ondisconnect = () => (device = null);
      device = opened;
    })
    .catch((e) => console.error("could not open the device", e));
  return turn;
}

usb.onconnect = (e) => void attach(e.device);
const [present] = await usb.list();
if (present) await attach(present);`,
      },
    ],
    related: ["usb-list", "usb-device-info", "usb-device"],
    aliases: ["connect", "disconnect", "hotplug", "plugged in", "unplugged", "UsbDeviceEvent", "usb.ondisconnect"],
  },
  {
    slug: "usb-device-info",
    name: "UsbDeviceInfo",
    kind: "type",
    since: "Unreleased",
    summary:
      "A USB device as `usb.list()` and the `connect` and `disconnect` events give it: its ids, strings and the interfaces of its active configuration.",
    syntax: `interface UsbDeviceInfo {
  readonly id: string                    // the same while the device stays plugged in
  readonly vendorId: number              // 0x1209
  readonly productId: number             // 0x0001
  readonly deviceClass: number
  readonly deviceSubclass: number
  readonly deviceProtocol: number
  readonly deviceVersion: number         // bcdDevice: 0x0200 is 2.00
  readonly usbVersion: number            // bcdUSB: 0x0210 is USB 2.1
  readonly product?: string
  readonly manufacturer?: string
  readonly serialNumber?: string
  readonly interfaces: readonly UsbInterfaceInfo[]
}

interface UsbInterfaceInfo {
  readonly interfaceNumber: number
  readonly interfaceClass: number        // 0xff: vendor-specific
  readonly interfaceSubclass: number
  readonly interfaceProtocol: number
  readonly name?: string
  readonly driver?: string               // Windows and Linux: "WinUSB", "usbhid", "cdc_acm"…
}`,
    notes: [
      "The object itself may be given to `usb.open()`.",
      "The ids are numbers here; a rule of sk.config.json writes them as four hex digits. A field the device or the system does not report is left out.",
      "`driver` is the driver the system bound to the interface. On Windows only an interface with `WinUSB` can be claimed.",
    ],
    related: ["usb-list", "usb-events", "usb-open"],
    aliases: ["UsbInterfaceInfo", "vendorId", "productId", "serialNumber", "interface class", "driver"],
  },
  {
    slug: "usb-device",
    name: "UsbDevice",
    kind: "class",
    since: "Unreleased",
    summary:
      "An open USB device: claim an interface, then control, bulk and interrupt transfers with a timeout and an `AbortSignal`.",
    syntax: `${importLine("skathi:usb", "usb")}

readonly device.info: UsbDeviceInfo
readonly device.configuration: UsbConfiguration | null
readonly device.configurations: readonly UsbConfiguration[]
device.claimInterface(interfaceNumber: number, options?: { detachKernelDriver?: boolean }): Promise<void>
device.releaseInterface(interfaceNumber: number): Promise<void>
device.selectAlternateInterface(interfaceNumber: number, alternateSetting: number): Promise<void>
device.controlTransferIn(setup: UsbControlSetup, length: number, options?: UsbTransferOptions): Promise<Uint8Array>
device.controlTransferOut(setup: UsbControlSetup, data?: BufferSource | NativeBuffer, options?: UsbTransferOptions): Promise<void>
device.transferIn(endpointNumber: number, length: number, options?: UsbTransferOptions): Promise<Uint8Array>
device.transferOut(endpointNumber: number, data: BufferSource | NativeBuffer, options?: UsbTransferOptions): Promise<void>
device.clearHalt(direction: "in" | "out", endpointNumber: number): Promise<void>
device.reset(): Promise<void>
device.ondisconnect: ((event: Event) => void) | null
device.close(): Promise<void>
device[Symbol.asyncDispose](): Promise<void>

interface UsbControlSetup {
  requestType: "standard" | "class" | "vendor"
  recipient: "device" | "interface" | "endpoint" | "other"
  request: number
  value: number
  index: number
}

interface UsbTransferOptions {
  timeout?: number | TimeSpan
  signal?: AbortSignal
}

interface UsbConfiguration {
  readonly configurationValue: number
  readonly interfaces: readonly {
    readonly interfaceNumber: number
    readonly alternates: readonly {
      readonly alternateSetting: number
      readonly interfaceClass: number
      readonly interfaceSubclass: number
      readonly interfaceProtocol: number
      readonly endpoints: readonly {
        readonly endpointNumber: number          // 1 to 15
        readonly direction: "in" | "out"
        readonly type: "bulk" | "interrupt" | "isochronous"
        readonly packetSize: number
      }[]
    }[]
  }[]
}`,
    notes: [
      "[`usb.open()`](/std/usb-open/) makes it; there is nothing to construct.",
      "Transfers go only through interfaces the app has claimed. A control transfer with recipient `interface` must name a claimed interface in the low byte of `index`, one with `endpoint` an endpoint of one; `device` and `other` go through the first claimed interface. SET_ADDRESS, SET_DESCRIPTOR, SET_CONFIGURATION, SET_INTERFACE and SET_FEATURE of the standard requests reject with `EFORBIDDEN` in either direction, as the device's setup is the system's: use `selectAlternateInterface()` for an alternate setting.",
      "`transferIn()` answers one arrival of data, at most `length` bytes: a short packet ends it. The transfer asks the device for `length` rounded up to the endpoint's packet size, and bytes past `length` go to the next `transferIn()` of the endpoint, so none are lost. So do the bytes that came before a timeout or an abort.",
      "`transferOut()` with empty data sends a zero-length packet, which ends a transfer whose length is a whole number of packets.",
      "On one endpoint transfers go one after another in the order they were made, up to 64 at a time, the one on the bus included; endpoints are independent of each other. `length` and `data` go up to 16 MiB.",
      "`timeout` rejects a transfer with `ETIMEDOUT` when it has not ended in time, counted from when it reaches the bus. A time over 30 days is no limit, and without `timeout` a transfer waits as long as the device does. `signal` rejects it with `ECANCELED` (an `AbortError`) when aborted; an aborted signal rejects before anything is sent. The system cannot take back a control transfer once it is on the bus, so an aborted one may still reach the device, and the next control transfer waits until it ends, up to 5 seconds.",
      "A stalled endpoint rejects with `EPIPE`; `clearHalt()` clears it after the transfers already waiting on it.",
      "`releaseInterface()` and `selectAlternateInterface()` reject the transfers waiting on the interface's endpoints with `ECANCELED`.",
      "An alternate setting of a HID interface whose report descriptor has a keyboard, a pointer, a touch screen or a security key, or cannot be read, rejects with `EFORBIDDEN` and releases the interface.",
      "`reset()` resets the device; the device is gone after it and fires `disconnect`: open it again.",
      "When the device is unplugged it closes itself: calls that wait reject with `ENODEV`, and the device fires `disconnect`. Every call after it rejects with `ENODEV`, and `close()` passes. A device that comes back is a new one: open it again from [`usb.onconnect`](/std/usb-events/).",
      "`close()` rejects the calls that wait with `EIO`, releases the claimed interfaces and settles once the device's thread has let it go. A second `close()` does nothing.",
      RELOAD,
    ],
    limitations: [
      WINDOWS,
      MACOS,
      "Isochronous endpoints are listed but take no transfers, and the configuration cannot be changed: the device stays in the one the system chose.",
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: an interface no rule allows, a protected class the rule does not name, a HID interface with a blocked collection, or a standard request that changes the device\'s setup.',
      '`TypeError` with `code` `"EINVAL"`: an interface that is not claimed, an endpoint it does not have, or 64 transfers already waiting on the endpoint.',
      '`NotSupportedError` with `code` `"ENOTSUP"`: on Windows, an interface not bound to WinUSB, or `reset()`.',
      '`NoModificationAllowedError` with `code` `"EBUSY"`: a driver or another program holds the interface.',
      '`TimeoutError` with `code` `"ETIMEDOUT"`: the transfer did not end within `timeout`.',
      '`AbortError` with `code` `"ECANCELED"`: the signal aborted the transfer, or the interface was released.',
      '`code` `"EPIPE"`: the endpoint stalled; call `clearHalt()`.',
      '`NetworkError` with `code` `"ENODEV"`: the device was unplugged or reset.',
      '`InvalidStateError` with `code` `"EIO"`: a call after `close()`.',
      "`RangeError`: an endpoint number outside 1 to 15, a `length` outside 1 to 16 MiB, or a negative `timeout`.",
    ],
    examples: [
      {
        title: "A vendor request, then a read with a deadline the user can cancel",
        lang: "ts",
        code: `await device.controlTransferOut({ requestType: "vendor", recipient: "interface", request: 0x01, value: 0, index: 3 });

const stop = new AbortController();
cancelButton.onclick = () => stop.abort();
const data = await device.transferIn(1, 512, { timeout: 5000, signal: stop.signal });`,
      },
      {
        title: "Recover from a stall",
        lang: "ts",
        code: `try {
  await device.transferIn(1, 64);
} catch (e) {
  if ((e as { code?: string }).code !== "EPIPE") throw e;
  await device.clearHalt("in", 1);
}`,
      },
    ],
    related: ["usb-open", "usb-events"],
    aliases: [
      "claimInterface",
      "releaseInterface",
      "selectAlternateInterface",
      "controlTransferIn",
      "controlTransferOut",
      "transferIn",
      "transferOut",
      "bulk transfer",
      "interrupt transfer",
      "control transfer",
      "clearHalt",
      "stall",
      "zero-length packet",
      "detachKernelDriver",
      "UsbControlSetup",
      "UsbConfiguration",
    ],
  },
]);
