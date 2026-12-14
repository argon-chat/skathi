// `skathi:network`: what the OS knows about the connection, and client sockets to the hosts
// "permissions.network" allows. The host installs both.

import type { NativeBuffer } from "./memory";
import type { TimeSpan } from "./time";

export type ConnectionType = "ethernet" | "wifi" | "cellular" | "other" | "none" | "unknown";
export type Internet = "full" | "limited" | "portal" | "none" | "unknown";

interface NetworkEvents {
  /** Any property changed; also fired after `online` and `offline`. */
  change: Event;
  online: Event;
  offline: Event;
}

export interface Network extends EventTarget {
  /** `navigator.onLine`: the OS believes there is a network, not that the internet is reachable. */
  readonly online: boolean;
  /** The OS's own connectivity check; Skathi sends no probe of its own. */
  readonly internet: Internet;
  readonly type: ConnectionType;
  /** The connection is billed by use. `null`: the OS cannot tell. */
  readonly metered: boolean | null;
  readonly roaming: boolean | null;
  readonly overDataLimit: boolean | null;
  addEventListener<K extends keyof NetworkEvents>(
    type: K,
    listener: (event: NetworkEvents[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void;
}

declare const __SK_NETWORK__: Network;

export const network: Network = __SK_NETWORK__;

/** One end of a connection. */
export interface SocketAddress {
  /** The numeric address; IPv6 without brackets. */
  readonly address: string;
  readonly port: number;
  readonly family: "ipv4" | "ipv6";
}

export interface TcpConnectOptions {
  /** A name or an IP address; IPv6 with or without brackets, a link-local one with its `%zone`. */
  host: string;
  port: number;
  /** Not available yet: `true` or options reject with `ENOTSUP`. */
  tls?: boolean | TlsOptions;
  /** Turns Nagle's algorithm off. Default `true`. */
  noDelay?: boolean;
  /** Seconds of idle time before the first keep-alive probe, from 1 to 32767. Default `false`. */
  keepAlive?: number | false;
  /** Milliseconds for resolving and connecting together; `0` or more than 30 days waits as long as the system does. Default 30000. */
  timeout?: number | TimeSpan;
  /** The local IP address to connect from. */
  localAddress?: string;
  /** Aborting it rejects the promise with `signal.reason`. */
  signal?: AbortSignal;
}

export interface TlsOptions {
  /** The name for SNI and the check. Default `host`. */
  serverName?: string;
  /** PEM certificates that replace the system's roots. */
  ca?: string | string[];
  /** SHA-256 of the server's certificate, in hex. */
  fingerprint?: string;
  /** PEM client certificate with its chain. */
  cert?: string;
  /** PEM key of `cert`. */
  key?: string;
  alpn?: string[];
}

export interface TlsInfo {
  readonly alpn: string | null;
  /** DER of the server's certificate, without the chain. */
  readonly peerCertificate: Uint8Array;
}

/**
 * Rejects with an `Error` whose `code` says what happened: `"EFORBIDDEN"` (no rule of
 * "permissions.network" covers the destination), `"EACCES"`, `"ENOTFOUND"`, `"EAI_AGAIN"`,
 * `"ECONNREFUSED"`, `"ECONNRESET"`, `"EPIPE"`, `"EHOSTUNREACH"`, `"ENETUNREACH"`, `"EADDRNOTAVAIL"`,
 * `"ETIMEDOUT"`, `"EMFILE"`, `"ECANCELED"`, `"ENOTSUP"`, `"EINVAL"`, `"EIO"`. `osError` is the
 * system's error number, when there is one.
 */
export interface SocketError extends Error {
  readonly code: string;
  readonly osError?: number;
}

/**
 * A TCP connection to a host "permissions.network" allows. Closed when collected with no read or
 * write waiting; `await using` closes it at the end of its block.
 */
export interface TcpSocket {
  /** The bytes as they come; ends when the peer closes its side. */
  readonly readable: ReadableStream<Uint8Array>;
  /** A string goes as UTF-8. `close()` sends FIN once the writes before it are sent; reading goes on. */
  readonly writable: WritableStream<BufferSource | NativeBuffer | string>;
  readonly localAddress: SocketAddress;
  readonly remoteAddress: SocketAddress;
  /** `null`: TLS is not available yet. */
  readonly tls: TlsInfo | null;
  /** Settles once the socket is let go of: after `close()` or once both sides closed; rejects when the connection broke. */
  readonly closed: Promise<void>;
  setNoDelay(on: boolean): void;
  setKeepAlive(seconds: number | false): void;
  /** Not available yet: rejects with `ENOTSUP`. */
  startTls(options?: TlsOptions): Promise<void>;
  /** Closes at once: unsent bytes are dropped, waiting reads and writes reject with `ECANCELED`. */
  close(): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
}

export interface TcpSocketConstructor {
  readonly prototype: TcpSocket;
  connect(options: TcpConnectOptions): Promise<TcpSocket>;
}

export interface CertificatePins {
  /** Accept this leaf fingerprint for the exact HTTPS or WSS origin. Returns true if added. */
  add(origin: string, fingerprint: string): boolean;
  remove(origin: string, fingerprint: string): boolean;
  list(): { origin: string; fingerprint: string }[];
}

declare const __sk_std: { network: { TcpSocket: TcpSocketConstructor; certificatePins: CertificatePins } };
export const certificatePins: CertificatePins = __sk_std.network.certificatePins;

export const TcpSocket: TcpSocketConstructor = __sk_std.network.TcpSocket;
