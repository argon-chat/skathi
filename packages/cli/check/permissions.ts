import type ts from "typescript";
import { allows, opensAnyHost, parseDest, parseRule, type AddressRule } from "../network-rules";
import { rangeOf, type Finding } from "./finding";
import type { TypeScript, Unit } from "./program";

/** A "permissions.fs" path and the platform it is for (`null`: every platform). */
export interface FsEntry {
  path: string;
  os: "windows" | "macos" | "linux" | null;
}

/** `"permissions"` of sk.config.json as the check needs it: names on any platform. */
export interface Allowed {
  ffi: ReadonlySet<string>;
  ffiAddress: boolean;
  process: ReadonlySet<string>;
  /** Entries that find their program on PATH or take any arguments. */
  processWide: readonly string[];
  fsRead: readonly FsEntry[];
  /** Also readable. */
  fsWrite: readonly FsEntry[];
  /** "permissions.serial" rules for every platform: paths and names, and USB devices. */
  serial: readonly (string | { usb: unknown })[];
  /** "permissions.hid" rules. */
  hid: readonly unknown[];
  /** "permissions.usb" rules. */
  usb: readonly unknown[];
  /** "permissions.network.tcp" rules as written. */
  tcp: readonly string[];
}

const FFI = "skathi:ffi";
const PROCESS = "skathi:process";
const SQLITE = "skathi:sqlite";
const FS = "skathi:fs";
const SERIAL = "skathi:serial";
const HID = "skathi:hid";
const USB = "skathi:usb";
const NETWORK = "skathi:network";
/** The exports of `skathi:network` that open sockets; `network` itself needs no permission. */
const SOCKET_CLASSES: ReadonlySet<string> = new Set(["TcpSocket"]);

/** What a protected class of USB interfaces gives the app that claims one. */
const PROTECTED_GIVES: Readonly<Record<string, string>> = {
  "mass-storage": 'reads and writes a disk past "permissions.fs"',
  cdc: 'opens a serial port past "permissions.serial"',
  dfu: "changes the device's firmware",
  hid: 'reads and sends a HID device\'s reports past "permissions.hid"',
  "smart-card": "talks to the card in a reader",
  printer: "prints",
  audio: "records and plays sound",
  video: "reads a camera",
  wireless: "drives a Bluetooth or other radio adapter",
};

/** The protected classes a USB rule names. */
function protectedOf(rule: unknown): string[] {
  if (!rule || typeof rule !== "object") return [];
  const list = (rule as Record<string, unknown>).protectedInterfaces;
  return Array.isArray(list) ? list.filter((c): c is string => typeof c === "string") : [];
}

/** The `fs.*` functions and which of their arguments is a path read or written. */
const FS_CALLS: Readonly<Record<string, readonly ("read" | "write")[]>> = {
  readBytes: ["read"],
  readText: ["read"],
  list: ["read"],
  stat: ["read"],
  exists: ["read"],
  readLink: ["read"],
  realPath: ["read"],
  space: ["read"],
  write: ["write"],
  append: ["write"],
  createDir: ["write"],
  remove: ["write"],
  rename: ["write", "write"],
  copy: ["read", "write"],
};

function fsEntries(list: unknown): FsEntry[] {
  const out: FsEntry[] = [];
  for (const entry of Array.isArray(list) ? (list as unknown[]) : []) {
    if (typeof entry === "string") out.push({ path: entry, os: null });
    else if (entry && typeof entry === "object")
      for (const [os, path] of Object.entries(entry))
        if (typeof path === "string" && (os === "windows" || os === "macos" || os === "linux")) out.push({ path, os });
  }
  return out;
}

/** A path's parts and the platforms it can be a path of; `null` for one that is not absolute. */
function absolute(path: string): { parts: string[]; windows: boolean } | null {
  const windows = /^[A-Za-z]:[\\/]/.test(path) || /^[\\/]{2}[^\\/]/.test(path);
  if (!windows && !path.startsWith("/")) return null;
  const parts = path.split(windows ? /[\\/]+/ : /\/+/).filter((p) => p !== "" && p !== ".");
  const out: string[] = [];
  for (const part of parts) {
    if (part === "..") out.pop();
    else out.push(windows ? part.toLowerCase() : part);
  }
  return { parts: out, windows };
}

