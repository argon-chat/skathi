import { OK, PART, importLine, os, section, type Module } from "./shared";

const WINDOWS_2004 =
  'Windows needs Windows 10 2004 or later. Before it `online` reads `true`, `internet` reads `"unknown"`, the three flags read `null` and no event fires.';
const MAC =
  'On macOS, `internet` reads `"none"` without a network and `"unknown"` with one: the system has no connectivity check to ask. `roaming` and `overDataLimit` read `null`.';
const LINUX =
  'On Linux, `internet` and `metered` come from NetworkManager; on a system without it they read `"unknown"` and `null`. `roaming` and `overDataLimit` read `null`.';
const PERMISSION =
  'A connection opens only if a rule of [`"permissions.network.tcp"`](/sk-config/#permissions) in sk.config.json covers its host and port. A rule is `host:port`. The host is an IPv4 address, an IPv6 one in brackets (`"[fd00::10]:502"`), a subnet (`"192.168.1.0/24:502"`, `"[fd00::/64]:502"`), a name (`"broker.example.com:8883"`, compared without case and without a final dot), `*.` and a name for every name under it but not the name itself (`"*.plant.local:1883"`), or `*` for any host. The port is a number, a range (`"8000-8099"`) or `*`. A name and an address are different destinations: a rule for a name does not cover the address it resolves to, nor the other way round, as the rules are checked before the name is resolved. A malformed rule is left out and allows nothing; `sk build` and `sk dev` refuse one. The rules are the same under `sk dev`. An app embedded in another program connects where that program allows with `Builder::allow_network(NetworkRule::Tcp(..))`, and the `sockets` feature of the `skathi` crate must be on.';
const NOT_A_SANDBOX =
  '`"permissions.network"` is not a network sandbox. It limits `TcpSocket` and nothing else: `fetch`, `WebSocket` and native modules reach any host. A name rule trusts DNS, so whoever answers for the name decides the address. Its use is to keep an app\'s sockets, and every package in it, to the hosts the app was written for.';
const LIMIT = 256;
const ERRORS =
  'A call rejects with an `Error` whose `name` is the web\'s, `code` Node\'s, and `osError` the system\'s own number when there is one: `"EFORBIDDEN"` (`NotAllowedError`: no rule covers the destination), `"EACCES"` (`NotAllowedError`: the system refused, as a firewall can), `"ENOTFOUND"` and `"EAI_AGAIN"` (the name could not be resolved; the second is worth a retry), `"ECONNREFUSED"`, `"ECONNRESET"`, `"EPIPE"`, `"EHOSTUNREACH"`, `"ENETUNREACH"`, `"EADDRNOTAVAIL"`, `"EIO"` (all `NetworkError`), `"ETIMEDOUT"` (`TimeoutError`), `"EMFILE"` (`QuotaExceededError`), `"ECANCELED"` (`AbortError`), `"ENOTSUP"` (`NotSupportedError`) and `"EINVAL"` (`TypeError`).';
const RELOAD =
  "A reload of the page closes every socket the page opened, and a `connect()` that finishes after it closes its socket and rejects with `ECANCELED`. A socket whose object is collected with no read or write waiting is closed then; `await using` closes one at the end of its block.";

const IN_WORKER: Module = {
  worker: true,
  workerNote:
    "There `network` reads the same state and fires `change`, `online` and `offline` as on the page, and `navigator.connection` is there too. Sockets connect under the same rules, and the ones a worker opened close when it ends.",
};

