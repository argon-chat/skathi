import type { NativeBuffer } from "./memory";
import type { TimeSpan } from "./time";

export type Parity = "none" | "even" | "odd" | "mark" | "space";
export type FlowControl = "none" | "hardware" | "software";

export interface SerialSettings {
  /** Any whole number of bits per second the driver takes. */
  baudRate: number;
  /** 5 to 8. Default 8. */
  dataBits?: number;
  /** Default `"none"`. */
  parity?: Parity;
  /** 1 or 2; 2 does not go with 5 data bits. Default 1. */
  stopBits?: number;
  /** `"hardware"` is RTS/CTS, `"software"` XON/XOFF. Default `"none"`. */
  flowControl?: FlowControl;
  /**
   * RS-485 direction control by the port's driver, Linux only; not with `flowControl: "hardware"`.
   * `null` in `configure()` turns it off. A USB RS-485 adapter switches direction itself and needs none.
   */
  rs485?: Rs485Options | null;
}

/** What the driver does with RTS around each transmission on a half-duplex RS-485 bus. */
export interface Rs485Options {
  /** RTS high while sending, low otherwise; `false` the other way round. Default `true`. */
  rtsOnSend?: boolean;
  /** Milliseconds from raising RTS to the first bit, a whole number from 0 to 100. Default 0. */
  delayBeforeSend?: number | TimeSpan;
  /** Milliseconds from the last bit to dropping RTS, a whole number from 0 to 100. Default 0. */
  delayAfterSend?: number | TimeSpan;
  /** Hear our own transmission. Default `false`. */
  receiveOwn?: boolean;
  /** Switch on the port's built-in bus terminator, where it has one. Default `false`. */
  termination?: boolean;
}

/** The settings as the driver applied them. */
export type AppliedSerialSettings = Required<Omit<SerialSettings, "rs485">>;

export interface SerialOpenOptions extends SerialSettings {
  /** DTR right after the port opens. Default `true`; many boards reset when it rises. */
  dataTerminalReady?: boolean;
  /** RTS right after the port opens. Default `true`. */
  requestToSend?: boolean;
}

export interface SerialReadOptions {
  /** How long to wait for the first byte, in milliseconds from when the read starts; with `exact`, for all of them. An empty array when it passes. */
  timeout?: number | TimeSpan;
  /** After the first byte, the pause on the line that ends the read, in milliseconds. At least the adapter's own latency. */
  idle?: number | TimeSpan;
  /** Waits for `maxBytes` bytes; `timeout` then answers what came in time. */
  exact?: boolean;
}

export interface SerialWriteOptions {
  /** Rejects with `ETIMEDOUT` when the data has not gone out in time, counted from when the write starts; everything the driver still holds is discarded, earlier writes that had not left included. */
  timeout?: number | TimeSpan;
}

export interface SerialOutputSignals {
  dataTerminalReady?: boolean;
  requestToSend?: boolean;
  /** Holds the line in break until set to `false`. */
  break?: boolean;
}

export interface SerialInputSignals {
  readonly clearToSend: boolean;
  readonly dataSetReady: boolean;
  readonly dataCarrierDetect: boolean;
  readonly ringIndicator: boolean;
}

/**
 * An open serial port, this app's alone. Reads run one after another and so do writes, but a waiting
 * read holds up neither writes nor the signals. Closed when collected with no call waiting and no
 * `disconnect` listener.
 */
