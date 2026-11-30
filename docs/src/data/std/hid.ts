import { importLine, section } from "./shared";

const PERMISSION =
  'A device opens only if a rule of [`"permissions.hid"`](/sk-config/#permissions) in sk.config.json names it: `{ "vendorId": "1209", "productId": "0001", "serialNumber": "SKPROBE01" }`, with the ids as four hex digits, as lsusb and Device Manager print them. `productId`, `serialNumber` and `interface` may be left out; `usagePage` and `usage` (four hex digits too) open only the top-level collections that have them, so `{ "vendorId": "046d", "usagePage": "ff00" }` opens a device\'s vendor collection and leaves the rest of it closed. `usage` goes with a `usagePage`, as a usage means something only on its page. A rule with no `productId` allows any device with that vendor id, whatever `interface` or `usagePage` it gives, which `sk check` warns about (SK6011): ids such as `1209` (pid.codes), `16c0` (V-USB), `0483` (STM32) and `303a` (Espressif) are shared by many unrelated boards. `serialNumber` is compared exactly as the device reports it, except on Windows, which reports it in capitals and compares it without case. The rules are the same under `sk dev`. An app embedded in another program opens what that program allows with `Builder::allow_hid()`, and the `hid` feature of the `skathi` crate must be on.';
const BLOCKED =
  "Some collections never open, whatever the rules say, as they carry what the user types or proves: FIDO security keys (usage page `F1D0`), pointers, mice, keyboards, keypads and system controls (Generic Desktop `0001`, usages `01`, `02`, `06`, `07`, `80` to `8F` and `A0` to `B7`), touch screens and touch pads (Digitizer `000D`, usages `04` and `05`), and any collection whose input reports carry keys of the Keyboard page (`0007`), as a barcode scanner that types does. A collection is blocked too when a collection inside it has one of these usages, as a pointer inside a vendor collection is still a pointer. They are left out of `collections`, and a device with nothing else is not listed. On macOS a whole USB interface opens at once, so an interface with any of them is not listed, and opening it is refused with `EFORBIDDEN`, its other collections too.";
const USB_ONLY =
  "Only USB devices are listed and open. A Bluetooth or I²C HID device is not, nor a virtual one a driver makes up.";
const IDENTITY =
  "The device is looked up by its id before it opens and again once it is open: bus, vendor and product ids, interface and collections must be the same, so a device plugged in where another was is refused with `EFORBIDDEN`.";
const SHARED =
  "A device is open once in this app: a second `open()` of it rejects with `EBUSY` until the first is closed, and an `open()` made while it is still closing waits up to two seconds for it. Other programs can open it at the same time, as the system shares HID devices; each gets its own copy of the input reports, but a feature report one of them sets, the others see.";
const ERRORS =
  'A call rejects with an `Error` whose `code` says what happened and `osError` the system\'s own number: `"EFORBIDDEN"` (`NotAllowedError`: no rule names the device, the collection is blocked, or what opened is not what was checked), `"ENOENT"` (`NotFoundError`: the device is gone, or no device fits the filter), `"EBUSY"` (`NoModificationAllowedError`: this app has it open), `"EACCES"` (the system does not let the user open it), `"EINVAL"` (`TypeError`: a report the device does not have, or data too long for it), `"ENOTSUP"` (`NotSupportedError`), `"EMFILE"` (16 devices are open), `"ENODEV"` (`NetworkError`: the device was unplugged), `"ETIMEDOUT"` (`TimeoutError`: the device did not answer in time) and `"EIO"` (`InvalidStateError`: a call after `close()`).';
const LINUX =
  'On Linux a device opens through its `/dev/hidraw*` node, which most systems let only root open. A udev rule gives the user at the seat access to one interface: `SUBSYSTEM=="hidraw", SUBSYSTEMS=="usb", ATTRS{modalias}=="usb:v1209p0001*", ATTRS{bInterfaceNumber}=="02", TAG+="uaccess"` (the ids in capitals, as the kernel writes them) in `/etc/udev/rules.d/70-my-device.rules`, then `udevadm control --reload` and plug the device in again. Name the interface: a device that is also a keyboard has a node for that interface too, and a rule by the ids alone opens it to every program the user runs, keystrokes and passwords included. `EACCES` names the rule the device needs.';
const WINDOWS =
  "On Windows each top-level collection of an interface is a device of its own; they are put back together here, so one `HidDevice` is one interface. The system keeps keyboards and mice for itself and opens them to no program. It does not keep the report descriptor: `getReportDescriptor()` rejects with `ENOTSUP`.";
