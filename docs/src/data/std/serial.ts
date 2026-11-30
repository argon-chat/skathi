import { importLine, section } from "./shared";

const PERMISSION =
  'A port opens only if a rule of [`"permissions.serial"`](/sk-config/#permissions) in sk.config.json names it: a path (`"/dev/ttyUSB0"`, `"/dev/serial/by-id/usb-FTDI_FT232R_A50285BI-if00-port0"`, `"/dev/cu.usbserial-1410"`) or a port name (`"COM3"`), where `*` stands for the rest of a name and never for a `/` (`"/dev/ttyUSB*"`, `"COM1*"`). `{ "windows": …, "macos": …, "linux": … }` gives one rule per platform, and `"*"` allows any serial port, which `sk check` warns about (SK6010). A link is allowed by its own path or by the device it leads to. The rule is the same under `sk dev`. An app embedded in another program opens what that program allows with `Builder::allow_serial()` instead, and the `serial` feature of the `skathi` crate must be on. `"permissions.fs"` does not open a port for `skathi:serial`: one is about files, the other about ports.';
const PORTS =
  'Only a port with a device behind it opens, whatever the rules say, so `"*"` or `"/dev/*"` never reaches the user\'s terminal. On Linux that is a tty with a device in sysfs (`/sys/dev/char/<major>:<minor>/device`): pseudo-terminals, virtual consoles, `/dev/console` and `/dev/tty` are refused. On macOS it is a callout device IOKit lists for a serial port (`/dev/cu.*`); `/dev/tty.*` is refused with a hint to use its `cu.*` twin, as it waits for a carrier. On Windows it is a name the system lists under `HARDWARE\\DEVICEMAP\\SERIALCOMM` that opens as a character device and answers as a comm port; `\\\\.\\COM10` and `COM10` are the same port.';
const CHECKED =
  "A path is checked before the system is asked: an absolute path under `/dev` without `.` or `..` parts, or a bare port name on Windows. A link is resolved, and where it leads must be under `/dev` too. The port opens without following a link, and its device number is compared with the one checked and with the link resolved again, so a link swapped in between, or an adapter plugged out and another in, is refused with `EFORBIDDEN`.";
const EXCLUSIVE =
  "A port is this app's alone while it is open. On Windows the system lets no one else open it. On Linux and macOS the port is locked with `TIOCEXCL` and `flock()`, and the app keeps its own list, so a second `open()` of the same device rejects with `EBUSY`. On every platform an `open()` made while this app's port on the device is still closing, after `close()` or a reload, waits up to two seconds for it to let go. A program that opens a port without locking it is not seen: ModemManager and brltty on Linux take new USB adapters for a moment or for good; disable them for your adapter (a udev rule with `ENV{ID_MM_DEVICE_IGNORE}=\"1\"`, or removing brltty) when a port answers with nothing.";
const ERRORS =
  'A call rejects with an `Error` whose `code` says what happened, `osError` the system\'s own number and `path` the port: `"EFORBIDDEN"` (`NotAllowedError`: no rule names the port, it is not a serial port, or what opened is not what was checked), `"ENOENT"` (`NotFoundError`), `"EBUSY"` (this app or another process holds it), `"EACCES"` (the system does not let the user open it; on Linux, a user outside the `dialout` group), `"EINVAL"` (`TypeError`: a setting no port has), `"ENOTSUP"` (`NotSupportedError`: the driver refused a setting or a call; the message names it), `"EMFILE"` (32 ports are open), `"ENODEV"` (`NetworkError`: the device was unplugged), `"ETIMEDOUT"` (`TimeoutError`: a write did not finish in time), `"ELOCKED"` (`InvalidStateError`: a stream holds the direction) and `"EIO"` (`InvalidStateError`: a call after `close()`).';
const UNPLUG =
  "When the device is unplugged the port closes itself: calls that wait reject with `ENODEV`, a stream that reads or writes errors with it, and the port fires `disconnect`. Every call after it rejects with `ENODEV`, and `close()` passes. A device that comes back is not the same port: open it again, and since its name may change (`ttyUSB0` to `ttyUSB1`), name it by `/dev/serial/by-id/…` on Linux.";