export const network = section("skathi:network", IN_WORKER, [
  {
    slug: "certificate-pins",
    name: "certificatePins",
    unreleased: true,
    kind: "object",
    summary:
      "Accept only specific leaf certificates for one HTTPS or WSS origin, including a server's own self-signed certificate.",
    platforms: os(OK, OK, OK),
    declaration: ["certificatePins", "CertificatePins"],
    notes: [
      "Use the SHA-256 fingerprint of the full DER leaf certificate. Read it on the server with `openssl x509 -in server.pem -noout -fingerprint -sha256`. Pass the 64 hex digits, with or without the colons between bytes. Either case works.",
      "A pin replaces the platform's chain and hostname checks, including certificate expiry. A matching leaf is enough. A different leaf fails even with a publicly trusted chain. Check the fingerprint independently before adding it. Renewing a certificate changes the pin even if the public key stays the same.",
      "Each origin includes the scheme, host and port. Use a separate pin for `wss://`. Redirects use the destination's rules. Each new request uses the current set of pins and can reuse only a connection made with that set. Pinned requests bypass the HTTP cache. A request with `only-if-cached` fails without dialing. Changing pins leaves open streams and WebSockets alone.",
      "`add` and `remove` return whether the set changed. Add the next certificate before removing the old one. Removing the last pin restores system checks. `list()` returns a snapshot with lowercase hex fingerprints. The app and its workers share the pins until removal or process exit. Store verified pins yourself to restore them on launch.",
      "On refusal, check `certificateFingerprint` and `certificateOrigin` on the app's `fetch` error or WebSocket `error` event. On a pin mismatch these describe the actual peer. When a recognized certificate verification failure leaves no peer certificate, a diagnostic TLS handshake uses the same IP address and port without another DNS lookup or any request. It has at most 500 ms within the remaining connect budget. Its certificate can differ or be unavailable. A failed diagnostic preserves the original error. Never trust a diagnostic automatically.",
      "The Rust embedder has `sk_app::embed::{add_certificate_pin, remove_certificate_pin, certificate_pins}`. C has `skathi_add_certificate_pin`, `skathi_remove_certificate_pin` and `skathi_visit_certificate_pins`. [Isolates](/guides/isolates/#network) receive their own pins through grants.",
    ],
    limitations: [
      "Pins apply to `fetch`, `XMLHttpRequest`, `WebSocket`, `EventSource`, the diagnostics sender and network image loads through `<img>` and CSS `url()`. Only `fetch` and `WebSocket` can trigger a diagnostic handshake. For `skathi:image`, fetch the bytes first.",
      "Direct `<video>` and `<audio>` URLs go to Media Foundation on Windows, AVFoundation on macOS and GStreamer on Linux. Those players and embedded WebViews use their own trust settings. `TcpSocket` has no TLS support.",
    ],
    examples: [
      {
        title: "Use a fingerprint verified on the server",
        lang: "ts",
        code: `import { certificatePins } from "skathi:network";

export async function connect(verifiedFingerprint: string) {
  const origin = "https://192.168.1.20:8443";
  certificatePins.add(origin, verifiedFingerprint);
  return fetch(origin + "/library");
}`,
      },
    ],
    related: ["network", "tls-options"],
    aliases: ["certificate pinning", "self-signed certificate", "CertificatePins"],
  },
  {
    slug: "network",
    name: "network",
    kind: "object",
    summary:
      "Reads what the OS knows about the connection: online, internet reachability, connection type, metered and roaming, with change events.",
    platforms: os(OK, PART, PART),
    declaration: true,
    notes: [
      "`network` is an `EventTarget`. Every property is read synchronously.",
      "`online` is `navigator.onLine`: the OS believes there is a network. A LAN without internet and a captive portal are both online.",
      "`internet` is the operating system's own connectivity check. Skathi sends no probe of its own; an app that needs its server checks its server. See [Internet](/std/internet/).",
      "`type` is the physical connection traffic takes. See [ConnectionType](/std/connection-type/).",
      "`navigator.connection` is the standard view of the same state: its `type` is always `network.type`. See [navigator.connection](/web-platform/navigator-connection/).",
      "`metered` says the connection is billed by use. `metered`, `roaming` and `overDataLimit` are `null` when the OS cannot tell.",
      "On Windows, `metered` is `true` for a fixed or variable-cost connection and `false` for an unrestricted one. `roaming` and `overDataLimit` come from the same system cost hint.",
      "On macOS, `metered` is `true` on a connection the system marks as expensive, such as cellular or a personal hotspot. On Linux it is NetworkManager's metered setting, its guess included.",
      "`online` and `offline` fire together with `window`'s events of the same name. Each is followed by a `change` on `network`.",
      "`change` also fires when `internet`, `metered`, `roaming` or `overDataLimit` changes, and on macOS and Linux when `type` does.",
      "A change towards online is announced after 500 ms and a change towards offline after 1.5 s. A switch between networks that passes through no network inside that time fires neither `offline` nor `online`.",
    ],
    limitations: [MAC, LINUX, WINDOWS_2004],
    examples: [
      {
        title: "Sync less on a metered connection",
        lang: "ts",
        code: `import { network } from "skathi:network";

type SyncPolicy = "wifi-only" | "always";

declare function applyPolicy(policy: SyncPolicy): void;

function syncPolicy(): SyncPolicy {
  return network.metered || network.roaming ? "wifi-only" : "always";
}

applyPolicy(syncPolicy());
network.addEventListener("change", () => applyPolicy(syncPolicy()));`,
      },
      {
        title: "Show an offline banner",
        lang: "vue",
        code: `<script setup lang="ts">
import { onBeforeUnmount, ref } from "vue";
import { network } from "skathi:network";

const online = ref(network.online);
const portal = ref(network.internet === "portal");

function update(): void {
  online.value = network.online;
  portal.value = network.internet === "portal";
}

network.addEventListener("change", update);
onBeforeUnmount(() => network.removeEventListener("change", update));
</script>

<template>
  <p v-if="!online">You are offline. Changes are saved on this computer.</p>
  <p v-else-if="portal">This network asks you to sign in before it gives internet access.</p>
</template>`,
      },
    ],
    edgeCases: [
      'No property throws. A value the OS cannot give reads as `"unknown"` or `null`, so test `metered === true`, not `metered !== false`, when the answer must be certain.',
      "`online: true` does not mean a server is reachable. A request can still fail.",
    ],
    related: ["internet", "connection-type", "os"],
    aliases: [
      "skathi:network",
      "Network",
      "network.online",
      "network.internet",
      "network.type",
      "network.metered",
      "network.roaming",
      "network.overDataLimit",
      "navigator.onLine",
      "offline",
      "online event",
      "change event",
      "metered connection",
      "data saver",
    ],
  },
  {
    slug: "internet",
    name: "Internet",
    kind: "type",
    summary: "The values of `network.internet`: the result of the operating system's own connectivity check.",
    platforms: os(OK, PART, PART),
    declaration: true,
    values: [
      { value: "full", status: OK, note: "The OS reached the internet." },
      { value: "limited", status: OK, note: "A network without internet." },
      { value: "portal", status: OK, note: "A captive portal: the network asks for a sign-in first." },
      { value: "none", status: OK, note: "No network." },
      { value: "unknown", status: OK, note: "The OS cannot tell." },
    ],
    notes: [
      "On Windows the value comes from the system's connectivity check, on Linux from NetworkManager's.",
      "Skathi sends no probe of its own. An app that needs its server checks its server.",
      '`"limited"` and `"portal"` are both online: `network.online` is `true` for them.',
    ],
    limitations: [
      'On macOS the value is `"none"` without a network and `"unknown"` with one: the system has no connectivity check to ask.',
      'On Linux without NetworkManager the value is `"unknown"`.',
      'On Windows before Windows 10 2004 the value is `"unknown"`.',
    ],
    examples: [
      {
        title: "Explain why a request may fail",
        lang: "ts",
        code: `import { network, type Internet } from "skathi:network";

const hints: Record<Internet, string | null> = {
  full: null,
  unknown: null,
  limited: "This network has no internet access.",
  portal: "Sign in to this network in a browser first.",
  none: "There is no network connection.",
};

export function connectionHint(): string | null {
  return hints[network.internet];
}`,
      },
    ],
    related: ["network", "connection-type"],
    aliases: ["network.internet", "captive portal", "connectivity", "reachability", "limited connectivity"],
  },
  {
    slug: "connection-type",
    name: "ConnectionType",
    kind: "type",
    summary: "The values of `network.type`: the physical connection traffic takes.",
    platforms: os(OK, OK, OK),
    declaration: true,
    values: [
      { value: "ethernet", status: OK },
      { value: "wifi", status: OK },
      { value: "cellular", status: OK },
      { value: "other", status: OK, note: "Another kind of adapter, or nothing but virtual adapters." },
      { value: "none", status: OK, note: "No connected adapter has a default gateway." },
      { value: "unknown", status: OK, note: "The OS cannot tell." },
    ],
    notes: [
      "On Windows it is the type of the connected adapter with a default gateway. With several, the one with the lowest route metric wins.",
      'Behind a VPN it is the adapter under the tunnel, and `"other"` only when there is nothing but virtual adapters.',
      "On macOS it is the interface of the system's current network path. On Linux it is the interface of the default route with the lowest metric.",
      "On Windows the first read after a change asks the OS, which takes milliseconds. Later reads return the stored value.",
    ],
    examples: [
      {
        title: "Hold large downloads on cellular",
        lang: "ts",
        code: `import { network } from "skathi:network";

export function canDownloadNow(bytes: number): boolean {
  if (network.type === "cellular" || network.metered === true) return bytes < 5_000_000;
  return network.online;
}`,
      },
    ],
    related: ["network", "internet"],
    aliases: ["network.type", "wifi", "ethernet", "cellular", "VPN", "adapter"],
  },
  {
    slug: "tcp-socket-connect",
    name: "TcpSocket.connect()",
    kind: "function",
    since: "0.11.0",
    summary:
      "Opens a TCP connection to a host and port sk.config.json allows, with the system's resolver and a race between the name's addresses.",
    syntax: `${importLine("skathi:network", "TcpSocket")}

TcpSocket.connect(options: TcpConnectOptions): Promise<TcpSocket>

interface TcpConnectOptions {
  host: string                     // a name or an IP address
  port: number                     // 1 to 65535
  noDelay?: boolean                // default true
  keepAlive?: number | false       // seconds of idle time before the first probe, 1 to 32767; default false
  timeout?: number | TimeSpan      // milliseconds for resolving and connecting; default 30000
  localAddress?: string            // the local IP address to connect from
  signal?: AbortSignal
  tls?: boolean | TlsOptions       // not available yet
}`,
    params: [
      {
        name: "options.host",
        type: "string",
        description:
          'A name (`"broker.example.com"`) or an IP address (`"192.168.1.50"`, `"fe80::1"` or `"[fe80::1]"`, a link-local one with its `%zone`). A string a strict parser reads as an address is one; anything else must be a name of letters, digits, hyphens and dots, so `"127.1"`, `"0x7f.1"` and `"2130706433"` throw `TypeError` instead of reaching the resolver. Write other scripts in punycode.',
      },
      {
        name: "options.timeout",
        type: "number | TimeSpan",
        description:
          "Covers resolving the name and connecting. `0`, or more than 30 days, waits as long as the system does.",
      },
    ],
    returns:
      "A [`TcpSocket`](/std/tcp-socket/) once the connection is made, its `localAddress` and `remoteAddress` filled in.",
    notes: [
      PERMISSION,
      NOT_A_SANDBOX,
      "A name is resolved by the system's resolver, and every address it gives is tried: the first at once, the next 250 ms later or as soon as one fails, IPv6 and IPv4 in turn, as `fetch` does. The first to connect wins.",
      "`noDelay` is on unless set to `false`: with Nagle's algorithm a request and its answer can wait up to 40 ms. `keepAlive` sends probes after that many seconds of silence, so a dead peer is noticed on a connection that is otherwise idle.",
      "`signal` aborts the connection while it is being made; the promise then rejects with `signal.reason`.",
      `At most ${LIMIT} sockets are open at once; the next \`connect()\` rejects with \`EMFILE\`. On Linux and macOS the host raises the process's soft limit of open files to 8192, or to its hard limit when that is lower, the first time a socket opens.`,
      ERRORS,
      '`sk check` reports an import of `TcpSocket` in an app with no `"permissions.network"` as the error SK6001, a literal `host` and `port` no rule covers as the warning SK6013, a rule that opens any host as the warning SK6014, and a package in node_modules that imports it as the warning SK6005. Importing only `network` is not reported.',
    ],
    edgeCases: [
      '`NotAllowedError` with `code` `"EFORBIDDEN"`: no rule covers the host and port. Nothing is resolved or sent.',
      '`NetworkError` with `code` `"ENOTFOUND"`: the name is not in DNS. `"EAI_AGAIN"`: the resolver could not answer now, as often right after a device boots; try again later.',
      '`NetworkError` with `code` `"ECONNREFUSED"`: nothing listens on the port. `"EHOSTUNREACH"`, `"ENETUNREACH"`: no route to the host.',
      '`TimeoutError` with `code` `"ETIMEDOUT"`: `timeout` passed, or the system gave up.',
      '`NetworkError` with `code` `"EADDRNOTAVAIL"`: `localAddress` is not an address of this machine, or the host has no address of its family.',
      '`AbortError` with `code` `"ECANCELED"`: the page reloaded before the connection was made.',
      '`NotSupportedError` with `code` `"ENOTSUP"`: `tls` was given, or the host was built without the `sockets` feature.',
      "`TypeError`: `host` is not an address or a host name, or is `0.0.0.0` or `::`, or an option has the wrong type. `RangeError`: `port` is not a whole number from 1 to 65535, `keepAlive` is not from 1 to 32767, or `timeout` is negative.",
    ],
    examples: [
      {
        title: "Ask a PLC over Modbus TCP",
        lang: "ts",
        note: 'sk.config.json: "permissions": { "network": { "tcp": ["192.168.1.50:502"] } }',
        code: `import { TcpSocket } from "skathi:network";

// Read holding registers 0-9 of unit 1: transaction 1, protocol 0, length 6, unit, function 3, start, count.
const request = Uint8Array.of(0, 1, 0, 0, 0, 6, 1, 3, 0, 0, 0, 10);

await using plc = await TcpSocket.connect({ host: "192.168.1.50", port: 502, timeout: 3000 });
const writer = plc.writable.getWriter();
await writer.write(request);
const { value } = await plc.readable.getReader().read();`,
      },
    ],
    related: ["tcp-socket", "socket-address", "socket-error", "network"],
    aliases: [
      "TCP",
      "socket",
      "net.connect",
      "connect",
      "Modbus TCP",
      "MQTT",
      "Happy Eyeballs",
      "TcpConnectOptions",
      "permissions.network",
      "Builder::allow_network",
    ],
  },
  {
    slug: "tcp-socket",
    name: "TcpSocket",
    kind: "class",
    since: "0.11.0",
    summary: "A TCP connection as a pair of web streams, with half-close, socket options and its two addresses.",
    syntax: `${importLine("skathi:network", "TcpSocket")}

readonly socket.readable: ReadableStream<Uint8Array>
readonly socket.writable: WritableStream<BufferSource | NativeBuffer | string>
readonly socket.localAddress: SocketAddress
readonly socket.remoteAddress: SocketAddress
readonly socket.tls: TlsInfo | null
readonly socket.closed: Promise<void>
socket.setNoDelay(on: boolean): void
socket.setKeepAlive(seconds: number | false): void
socket.startTls(options?: TlsOptions): Promise<void>
socket.close(): Promise<void>
socket[Symbol.asyncDispose](): Promise<void>`,
    notes: [
      "[`TcpSocket.connect()`](/std/tcp-socket-connect/) makes one; `new TcpSocket()` throws.",
      `\`readable\` gives the bytes as they come. The host reads ahead up to 256 KiB per connection, in chunks of up to 64 KiB; past it the host stops reading and TCP holds the sender back. It ends without an error when the peer closes its side. Its \`cancel()\` stops reading: what comes after is discarded, and writing goes on.`,
      "`writable` takes `BufferSource`, `NativeBuffer` or a string, which goes as UTF-8. A write settles once the system has taken all of its bytes, so the next waits in the stream's queue and a slow peer holds the app back by the usual backpressure.",
      "`writable.close()` sends what is queued, then FIN: the peer sees the end of the request while `readable` goes on reading its answer; a write after it rejects with `TypeError`, as on any closed stream. `writable.abort()` is `close()`.",
      "`close()` closes at once: bytes not yet sent are dropped, and a waiting read or write rejects with `ECANCELED`. To send the rest first, close `writable` and wait for it. A second `close()` does nothing.",
      "`closed` settles once the socket is let go of: after `close()`, or when both sides have closed. A connection reset rejects `closed` and both streams with the same error.",
      "`setNoDelay()` and `setKeepAlive()` change the options `connect()` set. `tls` is `null`, and `startTls()` rejects with `ENOTSUP`: TLS is not available in this host yet.",
      "While the window shows, a read or write settles with the next frame, which the host wakes for it; in a hidden or minimised window it settles at once. A protocol of many small requests and answers written in JS is paced by the frame rate there, as a write and its answer each wait for a frame; a tight polling loop belongs in a native module.",
      RELOAD,
    ],
    edgeCases: [
      '`NetworkError` with `code` `"ECONNRESET"`: the peer reset the connection. `"EPIPE"`: a write after the peer went away.',
      '`AbortError` with `code` `"ECANCELED"`: a read or write that waited when `close()` was called or the page reloaded.',
      "`setNoDelay()` and `setKeepAlive()` throw once the socket is closed.",
    ],
    examples: [
      {
        title: "Send a request, close the sending side, read the whole answer",
        lang: "ts",
        code: `import { TcpSocket } from "skathi:network";

await using socket = await TcpSocket.connect({ host: "sensor.plant.local", port: 7000 });
const writer = socket.writable.getWriter();
await writer.write("READ ALL\\n");
await writer.close();
const answer = await new Response(socket.readable).text();`,
      },
    ],
    related: ["tcp-socket-connect", "socket-address", "socket-error"],
    aliases: [
      "readable",
      "writable",
      "half-close",
      "FIN",
      "setNoDelay",
      "setKeepAlive",
      "Nagle",
      "keep-alive",
      "closed",
    ],
  },
  {
    slug: "socket-address",
    name: "SocketAddress",
    kind: "type",
    since: "0.11.0",
    summary: "One end of a connection: the numeric address, the port and the family.",
    declaration: true,
    notes: [
      "`address` is numeric, an IPv6 address without brackets. `localAddress` is the address the system picked unless `connect()` was given one.",
    ],
    related: ["tcp-socket"],
    aliases: ["localAddress", "remoteAddress", "family"],
  },
  {
    slug: "socket-error",
    name: "SocketError",
    kind: "type",
    since: "0.11.0",
    summary:
      "What a socket call rejects with: an `Error` with the web's `name`, Node's `code` and the system's `osError`.",
    declaration: true,
    notes: [ERRORS],
    related: ["tcp-socket-connect", "tcp-socket"],
    aliases: ["ECONNREFUSED", "ENOTFOUND", "EAI_AGAIN", "ETIMEDOUT", "EFORBIDDEN", "osError"],
  },
  {
    slug: "tls-options",
    name: "TlsOptions",
    kind: "type",
    since: "0.11.0",
    summary: "The TLS settings of a connection, and `TlsInfo`, what a TLS connection reports.",
    declaration: ["TlsOptions", "TlsInfo"],
    notes: [
      "TLS is not available in this host yet: `tls` in `TcpSocket.connect()` and `startTls()` reject with `ENOTSUP`, and `socket.tls` is `null`.",
    ],
    related: ["tcp-socket-connect", "tcp-socket"],
    aliases: ["TLS", "SSL", "TlsInfo", "STARTTLS"],
  },
]);
