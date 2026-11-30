import type { NativeBuffer } from "./memory";
import type { TimeSpan } from "./time";

/** An interface of the device's active configuration, as the system lists it. */
export interface UsbInterfaceInfo {
  readonly interfaceNumber: number;
  readonly interfaceClass: number;
  readonly interfaceSubclass: number;
  readonly interfaceProtocol: number;
  readonly name?: string;
  /** Windows and Linux: the system's driver for the interface; on Windows only `"WinUSB"` lets the app claim it. */
  readonly driver?: string;
}

/** A USB device "permissions.usb" allows. Hubs and security keys are never among them. */
export interface UsbDeviceInfo {
  /** Stays the same while the device is plugged in. */
  readonly id: string;
  readonly vendorId: number;
  readonly productId: number;
  readonly deviceClass: number;
  readonly deviceSubclass: number;
  readonly deviceProtocol: number;
  /** bcdDevice: `0x0200` is 2.00. */
  readonly deviceVersion: number;
  /** bcdUSB: `0x0210` is USB 2.1. */
  readonly usbVersion: number;
  readonly product?: string;
  readonly manufacturer?: string;
  readonly serialNumber?: string;
  readonly interfaces: readonly UsbInterfaceInfo[];
}

export interface UsbEndpoint {
  /** 1 to 15: what `transferIn()` and `transferOut()` take. */
  readonly endpointNumber: number;
  readonly direction: "in" | "out";
  readonly type: "bulk" | "interrupt" | "isochronous";
  readonly packetSize: number;
}

export interface UsbAlternateInterface {
  readonly alternateSetting: number;
  readonly interfaceClass: number;
  readonly interfaceSubclass: number;
  readonly interfaceProtocol: number;
  readonly endpoints: readonly UsbEndpoint[];
}

export interface UsbInterface {
  readonly interfaceNumber: number;
  readonly alternates: readonly UsbAlternateInterface[];
}

export interface UsbConfiguration {
  readonly configurationValue: number;
  readonly interfaces: readonly UsbInterface[];
}

/** Picks devices among those "permissions.usb" allows; it never allows more. */
export interface UsbFilter {
  vendorId?: number;
  productId?: number;
  serialNumber?: string;
  /** The device's class or the class of one of its interfaces. */
  classCode?: number;
}

/** The setup packet of a control transfer, as WebUSB has it. */
export interface UsbControlSetup {
  requestType: "standard" | "class" | "vendor";
  recipient: "device" | "interface" | "endpoint" | "other";
  request: number;
  value: number;
  index: number;
}

export interface UsbTransferOptions {
  /** Rejects with `ETIMEDOUT` when the transfer has not ended in time; it counts from when the transfer reaches the bus. */
  timeout?: number | TimeSpan;
  /** Rejects with `ECANCELED` (an `AbortError`) when aborted. */
  signal?: AbortSignal;
}

export interface UsbClaimOptions {
  /** Linux: take the interface from the kernel's driver while the app holds it; the driver gets it back on release or close. */
  detachKernelDriver?: boolean;
}

export interface UsbDeviceEvent extends Event {
  readonly device: UsbDeviceInfo;
}

interface UsbDeviceEvents {
  disconnect: Event;
}

/**
 * An open USB device. Transfers go only through interfaces the app has claimed; on one endpoint
 * they go one after another in the order they were made, and endpoints are independent of each
 * other. Closed when collected with no call waiting and no listener.
 */