const THREAD =
  "Each open port has a thread of its own that waits for bytes, for room to write and for the app at once. Reads run one after another, and so do writes, but a read that waits holds up neither a write nor `setSignals()`, `getSignals()` or `flush()`: start a read, then send the request.";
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

serial.open(path: string, options: SerialOpenOptions): Promise<SerialPort>

interface SerialOpenOptions {
  baudRate: number                               // any whole number the driver takes
  dataBits?: number                              // 5 to 8; default 8
  parity?: "none" | "even" | "odd" | "mark" | "space"
  stopBits?: number                              // 1 or 2; default 1
  flowControl?: "none" | "hardware" | "software" // RTS/CTS or XON/XOFF
  dataTerminalReady?: boolean                    // default true
  requestToSend?: boolean                        // default true
}`,
    params: [
      {
        name: "path",
        type: "string",
        description:
          "A path under `/dev` on Linux and macOS (`/dev/ttyUSB0`, `/dev/ttyACM0`, `/dev/serial/by-id/…`, `/dev/cu.usbmodem1101`), or a port name on Windows (`COM3`).",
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
      "At most 32 ports are open at once; the next `open()` rejects with `EMFILE`.",
      ERRORS,
      '`sk check` reports an import of `skathi:serial` in an app with no `"permissions.serial"` as the error SK6001, a rule for any port (`"*"`, `"/dev/*"`, `"COM*"`) as the warning SK6010, and a package in node_modules that imports it as the warning SK6005.',
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: no rule names the port, it is not a serial port, it is `/dev/tty.*` on macOS, or a link changed between the check and the open. A path no rule names is refused before the app learns anything of it: whether it exists, is a port, or where a link there leads.',
      "`NotFoundError`: there is no such port, or a `COM` name the system does not list.",
      '`NoModificationAllowedError` with `code` `"EBUSY"`: the port is open in this app or locked by another process.',
      "`NotSupportedError`: the host was built without the `serial` feature, or the driver refused a setting. Hosts that `sk build` uses have the feature.",
      "`TypeError`: `options.baudRate` is missing, or a setting is not a number or one of the names above.",
      "`RangeError`: `baudRate`, `dataBits` or `stopBits` is negative or not a whole number.",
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
    related: ["serial-port", "serial-port-read"],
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
    ],
  },
  {
    slug: "serial-port",
    name: "SerialPort",
    kind: "class",
    since: "Unreleased",
    summary: "An open serial port: reads with timeouts, writes, web streams, the settings and the modem lines.",
    syntax: `${importLine("skathi:serial", "serial")}

readonly port.path: string
readonly port.settings: Required<SerialSettings>
port.read(maxBytes: number, options?: { timeout?: number | TimeSpan; idle?: number | TimeSpan; exact?: boolean }): Promise<Uint8Array>
port.write(data: string | BufferSource | NativeBuffer, options?: { timeout?: number | TimeSpan }): Promise<void>
port.drain(): Promise<void>
port.flush(which?: "input" | "output" | "both"): Promise<void>
readonly port.readable: ReadableStream<Uint8Array>
readonly port.writable: WritableStream<BufferSource | NativeBuffer | string>
port.configure(settings: Partial<SerialSettings>): Promise<Required<SerialSettings>>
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
      "`configure()` waits for the writes before it to leave, then changes the settings; it does not wait for reads. `settings` is what the driver applied, read back each time. On macOS the system does not report a speed outside its standard list back, so `settings` shows the one asked for.",
      "`setSignals()` sets DTR, RTS and break; `break: true` holds the line in break until `break: false`. `getSignals()` reads CTS, DSR, DCD and RI. On a Bluetooth port the driver may answer `ENOTSUP`.",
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
        note: "Function 3 answers 5 bytes plus 2 for each register, and an error answers 5 bytes in all, so the read waits for the full length and stops early when the line goes quiet.",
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
