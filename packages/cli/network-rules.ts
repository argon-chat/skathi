// "permissions.network" rules and the destinations they are matched against, read as the host reads
// them (crates/sk-app/src/permissions/network.rs and sk-net's Target). Both run the table in
// crates/sk-app/src/permissions/network_rules.json.

export interface Ip {
  v6: boolean;
  value: bigint;
}

export type Dest = { ip: Ip } | { name: string };

export type HostRule =
  | { kind: "any" }
  | { kind: "ip"; ip: Ip }
  | { kind: "net"; ip: Ip; prefix: number }
  | { kind: "name"; name: string }
  | { kind: "under"; name: string };

export interface AddressRule {
  host: HostRule;
  low: number;
  high: number;
}

/** Digits without a leading zero, as the host reads ports and prefixes. */
function decimal(s: string): number | null {
  return /^(0|[1-9][0-9]{0,4})$/.test(s) ? Number(s) : null;
}

function v4(s: string): bigint | null {
  const parts = s.split(".");
  if (parts.length !== 4) return null;
  let value = 0n;
  for (const part of parts) {
    if (!/^(0|[1-9][0-9]{0,2})$/.test(part) || Number(part) > 255) return null;
    value = (value << 8n) | BigInt(part);
  }
  return value;
}

function v6(s: string): bigint | null {
  const halves = s.split("::");
  if (halves.length > 2) return null;
  const groups = (part: string, ipv4: boolean): bigint[] | null => {
    if (part === "") return [];
    const list = part.split(":");
    const out: bigint[] = [];
    for (const [i, g] of list.entries()) {
      if (ipv4 && i === list.length - 1 && g.includes(".")) {
        const four = v4(g);
        if (four === null) return null;
        out.push(four >> 16n, four & 0xffffn);
      } else if (/^[0-9a-fA-F]{1,4}$/.test(g)) out.push(BigInt(`0x${g}`));
      else return null;
    }
    return out;
  };
  const head = groups(halves[0]!, halves.length === 1);
  const tail = halves.length === 2 ? groups(halves[1]!, true) : [];
  if (!head || !tail) return null;
  if (halves.length === 1 ? head.length !== 8 : head.length + tail.length > 7) return null;
  const all = [...head, ...Array<bigint>(8 - head.length - tail.length).fill(0n), ...tail];
  return all.reduce((acc, g) => (acc << 16n) | g, 0n);
}

/** An IPv4-mapped IPv6 address is its IPv4 address. */
function ip6(value: bigint): Ip {
  return value >> 32n === 0xffffn ? { v6: false, value: value & 0xffffffffn } : { v6: true, value };
}

/** Lower case, one trailing dot dropped, LDH labels, and a last label that is not a number. */
export function hostName(s: string): string | null {
  const name = (s.endsWith(".") ? s.slice(0, -1) : s).replace(/[A-Z]/g, (c) => c.toLowerCase());
  if (name === "" || name.length > 253) return null;
  const labels = name.split(".");
  if (!labels.every((l) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(l))) return null;
  const last = labels.at(-1)!;
  return /^[0-9]+$/.test(last) || /^0x[0-9a-f]*$/.test(last) ? null : name;
}

/** What `TcpSocket.connect()` takes as `host`; `null` where it throws TypeError, `0.0.0.0` and `::` too. */
export function parseDest(host: string): Dest | null {
  const bracketed = host.startsWith("[") && host.endsWith("]") ? host.slice(1, -1) : null;
  const body = bracketed ?? host;
  const at = body.indexOf("%");
  const [addr, zone] = at < 0 ? [body, null] : [body.slice(0, at), body.slice(at + 1)];
  const six = v6(addr);
  if (six !== null) {
    const ip = ip6(six);
    return ip.value !== 0n && (zone === null || /^[A-Za-z0-9._-]+$/.test(zone)) ? { ip } : null;
  }
  if (bracketed !== null || zone !== null) return null;
  const four = v4(host);
  if (four !== null) return four === 0n ? null : { ip: { v6: false, value: four } };
  const name = hostName(host);
  return name === null ? null : { name };
}

function net(ip: Ip, prefix: string): HostRule | null {
  const len = decimal(prefix);
  if (len === null || len > (ip.v6 ? 128 : 32)) return null;
  return masked(ip, len) === ip.value ? { kind: "net", ip, prefix: len } : null;
}

function masked(ip: Ip, len: number): bigint {
  const bits = ip.v6 ? 128n : 32n;
  const all = (1n << bits) - 1n;
  return ip.value & ((all << (bits - BigInt(len))) & all);
}

/** A rule of "permissions.network.tcp"; `null` for one the host would ignore. */
export function parseRule(rule: string): AddressRule | null {
  let host: HostRule | null;
  let port: string;
  if (rule.startsWith("[")) {
    const end = rule.indexOf("]:");
    if (end < 0) return null;
    const inside = rule.slice(1, end);
    port = rule.slice(end + 2);
    const slash = inside.indexOf("/");
    const value = v6(slash < 0 ? inside : inside.slice(0, slash));
    if (value === null) return null;
    const ip = ip6(value);
    if (slash < 0) host = { kind: "ip", ip };
    else if (ip.v6) host = net(ip, inside.slice(slash + 1));
    else {
      const len = decimal(inside.slice(slash + 1));
      host = len === null || len < 96 ? null : net(ip, String(len - 96));
    }
  } else {
    const colon = rule.lastIndexOf(":");
    if (colon < 0) return null;
    const h = rule.slice(0, colon);
    port = rule.slice(colon + 1);
    const slash = h.indexOf("/");
    if (h === "*") host = { kind: "any" };
    else if (h.startsWith("*.")) {
      const name = hostName(h.slice(2));
      host = name === null ? null : { kind: "under", name };
    } else if (slash >= 0) {
      const value = v4(h.slice(0, slash));
      host = value === null ? null : net({ v6: false, value }, h.slice(slash + 1));
    } else {
      const value = v4(h);
      const name = value === null ? hostName(h) : null;
      host = value !== null ? { kind: "ip", ip: { v6: false, value } } : name === null ? null : { kind: "name", name };
    }
  }
  if (!host) return null;
  if (port === "*") return { host, low: 1, high: 65535 };
  const dash = port.indexOf("-");
  const low = decimal(dash < 0 ? port : port.slice(0, dash));
  const high = decimal(dash < 0 ? port : port.slice(dash + 1));
  if (low === null || high === null || low < 1 || high > 65535 || low > high) return null;
  return { host, low, high };
}

export function allows(rule: AddressRule, dest: Dest, port: number): boolean {
  if (port < rule.low || port > rule.high) return false;
  const h = rule.host;
  if (h.kind === "any") return true;
  if ("ip" in dest) {
    if (h.kind === "ip") return h.ip.v6 === dest.ip.v6 && h.ip.value === dest.ip.value;
    if (h.kind === "net") return h.ip.v6 === dest.ip.v6 && masked(dest.ip, h.prefix) === h.ip.value;
    return false;
  }
  if (h.kind === "name") return h.name === dest.name;
  return h.kind === "under" && dest.name.endsWith(`.${h.name}`) && dest.name.length > h.name.length + 1;
}

/** A rule that lets the app reach any host: `*`, `0.0.0.0/0`, `[::/0]`, or every name under a single label. */
export function opensAnyHost(rule: AddressRule): boolean {
  const h = rule.host;
  return h.kind === "any" || (h.kind === "net" && h.prefix === 0) || (h.kind === "under" && !h.name.includes("."));
}
