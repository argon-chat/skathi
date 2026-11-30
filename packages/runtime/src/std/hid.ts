import type { NativeBuffer } from "./memory";
import type { TimeSpan } from "./time";

/** A top-level collection of a HID interface and the reports it has, by id. */
export interface HidCollection {
  readonly usagePage: number;
  readonly usage: number;
  /** `[0]` on a device that does not number its reports. */
  readonly inputReports: readonly number[];
  readonly outputReports: readonly number[];
  readonly featureReports: readonly number[];
}

/** A USB HID interface with the collections "permissions.hid" opens. */
export interface HidDeviceInfo {
  /** Stays the same while the device is plugged in. */
  readonly id: string;
  readonly vendorId: number;
  readonly productId: number;
  readonly product?: string;
  readonly manufacturer?: string;
  readonly serialNumber?: string;
  /** The USB interface number. */
  readonly interface?: number;
  /** Keyboards, pointers, touch screens and security keys are never among them. */
  readonly collections: readonly HidCollection[];
}

/** Picks devices among those "permissions.hid" allows; it never allows more. */
export interface HidFilter {
  vendorId?: number;
  productId?: number;
  serialNumber?: string;
  interface?: number;
  /** A device with a collection of this usage page. */
  usagePage?: number;
  /** With `usagePage` only: a usage means something only on its page. */
  usage?: number;
}

export interface HidCallOptions {
  /** Rejects with `ETIMEDOUT` when the device has not answered in time; the report may or may not have gone. */
  timeout?: number | TimeSpan;
}

export interface HidReceiveOptions extends HidCallOptions {
  /** Bytes to ask for, without the id; for a device whose descriptor gives the wrong length. */
  length?: number;
}

export interface HidInputReportEvent extends Event {
  /** 0 on a device that does not number its reports. */
  readonly reportId: number;
  /** Without the id byte, as long as the descriptor declares the report. */
  readonly data: Uint8Array;
  /** Reports lost just before this one because the page did not take them in time. */
  readonly dropped: number;
}

export interface HidDeviceEvent extends Event {
  readonly device: HidDeviceInfo;
}

interface HidDeviceEvents {
  inputreport: HidInputReportEvent;
  disconnect: Event;
}

/**
 * An open HID interface. Input reports come as `inputreport` events while something listens; one
 * that comes with no listener is lost. Calls go out one after another. Closed when collected with
 * no call waiting and no listener.
 */
export interface HidDevice extends EventTarget {
  /** The device as it was opened, with the collections the rules open. */
  readonly info: HidDeviceInfo;
  oninputreport: ((event: HidInputReportEvent) => void) | null;
  /**
   * An output report: the data is padded with zeros to the report's length. Rejects with `EINVAL`
   * for a report the device does not have, id 0 on a device that numbers its reports, or data
   * longer than the report.
   */
  sendReport(reportId: number, data: BufferSource | NativeBuffer, options?: HidCallOptions): Promise<void>;
  sendFeatureReport(reportId: number, data: BufferSource | NativeBuffer, options?: HidCallOptions): Promise<void>;
  /** The feature report's data, without the id. */
  receiveFeatureReport(reportId: number, options?: HidReceiveOptions): Promise<Uint8Array>;
  /** The report descriptor as the device gave it; rejects with `ENOTSUP` on Windows, which keeps only what it parsed. */
  getReportDescriptor(): Promise<Uint8Array>;
  /** The device was unplugged: every call after it rejects with `ENODEV`; open it again once it is back. */
  ondisconnect: ((event: Event) => void) | null;
  /** Calls still waiting reject with `EIO`; a second close does nothing. */
  close(): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
  addEventListener<K extends keyof HidDeviceEvents>(
    type: K,
    listener: (event: HidDeviceEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof HidDeviceEvents>(
    type: K,
    listener: (event: HidDeviceEvents[K]) => void,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void;
}

/**
 * Rejects with an `Error` whose `code` says what happened: `"EFORBIDDEN"` (no rule of
 * "permissions.hid" names the device or the report), `"ENOENT"`, `"EBUSY"` (this app has it open),
 * `"EACCES"` (the system does not let this user open it), `"EINVAL"`, `"ENOTSUP"`, `"EMFILE"`,
 * `"ENODEV"` (unplugged), `"ETIMEDOUT"`, `"EIO"` (a call after `close()`).
 */
export interface HidError extends Error {
  readonly code: string;
  readonly osError?: number;
}

interface HidEvents {
  connect: HidDeviceEvent;
  disconnect: HidDeviceEvent;
}

/**
 * `connect` and `disconnect` fire for the devices "permissions.hid" allows; the system is watched
 * while something listens, and a reload removes the page's listeners.
 */
export interface Hid extends EventTarget {
  /** Opens a device from `list()` or an event, or the one device a filter picks. */
  open(device: HidDeviceInfo | HidFilter): Promise<HidDevice>;
  /** The USB HID interfaces there are that "permissions.hid" allows. */
  list(filter?: HidFilter): Promise<HidDeviceInfo[]>;
  onconnect: ((event: HidDeviceEvent) => void) | null;
  ondisconnect: ((event: HidDeviceEvent) => void) | null;
  addEventListener<K extends keyof HidEvents>(
    type: K,
    listener: (event: HidEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof HidEvents>(
    type: K,
    listener: (event: HidEvents[K]) => void,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void;
}

declare const __sk_std: { hid: { hid: Hid } };

export const hid: Hid = __sk_std.hid.hid;