export interface UsbDevice extends EventTarget {
  readonly info: UsbDeviceInfo;
  /** The configuration the device is in; `null` for a device that is not configured. */
  readonly configuration: UsbConfiguration | null;
  readonly configurations: readonly UsbConfiguration[];
  /**
   * Claims the interface for this app. Rejects with `EFORBIDDEN` for an interface no rule lists, a
   * protected class the rule does not name, a hub, or a HID interface with a keyboard, a pointer or
   * a security key; with `ENOTSUP` on Windows for an interface not bound to WinUSB; with `EBUSY` for
   * one a driver of the system holds.
   */
  claimInterface(interfaceNumber: number, options?: UsbClaimOptions): Promise<void>;
  /** Transfers waiting on its endpoints reject with `ECANCELED`. */
  releaseInterface(interfaceNumber: number): Promise<void>;
  /** Of a claimed interface; transfers waiting on its endpoints reject with `ECANCELED`. */
  selectAlternateInterface(interfaceNumber: number, alternateSetting: number): Promise<void>;
  /**
   * Only to what a claimed interface owns: with recipient `"interface"` the low byte of `index` is a
   * claimed interface, with `"endpoint"` an endpoint of one. The standard requests SET_ADDRESS,
   * SET_DESCRIPTOR, SET_CONFIGURATION, SET_INTERFACE and SET_FEATURE reject with `EFORBIDDEN`.
   */
  controlTransferIn(setup: UsbControlSetup, length: number, options?: UsbTransferOptions): Promise<Uint8Array>;
  controlTransferOut(
    setup: UsbControlSetup,
    data?: BufferSource | NativeBuffer,
    options?: UsbTransferOptions,
  ): Promise<void>;
  /**
   * One arrival of data on a bulk or interrupt endpoint, at most `length` bytes: a short packet ends
   * it. Bytes past `length`, and those that came before a timeout or abort, go to the next
   * `transferIn()` of the endpoint.
   */
  transferIn(endpointNumber: number, length: number, options?: UsbTransferOptions): Promise<Uint8Array>;
  /** Empty data sends a zero-length packet. */
  transferOut(endpointNumber: number, data: BufferSource | NativeBuffer, options?: UsbTransferOptions): Promise<void>;
  /** After a stall (`EPIPE`); it goes after the transfers already waiting on the endpoint. */
  clearHalt(direction: "in" | "out", endpointNumber: number): Promise<void>;
  /** Rejects with `ENOTSUP` on Windows. Elsewhere the device is gone after it; open it again. */
  reset(): Promise<void>;
  /** The device was unplugged or reset: every call after it rejects with `ENODEV`. */
  ondisconnect: ((event: Event) => void) | null;
  /** Calls still waiting reject with `EIO`; claimed interfaces are released; a second close does nothing. */
  close(): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
  addEventListener<K extends keyof UsbDeviceEvents>(
    type: K,
    listener: (event: UsbDeviceEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof UsbDeviceEvents>(
    type: K,
    listener: (event: UsbDeviceEvents[K]) => void,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void;
}

/**
 * Rejects with an `Error` whose `code` says what happened: `"EFORBIDDEN"`, `"ENOENT"`, `"EBUSY"`,
 * `"EACCES"` (on Linux, a udev rule is missing), `"EINVAL"`, `"ENOTSUP"`, `"EMFILE"`, `"ENODEV"`
 * (unplugged), `"ETIMEDOUT"`, `"ECANCELED"`, `"EPIPE"` (the endpoint stalled), `"EIO"`.
 */
export interface UsbError extends Error {
  readonly code: string;
  readonly osError?: number;
}

interface UsbEvents {
  connect: UsbDeviceEvent;
  disconnect: UsbDeviceEvent;
}

/**
 * `connect` and `disconnect` fire for the devices "permissions.usb" allows; the system is watched
 * while something listens, and a reload removes the page's listeners.
 */
export interface Usb extends EventTarget {
  /** Opens a device from `list()` or an event, or the one device a filter picks. */
  open(device: UsbDeviceInfo | UsbFilter): Promise<UsbDevice>;
  /** The USB devices there are that "permissions.usb" allows. */
  list(filter?: UsbFilter): Promise<UsbDeviceInfo[]>;
  onconnect: ((event: UsbDeviceEvent) => void) | null;
  ondisconnect: ((event: UsbDeviceEvent) => void) | null;
  addEventListener<K extends keyof UsbEvents>(
    type: K,
    listener: (event: UsbEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof UsbEvents>(
    type: K,
    listener: (event: UsbEvents[K]) => void,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void;
}

declare const __sk_std: { usb: { usb: Usb } };

export const usb: Usb = __sk_std.usb.usb;
