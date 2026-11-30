import { importLine, section } from "./shared";

const PERMISSION =
  'A port opens only if a rule of [`"permissions.serial"`](/sk-config/#permissions) in sk.config.json names it: a path (`"/dev/ttyUSB0"`, `"/dev/serial/by-id/usb-FTDI_FT232R_A50285BI-if00-port0"`, `"/dev/cu.usbserial-1410"`) or a port name (`"COM3"`), where `*` stands for the rest of a name and never for a `/` (`"/dev/ttyUSB*"`, `"COM1*"`). `{ "windows": …, "macos": …, "linux": … }` gives one rule per platform, and `"*"` allows any serial port, which `sk check` warns about (SK6010). A link is allowed by its own path or by the device it leads to, and on Linux a device by the links to it in `/dev/serial/by-id` and `by-path`, so a rule for a by-id link also opens `/dev/ttyACM0` when that is where the link leads. `{ "usb": { "vendorId": "0403", "productId": "6001", "serialNumber": "A50285BI" } }` allows the ports of a USB device under whatever name it gets: the ids are four hex digits, as lsusb and Device Manager print them, `productId`, `serialNumber` and `interface` may be left out, and the rule cannot share an entry with platform keys. A `vendorId` alone allows every device built on that chip, someone else\'s modem included, which `sk check` warns about (SK6011); `serialNumber` tells two of the same adapter apart, and `interface` the ports of one device. `serialNumber` is compared exactly as the device reports it, except on Windows, which reports it in capitals and compares it without case. With a `usb` rule, the port\'s device is looked up by the port\'s name before it opens, so a board no rule names is never reset by DTR, and again once it is open, so a device that took the name in between is refused. The rules are the same under `sk dev`. An app embedded in another program opens what that program allows with `Builder::allow_serial()` and `Builder::allow_serial_usb()` instead, and the `serial` feature of the `skathi` crate must be on. `"permissions.fs"` does not open a port for `skathi:serial`: one is about files, the other about ports.';
const PORTS =
  'Only a port with a device behind it opens, whatever the rules say, so `"*"` or `"/dev/*"` never reaches the user\'s terminal. On Linux that is a tty with a device in sysfs (`/sys/dev/char/<major>:<minor>/device`): pseudo-terminals, virtual consoles, `/dev/console` and `/dev/tty` are refused. On macOS it is a callout device IOKit lists for a serial port (`/dev/cu.*`); `/dev/tty.*` is refused with a hint to use its `cu.*` twin, as it waits for a carrier. On Windows it is a name the system lists under `HARDWARE\\DEVICEMAP\\SERIALCOMM` that opens as a character device and answers as a comm port; `\\\\.\\COM10` and `COM10` are the same port.';
const CHECKED =
  "A path is checked before the system is asked: an absolute path under `/dev` without `.` or `..` parts, or a bare port name on Windows. A link is resolved, and where it leads must be under `/dev` too. The port opens without following a link, and its device number is compared with the one checked and with the link resolved again, so a link swapped in between, or an adapter plugged out and another in, is refused with `EFORBIDDEN`.";
const EXCLUSIVE =
  "A port is this app's alone while it is open. On Windows the system lets no one else open it. On Linux and macOS the port is locked with `TIOCEXCL` and `flock()`, and the app keeps its own list, so a second `open()` of the same device rejects with `EBUSY`. On every platform an `open()` made while this app's port on the device is still closing, after `close()` or a reload, waits up to two seconds for it to let go. A program that opens a port without locking it is not seen: ModemManager and brltty on Linux take new USB adapters for a moment or for good; disable them for your adapter (a udev rule with `ENV{ID_MM_DEVICE_IGNORE}=\"1\"`, or removing brltty) when a port answers with nothing.";