function coveredBy(path: string, entries: readonly FsEntry[]): boolean {
  const p = absolute(path);
  if (!p) return true;
  return entries.some((entry) => {
    if (entry.path.startsWith("$")) return false;
    if (entry.os !== null && (entry.os === "windows") !== p.windows) return false;
    const r = absolute(entry.path);
    return (
      !!r && r.windows === p.windows && r.parts.length <= p.parts.length && r.parts.every((x, i) => x === p.parts[i])
    );
  });
}

/** An entry that opens a whole home folder or a whole disk. */
function tooWide(path: string): boolean {
  return /^\$HOME[\\/]?$/.test(path) || /^[A-Za-z]:[\\/]?$/.test(path) || /^\/+$/.test(path);
}

function serialRules(list: unknown): (string | { usb: unknown })[] {
  const out: (string | { usb: unknown })[] = [];
  for (const entry of Array.isArray(list) ? (list as unknown[]) : []) {
    if (typeof entry === "string") out.push(entry);
    else if (entry && typeof entry === "object" && "usb" in entry) out.push({ usb: entry.usb });
    else if (entry && typeof entry === "object")
      for (const rule of Object.values(entry)) if (typeof rule === "string") out.push(rule);
  }
  return out;
}

/** A rule that names no port: `*` over everything under /dev, or over every port name. */
function anyPort(rule: string): boolean {
  return /^(\/dev\/|(\\\\\.\\)?(com)?)?\*+$/i.test(rule);
}

/** The vendor of a USB rule that names nothing else. */
function vendorOnly(usb: unknown): string | undefined {
  if (!usb || typeof usb !== "object") return undefined;
  const vendor = (usb as Record<string, unknown>).vendorId;
  return Object.keys(usb).length === 1 && typeof vendor === "string" ? vendor : undefined;
}

/** The vendor of a HID or USB rule without `productId`: an interface or a usage page is found on any of its products. */
function noProduct(rule: unknown): string | undefined {
  if (!rule || typeof rule !== "object") return undefined;
  const r = rule as Record<string, unknown>;
  return r.productId === undefined && typeof r.vendorId === "string" ? r.vendorId : undefined;
}

function names(list: unknown): Set<string> {
  const out = new Set<string>();
  for (const entry of Array.isArray(list) ? (list as unknown[]) : []) {
    const name = entry && typeof entry === "object" ? (entry as Record<string, unknown>).name : undefined;
    if (typeof name === "string") out.add(name);
  }
  return out;
}

function onPath(path: unknown): boolean {
  if (typeof path === "string") return path.startsWith("$PATH/");
  return !!path && typeof path === "object" && Object.values(path).some(onPath);
}

export function allowedOf(raw: unknown): Allowed {
  const p = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const processWide: string[] = [];
  for (const entry of Array.isArray(p.process) ? (p.process as unknown[]) : []) {
    if (!entry || typeof entry !== "object") continue;
    const e = entry as Record<string, unknown>;
    if (typeof e.name === "string" && (e.args === true || onPath(e.path))) processWide.push(e.name);
  }
  const fs = p.fs && typeof p.fs === "object" ? (p.fs as Record<string, unknown>) : {};
  const network = p.network && typeof p.network === "object" ? (p.network as Record<string, unknown>) : {};
  return {
    ffi: names(p.ffi),
    ffiAddress: p.ffiAddress === true,
    process: names(p.process),
    processWide,
    fsRead: fsEntries(fs.read),
    fsWrite: fsEntries(fs.write),
    serial: serialRules(p.serial),
    hid: Array.isArray(p.hid) ? (p.hid as unknown[]) : [],
    usb: Array.isArray(p.usb) ? (p.usb as unknown[]) : [],
    tcp: Array.isArray(network.tcp) ? network.tcp.filter((r): r is string => typeof r === "string") : [],
  };
}