export interface SerialPort extends EventTarget {
  /** As given to `serial.open()`. */
  readonly path: string;
  /** What the driver applied, read back after each change. */
  readonly settings: Readonly<AppliedSerialSettings>;
  /**
   * Waits for at least one byte and answers what has come, up to `maxBytes`. Rejects with `ELOCKED`
   * while `readable` is locked.
   */
  read(maxBytes: number, options?: SerialReadOptions): Promise<Uint8Array>;
  /** A string goes as UTF-8. Rejects with `ELOCKED` while `writable` is locked. */
  write(data: string | BufferSource | NativeBuffer, options?: SerialWriteOptions): Promise<void>;
  /** Settles once everything written before it has left the port. */
  drain(): Promise<void>;
  /** Discards what the driver holds. Default `"both"`. */
  flush(which?: "input" | "output" | "both"): Promise<void>;
  /**
   * The bytes as they come; reads nothing ahead, so after `releaseLock()` `read()` loses nothing.
   * After a reader's `cancel()` this is a new stream.
   */
  readonly readable: ReadableStream<Uint8Array>;
  readonly writable: WritableStream<BufferSource | NativeBuffer | string>;
  /** Changes some settings once the writes before it have left; answers what the driver applied. */
  configure(settings: Partial<SerialSettings>): Promise<AppliedSerialSettings>;
  /** Rejects with `ELOCKED` when it sets `requestToSend` while `rs485` is on. */
  setSignals(signals: SerialOutputSignals): Promise<void>;
  getSignals(): Promise<SerialInputSignals>;
  /** The device was unplugged: every call after it rejects with `ENODEV`; open the port again once it is back. */
  ondisconnect: ((event: Event) => void) | null;
  /** Calls still waiting reject with `EIO`, unsent bytes are discarded; a second close does nothing. */
  close(): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
}

/**
 * Rejects with an `Error` whose `code` says what happened: `"EFORBIDDEN"` (no rule of
 * "permissions.serial" names the port, or it is not a serial port), `"ENOENT"`, `"EBUSY"`, `"EACCES"`,
 * `"EINVAL"`, `"ENOTSUP"`, `"EMFILE"`, `"ENODEV"` (unplugged), `"ETIMEDOUT"`, `"ELOCKED"`, `"EIO"` (a
 * call after `close()`). `osError` is the system's number and `path` the port.
 */
export interface SerialError extends Error {
  readonly code: string;
  readonly osError?: number;
  readonly path?: string;
}

/** What USB says of a port's device. */
export interface SerialUsbInfo {
  readonly vendorId: number;
  readonly productId: number;
  readonly serialNumber?: string;
  readonly manufacturer?: string;
  readonly product?: string;
  /** The USB interface the port belongs to, on a device with several ports. */
  readonly interface?: number;
}

export interface SerialPortInfo {
  /** What `serial.open()` takes: `/dev/ttyUSB0`, `/dev/cu.usbserial-A50285BI`, `COM3`. */
  readonly path: string;
  /** How the system names the port: `USB Serial Device (COM3)`, or the USB product's name. */
  readonly name: string;
  readonly usb?: SerialUsbInfo;
  /** Linux: the links in `/dev/serial/by-id` and `by-path` that lead to the port. */
  readonly aliases: readonly string[];
}

export interface SerialPortEvent extends Event {
  readonly port: SerialPortInfo;
}

interface SerialEvents {
  connect: SerialPortEvent;
  disconnect: SerialPortEvent;
}

/**
 * `connect` and `disconnect` fire for the ports "permissions.serial" allows; the system is watched
 * while something listens, and a reload removes the page's listeners.
 */
export interface Serial extends EventTarget {
  /**
   * Opens a port "permissions.serial" allows: a path (`/dev/ttyUSB0`, `/dev/serial/by-id/…`,
   * `/dev/cu.usbserial-…`), a name (`COM3`), or a port from `list()` or an event.
   */
  open(port: string | SerialPortInfo, options: SerialOpenOptions): Promise<SerialPort>;
  /** The serial ports there are that "permissions.serial" allows, by path. */
  list(): Promise<SerialPortInfo[]>;
  onconnect: ((event: SerialPortEvent) => void) | null;
  ondisconnect: ((event: SerialPortEvent) => void) | null;
  addEventListener<K extends keyof SerialEvents>(
    type: K,
    listener: (event: SerialEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof SerialEvents>(
    type: K,
    listener: (event: SerialEvents[K]) => void,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void;
}

declare const __sk_std: { serial: { serial: Serial } };

export const serial: Serial = __sk_std.serial.serial;