const ERRORS =
  'A call rejects with an `Error` whose `code` says what happened, `osError` the system\'s own number and `path` the port: `"EFORBIDDEN"` (`NotAllowedError`: no rule names the port, it is not a serial port, or what opened is not what was checked), `"ENOENT"` (`NotFoundError`), `"EBUSY"` (this app or another process holds it), `"EACCES"` (the system does not let the user open it; on Linux, a user outside the `dialout` group), `"EINVAL"` (`TypeError`: a setting no port has), `"ENOTSUP"` (`NotSupportedError`: the driver refused a setting or a call; the message names it), `"EMFILE"` (32 ports are open), `"ENODEV"` (`NetworkError`: the device was unplugged), `"ETIMEDOUT"` (`TimeoutError`: a write did not finish in time), `"ELOCKED"` (`InvalidStateError`: a stream holds the direction) and `"EIO"` (`InvalidStateError`: a call after `close()`).';
const UNPLUG =
  "When the device is unplugged the port closes itself: calls that wait reject with `ENODEV`, a stream that reads or writes errors with it, and the port fires `disconnect`. Every call after it rejects with `ENODEV`, and `close()` passes. A device that comes back is not the same port: open it again. Its name may change (`ttyUSB0` to `ttyUSB1`, `COM5` to `COM7`), so allow it by a `usb` rule, wait for it with [`serial.onconnect`](/std/serial-events/), and open the port the event carries.";
const THREAD =
  "Each open port has a thread of its own that waits for bytes, for room to write and for the app at once. Reads run one after another, and so do writes, but a read that waits holds up neither a write nor `setSignals()`, `getSignals()` or `flush()`: start a read, then send the request.";
const RS485 =
  "`rs485` hands the direction of a half-duplex RS-485 bus to the UART's driver: it raises RTS, which drives the transceiver's DE pin, while a frame goes out and drops it after the last bit, so a reply that comes right after is not missed. `rtsOnSend: false` is for a transceiver wired the other way round, `delayBeforeSend` and `delayAfterSend` hold RTS a few milliseconds longer for a slow transceiver, `receiveOwn` lets the app hear its own frames (to check them for collisions), and `termination` switches on a board's built-in terminator. It works on Linux, on a UART whose driver does RS-485 (the 8250 family with RS-485 set up, i.MX, STM32, the Raspberry Pi's PL011 and others). A driver without it, an option the driver does not take, macOS and Windows reject with `ENOTSUP` and leave the port as it was; `open()` then opens nothing, and on macOS and Windows the device is not even opened, so DTR does not rise. A USB RS-485 adapter (FTDI, CH340 or CP2102 with a transceiver) switches direction itself and needs no `rs485`. It does not go with `flowControl: \"hardware\"`, as both drive RTS (`EINVAL`), and while it is on `setSignals({ requestToSend })` rejects with `ELOCKED`. A port found with RS-485 already on, set up at boot or left by another program, counts as on even when `open()` did not ask for it. `configure({ rs485: null })` turns it off, and `close()` puts back what the port had before the app opened it, as the setting outlives the open port.";
const RELOAD =
  "A reload of the page closes every port the page opened, and an `open()` that finishes after it closes its port and rejects with `AbortError`. A port whose object is collected with no call waiting and no `disconnect` listener is closed then; `await using` closes one at the end of its block.";