interface Module {
  name:
    typeof FFI | typeof PROCESS | typeof FS | typeof SQLITE | typeof SERIAL | typeof HID | typeof USB | typeof NETWORK;
  imports: ts.Expression[];
  /** Local names of the export whose calls take the checked name. */
  bindings: Set<ts.Node>;
  namespaces: Set<ts.Node>;
  calls: ts.CallExpression[];
}

export class PermissionRules {
  /** SK6009 is about the config, so it is reported once, at the first import of `skathi:fs`. */
  private wideReported = false;
  /** SK6010 and SK6011 likewise, at the first import of `skathi:serial`. */
  private anyPortReported = false;
  /** SK6011 for "permissions.hid", at the first import of `skathi:hid`. */
  private hidVendorReported = false;
  /** SK6011 and SK6012 for "permissions.usb", at the first import of `skathi:usb`. */
  private usbRulesReported = false;
  /** SK6014, at the first import of a socket class. */
  private anyHostReported = false;

  constructor(
    private readonly typescript: TypeScript,
    private readonly checker: ts.TypeChecker,
    private readonly allowed: Allowed,
  ) {}

  run(unit: Unit, file: ts.SourceFile, out: Finding[]): void {
    const t = this.typescript;
    const report = (code: string, message: string, node: ts.Node, help?: string) =>
      out.push({
        code,
        message,
        file: unit.path,
        range: rangeOf(file, node.getStart(file), node.getEnd()),
        help,
        related: [],
      });

    const modules = new Map<string, Module>(
      [FFI, PROCESS, FS, SQLITE, SERIAL, HID, USB, NETWORK].map((name) => [
        name,
        { name, imports: [], bindings: new Set(), namespaces: new Set(), calls: [] } as Module,
      ]),
    );
    const exported = (m: Module) => (m.name === FFI ? "dlopen" : m.name === PROCESS ? "Process" : "fs");
    for (const statement of file.statements) {
      if (!t.isImportDeclaration(statement) || !t.isStringLiteral(statement.moduleSpecifier)) continue;
      const m = modules.get(statement.moduleSpecifier.text);
      if (!m || statement.importClause?.isTypeOnly) continue;
      const named = statement.importClause?.namedBindings;
      if (m.name === NETWORK) {
        if (named && t.isNamespaceImport(named)) m.namespaces.add(named);
        else if (named)
          for (const element of named.elements)
            if (!element.isTypeOnly && SOCKET_CLASSES.has((element.propertyName ?? element.name).text)) {
              m.bindings.add(element);
              if (!m.imports.length) m.imports.push(statement.moduleSpecifier);
            }
        continue;
      }
      m.imports.push(statement.moduleSpecifier);
      if (named && t.isNamespaceImport(named)) m.namespaces.add(named);
      else if (named)
        for (const element of named.elements)
          if (!element.isTypeOnly && (element.propertyName ?? element.name).text === exported(m))
            m.bindings.add(element);
    }
    const network = modules.get(NETWORK)!;
    const visit = (node: ts.Node): void => {
      if (t.isCallExpression(node)) {
        const spec = node.arguments[0];
        if (node.expression.kind === t.SyntaxKind.ImportKeyword && spec && t.isStringLiteralLike(spec)) {
          if (spec.text !== NETWORK || this.mayTakeSocket(node)) modules.get(spec.text)?.imports.push(spec);
        } else {
          const ffi = modules.get(FFI)!;
          const process = modules.get(PROCESS)!;
          const fs = modules.get(FS)!;
          if (this.isDlopen(node.expression, ffi)) ffi.calls.push(node);
          else if (this.isSpawn(node.expression, process)) process.calls.push(node);
          else if (this.isFsCall(node.expression, fs)) fs.calls.push(node);
          else if (this.isConnect(node.expression, network)) network.calls.push(node);
        }
      } else if (
        t.isPropertyAccessExpression(node) &&
        SOCKET_CLASSES.has(node.name.text) &&
        !network.imports.length &&
        this.declared(node.expression, network.namespaces)
      ) {
        network.imports.push(node);
      }
      t.forEachChild(node, visit);
    };
    visit(file);

    const ffi = modules.get(FFI)!;
    const ffiFirst = ffi.imports[0];
    if (ffiFirst) {
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports \`${FFI}\`: it calls native libraries with this app's permissions`,
          ffiFirst,
        );
      if (!this.allowed.ffi.size && !this.allowed.ffiAddress) {
        report(
          "SK6001",
          `\`${FFI}\` is imported, but sk.config.json has no "permissions.ffi": every dlopen() throws`,
          ffiFirst,
        );
      } else {
        this.names(
          ffi.calls,
          this.allowed.ffi,
          report,
          (value, known) => [
            `\`dlopen(${JSON.stringify(value)})\`: sk.config.json "permissions.ffi" has no entry named ${JSON.stringify(value)}, so the call throws NotAllowedError`,
            `Add { "name": ${JSON.stringify(value)}, "path": "$APP/…" or "$SYSTEM/…" } to "permissions.ffi"${known ? `, or use a listed name: ${known}` : ""}.`,
          ],
          "the library name given to `dlopen()` is not a literal, so it cannot be checked",
        );
      }
    }