const RELOAD =
  "A reload of the page closes every device the page opened, and an `open()` that finishes after it closes its device and rejects with `AbortError`. A device whose object is collected with no call waiting and no listener is closed then; `await using` closes one at the end of its block.";

export const hid = section("skathi:hid", [
  {
    slug: "hid-open",
    name: "hid.open()",
    kind: "function",
    since: "Unreleased",
    summary:
      "Opens a USB HID interface sk.config.json allows, with the collections its rules name: reports in and out, and feature reports.",
    syntax: `${importLine("skathi:hid", "hid")}

hid.open(device: HidDeviceInfo | HidFilter): Promise<HidDevice>

interface HidFilter {
  vendorId?: number
  productId?: number
  serialNumber?: string
  interface?: number
  usagePage?: number      // a device with a collection of this usage page
  usage?: number
}`,
    params: [
      {
        name: "device",
        type: "HidDeviceInfo | HidFilter",
        description:
          "A [`HidDeviceInfo`](/std/hid-device-info/) from `hid.list()` or a `connect` event, or a filter that picks exactly one of the devices the rules allow. A filter never allows more than the rules do.",
      },
    ],
    returns: "A [`HidDevice`](/std/hid-device/) with the collections the rules open.",
    notes: [
      PERMISSION,
      BLOCKED,
      USB_ONLY,
      IDENTITY,
      SHARED,
      "Input reports the system queued before the open are discarded, so the first `inputreport` is one the device sent after it.",
      "At most 16 devices are open at once; the next `open()` rejects with `EMFILE`.",
      LINUX,
      ERRORS,
      '`sk check` reports an import of `skathi:hid` in an app with no `"permissions.hid"` as the error SK6001, a rule without `productId` as the warning SK6011, and a package in node_modules that imports it as the warning SK6005.',
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: no rule names the device, every collection it has is blocked or left out by `usagePage`, or what opened is not the device that was listed.',
      "`NotFoundError`: the device is gone, or no device fits the filter.",
      '`TypeError` with `code` `"EINVAL"`: the filter fits several devices; the message lists them. Add `serialNumber` or `interface`.',
      "`TypeError`: the filter has `usage` without `usagePage`.",
      '`NoModificationAllowedError` with `code` `"EBUSY"`: this app has the device open.',
      "`NotSupportedError`: the host was built without the `hid` feature. Hosts that `sk build` uses have the feature.",
    ],
    examples: [
      {
        title: "Open a device by its ids",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "hid": [{ "vendorId": "1209", "productId": "0001" }] }',
        code: `import { hid } from "skathi:hid";

await using device = await hid.open({ vendorId: 0x1209, productId: 0x0001 });
device.oninputreport = (e) => console.log(e.reportId, e.data);
await device.sendReport(1, Uint8Array.of(0x01, 0x80));`,
      },
    ],
    related: ["hid-device", "hid-list", "hid-events"],
    aliases: [
      "hid",
      "HID",
      "USB HID",
      "WebHID",
      "hidraw",
      "HidFilter",
      "usage page",
      "vendor defined",
      "USB vendor id",
      "VID PID",
      "udev",
    ],
  },
  {
    slug: "hid-list",
    name: "hid.list()",
    kind: "function",
    since: "Unreleased",
    summary: "The USB HID interfaces there are that sk.config.json allows, with their collections and reports.",
    syntax: `${importLine("skathi:hid", "hid")}

hid.list(filter?: HidFilter): Promise<HidDeviceInfo[]>`,
    returns:
      'A [`HidDeviceInfo`](/std/hid-device-info/) for each USB HID interface a rule of `"permissions.hid"` allows, with the collections the rules open, and only those `filter` picks.',
    notes: [
      'Without `"permissions.hid"` the list is empty. A device all of whose collections are blocked is not listed.',
      "Listing opens no device, so a device the user may not open is listed all the same, and `open()` answers `EACCES`.",
      "The system is asked on a thread of its own; the page goes on meanwhile.",
    ],
    edgeCases: ["`NotSupportedError`: the host was built without the `hid` feature."],
    examples: [
      {
        title: "Find the vendor collection of a device",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "hid": [{ "vendorId": "046d", "usagePage": "ff00" }] }',
        code: `import { hid } from "skathi:hid";

const [found] = await hid.list({ usagePage: 0xff00 });
if (!found) throw new Error("plug the device in");
await using device = await hid.open(found);`,
      },
    ],
    related: ["hid-device-info", "hid-events", "hid-open"],
    aliases: ["list devices", "enumerate HID devices", "getDevices"],
  },
  {
    slug: "hid-events",
    name: "hid.onconnect",
    kind: "object",
    since: "Unreleased",
    summary: "`connect` and `disconnect` on the `hid` object, as a device sk.config.json allows comes and goes.",
    syntax: `${importLine("skathi:hid", "hid")}

hid.onconnect: ((event: HidDeviceEvent) => void) | null
hid.ondisconnect: ((event: HidDeviceEvent) => void) | null
hid.addEventListener(type: "connect" | "disconnect", listener: (event: HidDeviceEvent) => void): void

interface HidDeviceEvent extends Event {
  readonly device: HidDeviceInfo
}`,
    notes: [
      "An event fires only for a device `hid.list()` would show. `event.device` is a [`HidDeviceInfo`](/std/hid-device-info/), and `hid.open(event.device)` opens it. A `disconnect` carries what its `connect` did.",
      "The system is watched from the first listener or handler to the last. A reload of the page removes the page's listeners and handlers, and the watch stops with them.",
      "On Linux the watch hears udev, so when `connect` fires the node's permissions are set; where uevents do not arrive, as in a Flatpak or a container, it watches `/dev`. On macOS it takes IOKit's notices, on Windows those of HID interfaces.",
      "`disconnect` on the module is about the system's devices. An open [`HidDevice`](/std/hid-device/) fires its own `disconnect` when it goes.",
    ],
    examples: [
      {
        title: "Reopen a device when it is plugged back in",
        lang: "ts",
        code: `import { hid, type HidDevice, type HidDeviceInfo } from "skathi:hid";

let device: HidDevice | null = null;

async function attach(info: HidDeviceInfo) {
  device = await hid.open(info);
  device.ondisconnect = () => (device = null);
}

hid.onconnect = (e) => attach(e.device);
const [present] = await hid.list();
if (present) await attach(present);`,
      },
    ],
    related: ["hid-list", "hid-device-info", "hid-device"],
    aliases: ["connect", "disconnect", "hotplug", "plugged in", "unplugged", "HidDeviceEvent", "hid.ondisconnect"],
  },
  {
    slug: "hid-device-info",
    name: "HidDeviceInfo",
    kind: "type",
    since: "Unreleased",
    summary:
      "A USB HID interface as `hid.list()` and the `connect` and `disconnect` events give it: its USB ids and the collections the rules open.",
    syntax: `interface HidDeviceInfo {
  readonly id: string                    // the same while the device stays plugged in
  readonly vendorId: number              // 0x1209
  readonly productId: number             // 0x0001
  readonly product?: string
  readonly manufacturer?: string
  readonly serialNumber?: string
  readonly interface?: number            // the USB interface number
  readonly collections: readonly HidCollection[]
}

interface HidCollection {
  readonly usagePage: number             // 0xff00
  readonly usage: number
  readonly inputReports: readonly number[]   // report ids; [0] when the device does not number them
  readonly outputReports: readonly number[]
  readonly featureReports: readonly number[]
}`,
    notes: [
      "The object itself may be given to `hid.open()`.",
      "`collections` are the top-level collections of the interface's report descriptor that the rules open, less the blocked ones. A device that numbers its reports lists their ids; one that does not lists `0`.",
      "The ids are numbers here; a rule of sk.config.json writes them as four hex digits. A field the device does not report is left out.",
    ],
    related: ["hid-list", "hid-events", "hid-open"],
    aliases: ["HidCollection", "vendorId", "productId", "serialNumber", "usagePage", "report id"],
  },
  {
    slug: "hid-device",
    name: "HidDevice",
    kind: "class",
    since: "Unreleased",
    summary: "An open HID interface: input reports as events, output and feature reports with timeouts.",
    syntax: `${importLine("skathi:hid", "hid")}

readonly device.info: HidDeviceInfo
device.oninputreport: ((event: HidInputReportEvent) => void) | null
device.sendReport(reportId: number, data: BufferSource | NativeBuffer, options?: { timeout?: number | TimeSpan }): Promise<void>
device.sendFeatureReport(reportId: number, data: BufferSource | NativeBuffer, options?: { timeout?: number | TimeSpan }): Promise<void>
device.receiveFeatureReport(reportId: number, options?: { timeout?: number | TimeSpan; length?: number }): Promise<Uint8Array>
device.getReportDescriptor(): Promise<Uint8Array>
device.ondisconnect: ((event: Event) => void) | null
device.close(): Promise<void>
device[Symbol.asyncDispose](): Promise<void>

interface HidInputReportEvent extends Event {
  readonly reportId: number    // 0 when the device does not number its reports
  readonly data: Uint8Array    // without the id
  readonly dropped: number     // reports lost just before this one
}`,
    notes: [
      "[`hid.open()`](/std/hid-open/) makes it; there is nothing to construct.",
      "The report id is never part of `data`: it is `reportId` in an event and the first argument of a call. A device that does not number its reports uses id 0.",
      "Input reports come as `inputreport` events while there is a listener or `oninputreport`; a report that comes with none is lost. Up to 256 reports wait for the page; past that the oldest are dropped, and the next event counts them in `dropped`. A report of a collection the rules did not open is dropped too.",
      "`sendReport()` and `sendFeatureReport()` pad `data` with zeros to the length the descriptor declares for the report. They reject with `EINVAL` for a report the device does not have, id 0 on a device that numbers its reports, or `data` longer than the report.",
      "`receiveFeatureReport()` answers the report's data without the id, as long as the descriptor declares it. `length` (1 to 4096) asks for that many bytes instead, for a device whose descriptor is wrong about it.",
      "Calls go out one after another. `timeout` rejects a call with `ETIMEDOUT` when the device has not answered in time; the report may or may not have gone. A time over 30 days is no limit, and without `timeout` a call waits as long as the device does.",
      "`getReportDescriptor()` answers the descriptor as the device gave it, for a parser of the app's own. Windows does not keep it: there it rejects with `ENOTSUP`.",
      "When the device is unplugged it closes itself: calls that wait reject with `ENODEV`, and the device fires `disconnect`. Every call after it rejects with `ENODEV`, and `close()` passes. A device that comes back is a new one: open it again from [`hid.onconnect`](/std/hid-events/).",
      "`close()` rejects the calls that wait with `EIO` and settles once the device's thread has let it go. A second `close()` does nothing.",
      RELOAD,
    ],
    limitations: [
      WINDOWS,
      "On Windows a report is as long as the end of its last field: the system does not keep constant padding after it, so a report whose descriptor ends in padding comes that many bytes shorter than on Linux and macOS, and takes that many fewer. On a system that keeps its parsed descriptors in a form this module does not know, every report of a kind is as long as the collection's longest one.",
    ],
    edgeCases: [
      '`TypeError` with `code` `"EINVAL"`: a report the collections do not have, id 0 on a device that numbers its reports, or `data` longer than the report.',
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: a report of a collection the rules did not open.',
      '`TimeoutError` with `code` `"ETIMEDOUT"`: the device did not answer within `timeout`.',
      '`NetworkError` with `code` `"ENODEV"`: the device was unplugged.',
      '`InvalidStateError` with `code` `"EIO"`: a call after `close()`.',
      "`RangeError`: a report id over 255, a negative `timeout`, or a `length` outside 1 to 4096.",
    ],
    examples: [
      {
        title: "Ask and wait for the answer",
        lang: "ts",
        code: `import type { HidDevice, HidInputReportEvent } from "skathi:hid";

function next(device: HidDevice, id: number, ms: number): Promise<Uint8Array | null> {
  return new Promise((done) => {
    const on = (e: HidInputReportEvent) => {
      if (e.reportId !== id) return;
      device.removeEventListener("inputreport", on);
      clearTimeout(timer);
      done(e.data);
    };
    const timer = setTimeout(() => (device.removeEventListener("inputreport", on), done(null)), ms);
    device.addEventListener("inputreport", on);
  });
}

const answer = next(device, 1, 1000);
await device.sendReport(1, Uint8Array.of(0x10));
const data = await answer;`,
      },
      {
        title: "Read and write a setting",
        lang: "ts",
        code: `await device.sendFeatureReport(3, Uint8Array.of(0x01, 0x40));
const now = await device.receiveFeatureReport(3, { timeout: 500 });`,
      },
    ],
    related: ["hid-open", "hid-events"],
    aliases: [
      "inputreport",
      "sendReport",
      "sendFeatureReport",
      "receiveFeatureReport",
      "feature report",
      "output report",
      "input report",
      "getReportDescriptor",
      "report descriptor",
      "HidInputReportEvent",
      "dropped",
    ],
  },
]);