export const serial = section("skathi:serial", [
  {
    slug: "serial-open",
    name: "serial.open()",
    kind: "function",
    since: "Unreleased",
    summary: "Opens a serial port sk.config.json allows, for this app alone, with the speed and framing given.",
    syntax: `${importLine("skathi:serial", "serial")}

serial.open(port: string | SerialPortInfo, options: SerialOpenOptions): Promise<SerialPort>

interface SerialOpenOptions {
  baudRate: number                               // any whole number the driver takes
  dataBits?: number                              // 5 to 8; default 8
  parity?: "none" | "even" | "odd" | "mark" | "space"
  stopBits?: number                              // 1 or 2; default 1
  flowControl?: "none" | "hardware" | "software" // RTS/CTS or XON/XOFF
  dataTerminalReady?: boolean                    // default true
  requestToSend?: boolean                        // default true
  rs485?: Rs485Options | null                    // Linux: direction control by the driver
}

interface Rs485Options {
  rtsOnSend?: boolean                            // default true: RTS high while sending
  delayBeforeSend?: number | TimeSpan            // whole milliseconds, 0 to 100; default 0
  delayAfterSend?: number | TimeSpan             // whole milliseconds, 0 to 100; default 0
  receiveOwn?: boolean                           // default false
  termination?: boolean                          // default false: the built-in terminator
}`,
    params: [
      {
        name: "port",
        type: "string | SerialPortInfo",
        description:
          "A path under `/dev` on Linux and macOS (`/dev/ttyUSB0`, `/dev/ttyACM0`, `/dev/serial/by-id/…`, `/dev/cu.usbmodem1101`), a port name on Windows (`COM3`), or a [`SerialPortInfo`](/std/serial-port-info/) from `serial.list()` or a `connect` event, which opens its `path`.",
      },
      {
        name: "options",
        type: "SerialOpenOptions",
        description:
          "The settings, with the names Web Serial uses. A setting no port has (`baudRate: 0`, `dataBits: 9`, 2 stop bits with 5 data bits) rejects with `EINVAL`; one the driver refuses rejects with `ENOTSUP`, naming it. `mark` and `space` parity are not on macOS.",
      },
    ],
    returns: "A [`SerialPort`](/std/serial-port/) whose `settings` are what the driver applied.",
    notes: [
      PERMISSION,
      PORTS,
      CHECKED,
      EXCLUSIVE,
      "DTR and RTS are raised as the port opens, as the system and Web Serial do, and many boards (Arduino, ESP32) reset when DTR rises. `dataTerminalReady: false` lowers it right after the open. On Linux and macOS the kernel raises both lines as it opens the port, so a short pulse passes all the same.",
      "The port is set raw: no echo, no line editing, no translation of line ends, and the carrier is ignored. A byte with a parity or framing error comes as it is. What the port keeps after it closes, such as lowering the lines (HUPCL) or an FTDI latency timer, is left as the system has it.",
      RS485,
      "At most 32 ports are open at once; the next `open()` rejects with `EMFILE`.",
      ERRORS,
      '`sk check` reports an import of `skathi:serial` in an app with no `"permissions.serial"` as the error SK6001, a rule for any port (`"*"`, `"/dev/*"`, `"COM*"`) as the warning SK6010, a `usb` rule with only `vendorId` as the warning SK6011, and a package in node_modules that imports it as the warning SK6005.',
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: no rule names the port, it is not a serial port, it is `/dev/tty.*` on macOS, or a link changed between the check and the open. A path no rule names is refused before the app learns anything of it: whether it exists, is a port, or where a link there leads.',
      "`NotFoundError`: there is no such port, or a `COM` name the system does not list.",
      '`NoModificationAllowedError` with `code` `"EBUSY"`: the port is open in this app or locked by another process.',
      "`NotSupportedError`: the host was built without the `serial` feature, or the driver refused a setting. Hosts that `sk build` uses have the feature.",
      '`TypeError`: `options.baudRate` is missing, a setting is not a number or one of the names above, or `flowControl: "hardware"` comes with `rs485` or on a port that already has RS-485 on (`code` `"EINVAL"`).',
      "`RangeError`: `baudRate`, `dataBits` or `stopBits` is negative or not a whole number, or an `rs485` delay is not a whole number of milliseconds from 0 to 100.",
      '`NotSupportedError` with `code` `"ENOTSUP"` for `rs485`: the port has no direction control of its own, the driver does not take one of the options, or the app runs on macOS or Windows. Nothing stays open.',
    ],
    examples: [
      {
        title: "Open a board by its stable name",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "serial": [{ "linux": "/dev/serial/by-id/usb-Espressif_*", "windows": "COM*", "macos": "/dev/cu.usbmodem*" }] }',
        code: `import { serial } from "skathi:serial";

await using port = await serial.open(path, { baudRate: 115200, dataTerminalReady: false });
await port.write("version\\n");
const reply = new TextDecoder().decode(await port.read(256, { timeout: 500, idle: 30 }));`,
      },
    ],
    related: ["serial-port", "serial-port-read", "serial-list", "serial-events"],
    aliases: [
      "serial",
      "serial port",
      "COM port",
      "tty",
      "UART",
      "RS-232",
      "Web Serial",
      "SerialOpenOptions",
      "baudRate",
      "dialout",
      "USB vendor id",
      "VID PID",
    ],
  },
  {
    slug: "serial-list",
    name: "serial.list()",
    kind: "function",
    since: "Unreleased",
    summary: "The serial ports there are that sk.config.json allows, with what USB says of their devices.",
    syntax: `${importLine("skathi:serial", "serial")}

serial.list(): Promise<SerialPortInfo[]>`,
    returns:
      'A [`SerialPortInfo`](/std/serial-port-info/) for each port with a device behind it that a rule of `"permissions.serial"` allows, by path.',
    notes: [
      'A port is listed when a rule names its path or one of its `aliases`, or a `usb` rule names its device. Without `"permissions.serial"` the list is empty.',
      "Only ports `serial.open()` would take are listed: on Linux a tty with a device in sysfs and a node in `/dev`, less the placeholders the kernel keeps for on-board UARTs that are not fitted; on macOS the `/dev/cu.*` callout devices IOKit lists; on Windows the ports under `HARDWARE\\DEVICEMAP\\SERIALCOMM`.",
      "The system is asked on a thread of its own; the page goes on meanwhile.",
    ],
    edgeCases: [
      "The promise rejects only when the system cannot be asked at all, as on Linux without sysfs at `/sys`.",
      "`NotSupportedError`: the host was built without the `serial` feature.",
    ],
    examples: [
      {
        title: "Offer the boards that are plugged in",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "serial": [{ "usb": { "vendorId": "303a" } }] }',
        code: `import { serial } from "skathi:serial";

const boards = await serial.list();
choices.value = boards.map((p) => ({ label: \`\${p.name} (\${p.path})\`, port: p }));

// once the user picked one
await using port = await serial.open(choice.port, { baudRate: 115200 });`,
      },
    ],
    related: ["serial-port-info", "serial-events", "serial-open"],
    aliases: ["list ports", "enumerate serial ports", "getPorts", "COM ports", "/dev/serial/by-id"],
  },
  {
    slug: "serial-events",
    name: "serial.onconnect",
    kind: "object",
    since: "Unreleased",
    summary: "`connect` and `disconnect` on the `serial` object, as a port sk.config.json allows comes and goes.",
    syntax: `${importLine("skathi:serial", "serial")}

serial.onconnect: ((event: SerialPortEvent) => void) | null
serial.ondisconnect: ((event: SerialPortEvent) => void) | null
serial.addEventListener(type: "connect" | "disconnect", listener: (event: SerialPortEvent) => void): void

interface SerialPortEvent extends Event {
  readonly port: SerialPortInfo
}`,
    notes: [
      "An event fires only for a port `serial.list()` would show: one a rule allows by its path, an alias or its USB device. A port a rule allows only by an alias or its device connects once the system has made the link or reported the device, which can be a moment after the port itself appears.",
      "`event.port` is a [`SerialPortInfo`](/std/serial-port-info/), and `serial.open(event.port, …)` opens it. A `disconnect` carries what its `connect` did, so a port that went can still be told by its USB serial number. `event.target` and `event.currentTarget` are `serial`; `this` in a listener is not, so use `event.target` or an arrow function.",
      "The system is watched from the first listener or handler to the last; `once` and `signal` take a listener away as they do on any `EventTarget`. A reload of the page removes the page's listeners and handlers and what it set on `serial`, and the watch stops with them.",
      "On Linux the watch hears udev, so when `connect` fires the port is ready: its permissions are set and its `/dev/serial/by-id` links made. It also watches `/dev`, which is what it hears where uevents do not arrive, as in a Flatpak or a container. On macOS it takes IOKit's notices, on Windows those of COM port and modem interfaces and changes to `HARDWARE\\DEVICEMAP\\SERIALCOMM`.",
      "A port whose path now leads to another device fires `disconnect` for the old one and `connect` for the new one.",
      "`disconnect` on the module is about the system's ports. An open [`SerialPort`](/std/serial-port/) fires its own `disconnect` when its device goes.",
    ],
    examples: [
      {
        title: "Reopen a board when it is plugged back in",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "serial": [{ "usb": { "vendorId": "1209", "productId": "0001", "serialNumber": "SKPROBE01" } }] }',
        code: `import { serial, type SerialPort, type SerialPortInfo } from "skathi:serial";

let port: SerialPort | null = null;

async function attach(info: SerialPortInfo) {
  port = await serial.open(info, { baudRate: 115200 });
  port.ondisconnect = () => (port = null);
}

serial.onconnect = (e) => attach(e.port);
const [present] = await serial.list();
if (present) await attach(present);`,
      },
    ],
    related: ["serial-list", "serial-port-info", "serial-port"],
    aliases: ["connect", "disconnect", "hotplug", "plugged in", "unplugged", "SerialPortEvent", "serial.ondisconnect"],
  },
  {
    slug: "serial-port-info",
    name: "SerialPortInfo",
    kind: "type",
    since: "Unreleased",
    summary:
      "A serial port as `serial.list()` and the `connect` and `disconnect` events give it: its path, its name and its USB device.",
    syntax: `interface SerialPortInfo {
  readonly path: string                 // "/dev/ttyUSB0", "/dev/cu.usbserial-A50285BI", "COM3"
  readonly name: string                 // "USB Serial Device (COM3)", or the USB product's name
  readonly usb?: {
    readonly vendorId: number           // 0x0403
    readonly productId: number          // 0x6001
    readonly serialNumber?: string
    readonly manufacturer?: string
    readonly product?: string
    readonly interface?: number         // the USB interface of the port
  }
  readonly aliases: readonly string[]   // Linux: /dev/serial/by-id/… and by-path/…
}`,
    notes: [
      "`path` is what `serial.open()` takes, and the object itself may be given to it.",
      "`name` is how the system names the port: the device's friendly name on Windows; on Linux and macOS the USB product's name, or the node's when there is none.",
      "`usb` is there for a port of a USB device. The ids are numbers here; a `usb` rule of sk.config.json writes them as four hex digits. A field the device does not report is left out. `interface` tells the ports of a device with several apart, as a `usb` rule's `interface` does.",
      "`aliases` lists, on Linux, the links udev makes in `/dev/serial/by-id` and `/dev/serial/by-path`; it is empty on macOS and Windows.",
    ],
    limitations: [
      "On Windows `manufacturer` is left out: the system keeps the driver's maker, not the device's.",
      "On Windows `product` is the name the device reports for the port, which for a device with several ports may be its interface's rather than its own.",
    ],
    related: ["serial-list", "serial-events", "serial-open"],
    aliases: ["vendorId", "productId", "serialNumber", "USB serial number", "by-id"],
  },
  {
    slug: "serial-port",
    name: "SerialPort",
    kind: "class",
    since: "Unreleased",
    summary: "An open serial port: reads with timeouts, writes, web streams, the settings and the modem lines.",
    syntax: `${importLine("skathi:serial", "serial")}

readonly port.path: string
readonly port.settings: Required<Omit<SerialSettings, "rs485">>
port.read(maxBytes: number, options?: { timeout?: number | TimeSpan; idle?: number | TimeSpan; exact?: boolean }): Promise<Uint8Array>
port.write(data: string | BufferSource | NativeBuffer, options?: { timeout?: number | TimeSpan }): Promise<void>
port.drain(): Promise<void>
port.flush(which?: "input" | "output" | "both"): Promise<void>
readonly port.readable: ReadableStream<Uint8Array>
readonly port.writable: WritableStream<BufferSource | NativeBuffer | string>
port.configure(settings: Partial<SerialSettings>): Promise<Required<Omit<SerialSettings, "rs485">>>
port.setSignals(signals: { dataTerminalReady?: boolean; requestToSend?: boolean; break?: boolean }): Promise<void>
port.getSignals(): Promise<{ clearToSend: boolean; dataSetReady: boolean; dataCarrierDetect: boolean; ringIndicator: boolean }>
port.ondisconnect: ((event: Event) => void) | null
port.close(): Promise<void>
port[Symbol.asyncDispose](): Promise<void>`,
    notes: [
      "[`serial.open()`](/std/serial-open/) makes it; there is nothing to construct.",
      THREAD,
      "[`read()`](/std/serial-port-read/) answers what has come, with a timeout, a pause that ends a frame, or an exact length.",
      "`write()` sends a string as UTF-8, and settles once the bytes are with the driver. With `timeout` it rejects with `ETIMEDOUT` when they have not gone in time, as on a port with hardware flow control that no one reads; everything the driver still holds is discarded, bytes of earlier writes that had not left yet included, and the error does not say how much went. Call `drain()` before a write that may time out when the earlier bytes matter, and let no other write start between the two. Writes run one after another, and as with reads, a write's `timeout` counts from when it starts going out, not from when it was queued behind another; a time over 30 days is no limit. `drain()` settles once everything written before it has left the port.",
      "`readable` and `writable` are the same bytes as web streams, for `pipeTo()`, `TextDecoderStream` and `for await`. `readable` reads nothing ahead: bytes leave the driver only when its reader asks, so after `releaseLock()` `read()` loses nothing. Aborting `writable` ends the write going out and discards what the driver still holds, as a timeout does. While a stream is locked, `read()` or `write()` of its direction rejects with `ELOCKED`. Cancelling a reader leaves the port open, and `readable` is a new stream after it.",
      "`configure()` waits for the writes before it to leave, then changes the settings; it does not wait for reads. It changes everything it is given or nothing: an `rs485` the driver refuses puts the other settings back too, and an absent `rs485` leaves it as it is. `settings` is what the driver applied, read back each time. On macOS the system does not report a speed outside its standard list back, so `settings` shows the one asked for.",
      "`setSignals()` sets DTR, RTS and break; `break: true` holds the line in break until `break: false`. While `rs485` is on the driver drives RTS, and `requestToSend` rejects with `ELOCKED`. `getSignals()` reads CTS, DSR, DCD and RI. On a Bluetooth port the driver may answer `ENOTSUP`.",
      "`close()` rejects the calls that wait with `EIO`, discards what has not gone out (call `drain()` first to keep it), ends `readable` without an error, and settles once the port's thread has let it go. A second `close()` does nothing.",
      UNPLUG,
      RELOAD,
    ],
    edgeCases: [
      '`NetworkError` with `code` `"ENODEV"`: the device was unplugged.',
      '`TimeoutError` with `code` `"ETIMEDOUT"`: a write did not finish within its `timeout`.',
      '`InvalidStateError` with `code` `"ELOCKED"`: `read()` while `readable` is locked, or `write()` while `writable` is.',
      '`InvalidStateError` with `code` `"EIO"`: a call after `close()`.',
      "`NotSupportedError`: the driver refused a setting of `configure()` (the message names it; the old settings stay) or a line of `setSignals()`.",
      '`TypeError` with `code` `"EINVAL"`: `configure()` would leave `rs485` on together with `flowControl: "hardware"`.',
    ],
    examples: [
      {
        title: "Print lines as they come",
        lang: "ts",
        code: `import { serial } from "skathi:serial";

const port = await serial.open("/dev/ttyACM0", { baudRate: 115200 });
const lines = port.readable.pipeThrough(new TextDecoderStream());
let rest = "";
for await (const text of lines) {
  const parts = (rest + text).split("\\n");
  rest = parts.pop()!;
  for (const line of parts) log.push(line);
}`,
      },
      {
        title: "Reset a board into its bootloader",
        lang: "ts",
        note: "The usual ESP32 sequence: EN is wired to RTS and IO0 to DTR through the adapter's transistors.",
        code: `import { serial } from "skathi:serial";

await using port = await serial.open("COM5", { baudRate: 115200, dataTerminalReady: false, requestToSend: false });
await port.setSignals({ dataTerminalReady: false, requestToSend: true });
await new Promise((r) => setTimeout(r, 100));
await port.setSignals({ dataTerminalReady: true, requestToSend: false });
await new Promise((r) => setTimeout(r, 50));
await port.setSignals({ dataTerminalReady: false });`,
      },
      {
        title: "Know when the cable is pulled",
        lang: "ts",
        code: `port.ondisconnect = () => {
  status.value = "disconnected";
};`,
      },
    ],
    related: ["serial-open", "serial-port-read"],
    aliases: [
      "write",
      "drain",
      "flush",
      "configure",
      "setSignals",
      "getSignals",
      "DTR",
      "RTS",
      "CTS",
      "DSR",
      "DCD",
      "break",
      "disconnect",
      "readable",
      "writable",
    ],
  },
  {
    slug: "serial-port-read",
    name: "port.read()",
    kind: "function",
    since: "Unreleased",
    summary: "Waits for bytes and answers what came: with a timeout, until the line goes quiet, or an exact count.",
    syntax: `${importLine("skathi:serial", "serial")}

port.read(maxBytes: number, options?: SerialReadOptions): Promise<Uint8Array>

interface SerialReadOptions {
  timeout?: number | TimeSpan   // milliseconds for the first byte; with exact, for all of them
  idle?: number | TimeSpan      // milliseconds of quiet after the first byte that end the read
  exact?: boolean               // wait for maxBytes bytes
}`,
    params: [
      { name: "maxBytes", type: "number", description: "The most bytes to answer, from 1 to 16 MiB." },
      {
        name: "options",
        type: "SerialReadOptions",
        description: "Times are milliseconds, fractions too, or a `TimeSpan` from `skathi:time`.",
      },
    ],
    returns: "The bytes that came; an empty `Uint8Array` when `timeout` passed before the first one.",
    notes: [
      "Without options the read waits for at least one byte and answers what has come, up to `maxBytes`.",
      "`timeout` is how long to wait for the first byte. A device that says nothing is an ordinary outcome, so the read answers an empty array rather than rejecting.",
      "`idle` keeps the read going after the first byte until the line has been quiet that long or `maxBytes` have come: the end of a reply that carries no length. It is not Modbus's 3.5-character gap: a USB adapter hands bytes to the host in batches, an FTDI chip every 16 ms by default, so the pause the host sees is not the pause on the wire. Make `idle` longer than the adapter's batching.",
      "`exact: true` waits for `maxBytes` bytes. `timeout` then counts for the whole call and, when it passes, the read answers what came in time. For a reply of known length this is surer than `idle`; with both, the read also ends when the line goes quiet, as it does after a short error reply.",
      "Reads run one after another; a read's time counts from when it starts, not from when it was queued behind another, as a write's does. A time over 30 days is no limit.",
    ],
    edgeCases: [
      "`RangeError`: `maxBytes` of 0 or over 16 MiB, or a negative time.",
      '`InvalidStateError` with `code` `"ELOCKED"`: `readable` is locked.',
    ],
    examples: [
      {
        title: "A Modbus RTU request and its reply",
        lang: "ts",
        note: "Function 3 answers 5 bytes plus 2 for each register, and an error answers 5 bytes in all, so the read waits for the full length and stops early when the line goes quiet. A USB RS-485 adapter switches direction itself; on a board's own UART wired to a transceiver, open the port with `rs485: {}` (Linux) so the driver drops RTS as soon as the request has gone out.",
        code: `import { serial } from "skathi:serial";

await using port = await serial.open("/dev/ttyUSB0", { baudRate: 9600, parity: "even" });

async function readHolding(unit: number, first: number, count: number): Promise<Uint8Array> {
  const request = withCrc([unit, 3, first >> 8, first & 0xff, count >> 8, count & 0xff]);
  await port.flush("input");
  await port.write(request);
  const reply = await port.read(5 + 2 * count, { exact: true, timeout: 1000, idle: 50 });
  if (reply.length === 0) throw new Error(\`unit \${unit} did not answer\`);
  if (reply[1]! & 0x80) throw new Error(\`unit \${unit}: exception \${reply[2]}\`);
  return reply.subarray(3, 3 + 2 * count);
}`,
      },
      {
        title: "Read a prompt that ends when the device stops talking",
        lang: "ts",
        code: `const banner = new TextDecoder().decode(await port.read(4096, { timeout: 2000, idle: 100 }));`,
      },
    ],
    related: ["serial-port", "serial-open"],
    aliases: ["timeout", "idle", "exact", "Modbus", "inter-byte timeout", "VMIN", "VTIME", "SerialReadOptions"],
  },
]);