    const fs = modules.get(FS)!;
    for (const name of [FS, SQLITE]) {
      const fsFirst = modules.get(name)!.imports[0];
      if (!fsFirst) continue;
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports \`${name}\`: it reads and writes files with this app's permissions`,
          fsFirst,
        );
      if (!this.wideReported) {
        this.wideReported = true;
        for (const entry of [...this.allowed.fsRead, ...this.allowed.fsWrite])
          if (tooWide(entry.path))
            report(
              "SK6009",
              `"permissions.fs" entry ${JSON.stringify(entry.path)} opens ${entry.path.startsWith("$") ? "the whole home folder" : "a whole disk"}`,
              fsFirst,
            );
      }
      if (name === FS) this.fsPaths(fs.calls, report);
    }

    const serialFirst = modules.get(SERIAL)!.imports[0];
    if (serialFirst) {
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports \`${SERIAL}\`: it opens serial ports with this app's permissions`,
          serialFirst,
        );
      if (!this.allowed.serial.length) {
        report(
          "SK6001",
          `\`${SERIAL}\` is imported, but sk.config.json has no "permissions.serial": every serial.open() rejects`,
          serialFirst,
        );
      } else if (!this.anyPortReported) {
        this.anyPortReported = true;
        const any = this.allowed.serial.find((rule) => typeof rule === "string" && anyPort(rule));
        if (any !== undefined)
          report(
            "SK6010",
            `"permissions.serial" entry ${JSON.stringify(any)} lets the app open any serial port`,
            serialFirst,
          );
        for (const rule of this.allowed.serial) {
          const vendor = typeof rule === "string" ? undefined : vendorOnly(rule.usb);
          if (vendor !== undefined)
            report(
              "SK6011",
              `"permissions.serial" USB rule for vendor ${JSON.stringify(vendor)} allows every serial port of every device it makes`,
              serialFirst,
            );
        }
      }
    }

    const hidFirst = modules.get(HID)!.imports[0];
    if (hidFirst) {
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports \`${HID}\`: it opens HID devices with this app's permissions`,
          hidFirst,
        );
      if (!this.allowed.hid.length) {
        report(
          "SK6001",
          `\`${HID}\` is imported, but sk.config.json has no "permissions.hid": every hid.open() rejects`,
          hidFirst,
        );
      } else if (!this.hidVendorReported) {
        this.hidVendorReported = true;
        for (const rule of this.allowed.hid) {
          const vendor = noProduct(rule);
          if (vendor !== undefined)
            report(
              "SK6011",
              `"permissions.hid" rule for vendor ${JSON.stringify(vendor)} names no productId, so it allows any HID device that vendor id is on`,
              hidFirst,
            );
        }
      }
    }

    const usbFirst = modules.get(USB)!.imports[0];
    if (usbFirst) {
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports \`${USB}\`: it opens USB devices with this app's permissions`,
          usbFirst,
        );
      if (!this.allowed.usb.length) {
        report(
          "SK6001",
          `\`${USB}\` is imported, but sk.config.json has no "permissions.usb": every usb.open() rejects`,
          usbFirst,
        );
      } else if (!this.usbRulesReported) {
        this.usbRulesReported = true;
        for (const rule of this.allowed.usb) {
          const vendor = noProduct(rule);
          if (vendor !== undefined)
            report(
              "SK6011",
              `"permissions.usb" rule for vendor ${JSON.stringify(vendor)} names no productId, so it allows any USB device that vendor id is on`,
              usbFirst,
            );
          for (const name of protectedOf(rule))
            report(
              "SK6012",
              `"permissions.usb" lets the app claim ${JSON.stringify(name)} interfaces: the app ${PROTECTED_GIVES[name] ?? "takes an interface from the system's driver"}`,
              usbFirst,
            );
        }
      }
    }

    const networkFirst = network.imports[0];
    if (networkFirst) {
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports a socket class of \`${NETWORK}\`: it connects with this app's permissions`,
          networkFirst,
        );
      const rules = this.allowed.tcp.flatMap((rule) => {
        const parsed = parseRule(rule);
        return parsed ? [{ rule, parsed }] : [];
      });
      if (!rules.length) {
        report(
          "SK6001",
          `a socket class of \`${NETWORK}\` is imported, but sk.config.json has no "permissions.network": every TcpSocket.connect() rejects`,
          networkFirst,
        );
      } else {
        if (!this.anyHostReported) {
          this.anyHostReported = true;
          for (const { rule, parsed } of rules)
            if (opensAnyHost(parsed))
              report(
                "SK6014",
                `"permissions.network" rule ${JSON.stringify(rule)} lets the app connect to ${parsed.host.kind === "under" ? `any host under ".${parsed.host.name}"` : "any host"}`,
                networkFirst,
              );
        }
        this.destinations(
          network.calls,
          rules.map((r) => r.parsed),
          report,
        );
      }
    }

    const process = modules.get(PROCESS)!;
    const processFirst = process.imports[0];
    if (processFirst) {
      if (unit.owner)
        report(
          "SK6005",
          `the package \`${unit.owner.name}\` imports \`${PROCESS}\`: it starts programs with this app's permissions`,
          processFirst,
        );
      if (!this.allowed.process.size) {
        report(
          "SK6001",
          `\`${PROCESS}\` is imported, but sk.config.json has no "permissions.process": every Process.spawn() throws`,
          processFirst,
        );
        return;
      }
      for (const name of this.allowed.processWide)
        report(
          "SK6004",
          `"permissions.process" entry ${JSON.stringify(name)} finds its program on PATH or takes any arguments`,
          processFirst,
        );
      this.names(
        process.calls,
        this.allowed.process,
        report,
        (value, known) => [
          `\`Process.spawn(${JSON.stringify(value)})\`: sk.config.json "permissions.process" has no entry named ${JSON.stringify(value)}, so the call throws NotAllowedError`,
          `Add { "name": ${JSON.stringify(value)}, "path": "$APP/…" } to "permissions.process"${known ? `, or use a listed name: ${known}` : ""}.`,
        ],
        "the program given to `Process.spawn()` or `Process.exec()` is not a literal, so it cannot be checked",
        true,
      );
    }
  }

  private names(
    calls: ts.CallExpression[],
    allowed: ReadonlySet<string>,
    report: (code: string, message: string, node: ts.Node, help?: string) => void,
    unlisted: (value: string, known: string) => [string, string],
    notLiteral: string,
    paths = false,
  ): void {
    for (const call of calls) {
      const name = call.arguments[0];
      if (!name) continue;
      const values = this.literals(name);
      if (!values) {
        report("SK6003", notLiteral, name);
        continue;
      }
      for (const value of values) {
        if (allowed.has(value) || (paths && /^([A-Za-z]:)?[\\/]/.test(value))) continue;
        const known = [...allowed].map((n) => JSON.stringify(n)).join(", ");
        const [message, help] = unlisted(value, known);
        report("SK6002", message, name, help);
      }
    }
  }

  /** Literal absolute paths given to `fs.*`, against the literal entries of "permissions.fs". */
  private fsPaths(
    calls: ts.CallExpression[],
    report: (code: string, message: string, node: ts.Node, help?: string) => void,
  ): void {
    const t = this.typescript;
    for (const call of calls) {
      const callee = call.expression as ts.PropertyAccessExpression;
      const method = callee.name.text;
      for (const [i, access] of (FS_CALLS[method] ?? []).entries()) {
        const arg = call.arguments[i];
        if (!arg || t.isSpreadElement(arg)) continue;
        const entries = access === "write" ? this.allowed.fsWrite : [...this.allowed.fsRead, ...this.allowed.fsWrite];
        for (const value of this.literals(arg) ?? []) {
          if (coveredBy(value, entries)) continue;
          report(
            "SK6008",
            `\`fs.${method}(${JSON.stringify(value)})\`: no literal entry of "permissions.fs.${access}" covers this path, so the call rejects with EFORBIDDEN unless a "$HOME"-style entry does`,
            arg,
            `Add the path or a folder above it to "permissions.fs.${access}", or keep the app's files under dirs.data, dirs.config and the other own folders.`,
          );
        }
      }
    }
  }

  /** Literal `host` and `port` given to `TcpSocket.connect({ … })`, against the rules. */
  private destinations(
    calls: ts.CallExpression[],
    rules: AddressRule[],
    report: (code: string, message: string, node: ts.Node, help?: string) => void,
  ): void {
    const t = this.typescript;
    for (const call of calls) {
      const bag = call.arguments[0];
      if (!bag || !t.isObjectLiteralExpression(bag)) continue;
      // A spread or a computed key may replace `host` or `port`.
      if (bag.properties.some((p) => t.isSpreadAssignment(p) || (p.name && t.isComputedPropertyName(p.name)))) continue;
      const member = (name: string): ts.Expression | undefined => {
        let last: ts.Expression | undefined;
        for (const p of bag.properties) {
          if (t.isShorthandPropertyAssignment(p) && p.name.text === name) last = p.name;
          else if (
            t.isPropertyAssignment(p) &&
            (t.isIdentifier(p.name) || t.isStringLiteral(p.name)) &&
            p.name.text === name
          )
            last = p.initializer;
        }
        return last;
      };
      const host = member("host");
      const port = member("port");
      if (!host || !port) continue;
      const hosts = this.literals(host);
      const ports = this.numbers(port);
      if (!hosts || !ports) continue;
      for (const h of hosts) {
        const dest = parseDest(h);
        if (!dest) continue;
        for (const p of ports) {
          if (rules.some((r) => allows(r, dest, p))) continue;
          const written = "ip" in dest && dest.ip.v6 ? `[${h.replace(/^\[|\]$/g, "").replace(/%.*$/, "")}]` : h;
          report(
            "SK6013",
            `\`TcpSocket.connect({ host: ${JSON.stringify(h)}, port: ${p} })\`: no rule of "permissions.network.tcp" covers it, so the call rejects with EFORBIDDEN unless the program the app is embedded in allows it`,
            host,
            `Add "${written}:${p}", or a subnet or a name pattern that covers it, to "permissions.network.tcp".`,
          );
        }
      }
    }
  }

  /** A dynamic import of skathi:network, unless `const { … } = await import(…)` takes no socket class. */
  private mayTakeSocket(call: ts.CallExpression): boolean {
    const t = this.typescript;
    const awaited = call.parent;
    if (!t.isAwaitExpression(awaited) || !t.isVariableDeclaration(awaited.parent)) return true;
    const pattern = awaited.parent.name;
    if (!t.isObjectBindingPattern(pattern)) return true;
    return pattern.elements.some((e) => {
      if (e.dotDotDotToken) return true;
      const key = e.propertyName ?? e.name;
      return !(t.isIdentifier(key) || t.isStringLiteral(key)) || SOCKET_CLASSES.has(key.text);
    });
  }

  /** `TcpSocket.connect(…)`, also as `ns.TcpSocket.connect(…)`. */
  private isConnect(callee: ts.Expression, m: Module): boolean {
    const t = this.typescript;
    if (!t.isPropertyAccessExpression(callee) || callee.name.text !== "connect") return false;
    const target = callee.expression;
    if (t.isIdentifier(target)) return this.declared(target, m.bindings);
    return (
      t.isPropertyAccessExpression(target) &&
      SOCKET_CLASSES.has(target.name.text) &&
      this.declared(target.expression, m.namespaces)
    );
  }

  /** The numbers the expression can be, when the types say exactly which. */
  private numbers(node: ts.Expression): number[] | null {
    const t = this.typescript;
    if (t.isNumericLiteral(node)) return [Number(node.text)];
    const type = this.valueType(node);
    if (!type) return null;
    const parts = type.isUnion() ? type.types : [type];
    const values: number[] = [];
    for (const part of parts) {
      if (!part.isNumberLiteral()) return null;
      values.push(part.value);
    }
    return values.length ? values : null;
  }

  /** `fs.readText(…)` and the rest, also as `ns.fs.readText(…)`. */
  private isFsCall(callee: ts.Expression, m: Module): boolean {
    const t = this.typescript;
    if (!t.isPropertyAccessExpression(callee) || !Object.hasOwn(FS_CALLS, callee.name.text)) return false;
    const target = callee.expression;
    if (t.isIdentifier(target)) return this.declared(target, m.bindings);
    return (
      t.isPropertyAccessExpression(target) &&
      target.name.text === "fs" &&
      this.declared(target.expression, m.namespaces)
    );
  }

  private declared(node: ts.Node, among: Set<ts.Node>): boolean {
    return among.size > 0 && (this.checker.getSymbolAtLocation(node)?.declarations ?? []).some((d) => among.has(d));
  }

  private isDlopen(callee: ts.Expression, m: Module): boolean {
    const t = this.typescript;
    if (t.isIdentifier(callee)) return this.declared(callee, m.bindings);
    return (
      t.isPropertyAccessExpression(callee) &&
      callee.name.text === "dlopen" &&
      this.declared(callee.expression, m.namespaces)
    );
  }

  /** `Process.spawn(…)` or `Process.exec(…)`, also as `ns.Process.spawn(…)`. */
  private isSpawn(callee: ts.Expression, m: Module): boolean {
    const t = this.typescript;
    if (!t.isPropertyAccessExpression(callee) || !["spawn", "exec"].includes(callee.name.text)) return false;
    const target = callee.expression;
    if (t.isIdentifier(target)) return this.declared(target, m.bindings);
    return (
      t.isPropertyAccessExpression(target) &&
      target.name.text === "Process" &&
      this.declared(target.expression, m.namespaces)
    );
  }

  /** The type of the value, the variable's for the name of a shorthand `{ host }`. */
  private valueType(node: ts.Expression): ts.Type | null {
    const t = this.typescript;
    try {
      const parent = node.parent;
      if (t.isShorthandPropertyAssignment(parent) && parent.name === node) {
        const symbol = this.checker.getShorthandAssignmentValueSymbol(parent);
        return symbol ? this.checker.getTypeOfSymbolAtLocation(symbol, node) : null;
      }
      return this.checker.getTypeAtLocation(node);
    } catch {
      return null;
    }
  }

  /** The strings the expression can be, when the types say exactly which. */
  private literals(node: ts.Expression): string[] | null {
    const t = this.typescript;
    if (t.isStringLiteralLike(node)) return [node.text];
    const type = this.valueType(node);
    if (!type) return null;
    const parts = type.isUnion() ? type.types : [type];
    const values: string[] = [];
    for (const part of parts) {
      if (!part.isStringLiteral()) return null;
      values.push(part.value);
    }
    return values.length ? values : null;
  }
}
