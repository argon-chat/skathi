// `sk package` → `<name>-<version>-<arch>-setup.exe`, built with NSIS. The installer itself is in nsis/*.nsi; this
// file checks the options, writes what those scripts are told (payload.nsh and the /D values) and runs makensis
// twice, because the uninstaller has to be signed before the setup that carries it is compressed.

import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { unpack } from "../../effects/redslangc";
import { DEFAULT_REPO } from "../host-fetch";
import { decodePng, icoFile, PNG_ICON_SIZES } from "../icon";
import { readPe } from "../pe";
import { iconAt, iconOnCanvas, iconSources } from "./icons";
import { buildPayload, signedCopies } from "./payload";
import { pinnedFile } from "./pinned";
import type {
  Artifact,
  NsisOptions,
  OptionsContext,
  PackageCheckContext,
  PackageContext,
  PackageFormat,
  Problem,
} from "./types";

export const NSIS_KEYS = [
  "oneClick",
  "perMachine",
  "allowToChangeInstallationDirectory",
  "createDesktopShortcut",
  "createStartMenuShortcut",
  "runAfterFinish",
  "deleteAppDataOnUninstall",
  "license",
  "fileName",
  "makensis",
] as const;

const NSIS_VERSION = "3.13";
const NSIS = {
  what: `NSIS ${NSIS_VERSION}`,
  /** The archive of nsis.sourceforge.io, unchanged. */
  url: `https://github.com/${DEFAULT_REPO}/releases/download/nsis-${NSIS_VERSION}/nsis-${NSIS_VERSION}.zip`,
  sha256: "ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8",
  size: 2363925,
  cache: ["nsis", `nsis-${NSIS_VERSION}.zip`],
  offline: `package.windows.nsis.makensis to the makensis.exe of an installed NSIS ${NSIS_VERSION}`,
};
/** The documentation and the examples are most of the archive. */
const NSIS_PARTS = /^(makensis\.exe$|(Bin|Contrib|Include|Plugins|Stubs)\/)/;

const SCRIPTS = join(import.meta.dir, "nsis");
const UNINSTALLER = "uninstall.exe";
const MACHINES: Readonly<Record<number, string>> = { 0x8664: "x64", 0xaa64: "ARM64" };
const FILE_NAME_UNSAFE = /[<>:"/\\|?*\u0000-\u001f]/g;

function parseOptions(raw: Record<string, unknown>, ctx: OptionsContext, problems: Problem[]): NsisOptions {
  const error = (key: string, message: string) =>
    problems.push({
      code: "SK8001",
      severity: "error",
      key: `${ctx.at}.${key}`,
      message: `"${ctx.at}.${key}" ${message}`,
    });
  const flag = (key: string, fallback: boolean): boolean => {
    const v = raw[key];
    if (typeof v === "boolean") return v;
    if (v !== undefined) error(key, "must be true or false");
    return fallback;
  };
  const text = (key: string): string | null => {
    const v = raw[key];
    if (v === undefined || v === null) return null;
    if (typeof v === "string" && v.trim()) return v.trim();
    error(key, "must be a non-empty string");
    return null;
  };
  const path = (key: string) => {
    const v = text(key);
    return v && resolve(ctx.app.appRoot, v);
  };

  const out: NsisOptions = {
    oneClick: flag("oneClick", true),
    perMachine: flag("perMachine", false),
    allowToChangeInstallationDirectory: flag("allowToChangeInstallationDirectory", false),
    createDesktopShortcut: flag("createDesktopShortcut", true),
    createStartMenuShortcut: flag("createStartMenuShortcut", true),
    runAfterFinish: flag("runAfterFinish", true),
    deleteAppDataOnUninstall: flag("deleteAppDataOnUninstall", false),
    license: path("license"),
    fileName: text("fileName"),
    makensis: path("makensis"),
  };
  if (out.fileName && (out.fileName.search(FILE_NAME_UNSAFE) >= 0 || !/\.exe$/i.test(out.fileName))) {
    error("fileName", 'must be a file name ending in ".exe", without a folder');
  }
  if (out.oneClick) {
    const wizard = 'needs "oneClick": false: a one-click setup has no pages';
    if (out.license) error("license", wizard);
    if (out.allowToChangeInstallationDirectory) error("allowToChangeInstallationDirectory", wizard);
  }
  return out;
}

function validate(ctx: PackageCheckContext): Problem[] {
  const o = ctx.config.windows.nsis;
  const at = "package.windows.nsis";
  const problems: Problem[] = [];
  const error = (key: string, message: string) =>
    problems.push({ code: "SK8001", severity: "error", key: `${at}.${key}`, message: `"${at}.${key}": ${message}` });
  if (o.license && !/^\.(txt|rtf)$/i.test(extname(o.license))) {
    error("license", `${o.license} must be a .txt or an .rtf file`);
  } else if (o.license && !existsSync(o.license)) error("license", `${o.license} does not exist`);
  if (o.makensis && !existsSync(o.makensis)) error("makensis", `${o.makensis} does not exist`);
  if (!ctx.config.identity.publisher) {
    problems.push({
      code: "SK8002",
      severity: "warning",
      key: "package.publisher",
      message: 'no "package.publisher": Settings › Apps and the setup\'s properties show none',
    });
  }
  return problems;
}

/** `$` starts a variable everywhere but in the path `File` reads and in the version resource. */
const dollars = (s: string): string => s.replace(/\$/g, "$$$$");
/** For a `/D` value: the scripts put it between backquotes, where `${` and a backquote keep their meaning. */
const quoted = (s: string): string => s.replace(/\{/g, "${U+7B}").replace(/`/g, "$\\`");
const line = (s: string): string => s.replace(/\s+/g, " ").trim();
const text = (s: string): string => quoted(dollars(line(s)));

/** An argument of a payload.nsh macro. It is read twice, which `${` does not survive. */
function argument(s: string): string {
  if (s.includes("${")) throw new Error(`NSIS cannot take ${JSON.stringify(s)}: rename it without "\${"`);
  return `"${s.replace(/"/g, '$\\"')}"`;
}

const windowsPath = (path: string): string => path.replace(/\//g, "\\");

/** The name as a file or folder name. */
function fileNameOf(name: string, fallback: string): string {
  return (
    name
      .replace(FILE_NAME_UNSAFE, "-")
      .replace(/[. ]+$/, "")
      .trim() || fallback
  );
}

/** The id the host posts notifications under (sk-app's notifications/windows.rs). */
function notificationId(id: string): string {
  if (id && id.length <= 128 && !/[\\/\0\p{White_Space}]/u.test(id)) return id;
  return `Skathi.${createHash("sha256").update(id).digest("hex").slice(0, 32)}`;
}

/** sk-storage's `sanitize`: the folder under `%LOCALAPPDATA%` that holds the app's data. */
function dataFolder(name: string): string {
  const cleaned = [...name].map((c) => (/[A-Za-z0-9._-]/.test(c) ? c : "-")).slice(0, 64);
  return cleaned.join("").replace(/^[-.]+|[-.]+$/g, "") || "vue-native-app";
}

interface SetupFile {
  /** Where it goes in the install folder, `/` separated. */
  path: string;
  source: string;
}

interface SetupFileType {
  progId: string;
  name: string;
  extensions: string[];
  /** In the install folder, `/` separated. */
  icon: string;
  /** Whether the app opens the type when nothing else does. */
  claim: boolean;
}

/** payload.nsh: one macro for each list, which runs the macro it is given for every entry. */
function payloadScript(files: readonly SetupFile[], types: readonly SetupFileType[], schemes: string[]): string {
  const folders = new Set<string>();
  for (const { path } of files) {
    for (let at = path.lastIndexOf("/"); at > 0; at = path.lastIndexOf("/", at - 1)) folders.add(path.slice(0, at));
  }
  const macro = (name: string, entries: string[][]) =>
    [
      `!macro ${name} DO`,
      ...entries.map((e) => `  !insertmacro \${DO} ${e.map(argument).join(" ")}`),
      "!macroend",
    ].join("\n");
  return [
    macro(
      "PAYLOAD_FILES",
      files.map((f) => [dollars(windowsPath(f.path)), f.source]),
    ),
    // Subfolders first, as removing them needs.
    macro(
      "PAYLOAD_FOLDERS",
      [...folders].sort((a, b) => b.length - a.length).map((f) => [dollars(windowsPath(f))]),
    ),
    macro(
      "PAYLOAD_PROGRAMS",
      files.filter((f) => /\.exe$/i.test(f.path)).map((f) => [dollars(windowsPath(f.path))]),
    ),
    macro(
      "FILE_TYPES",
      types.map((t) => [t.progId, dollars(t.name), dollars(windowsPath(t.icon))]),
    ),
    macro(
      "FILE_EXTENSIONS",
      types.flatMap((t) => t.extensions.map((e) => [`.${e}`, t.progId, t.claim ? "1" : "0"])),
    ),
    macro(
      "URL_SCHEMES",
      schemes.map((s) => [s]),
    ),
    "",
  ].join("\n");
}

function icon(paths: readonly string[]): Uint8Array | null {
  if (paths.length === 1 && /\.ico$/i.test(paths[0]!)) return new Uint8Array(readFileSync(paths[0]!));
  const sources = iconSources(paths);
  if (!sources.length) return null;
  return icoFile(
    PNG_ICON_SIZES.map((size) => ({
      width: size,
      height: size,
      bitCount: 32,
      planes: 1,
      colorCount: 0,
      data: iconAt(sources, size)!,
    })),
  );
}

/** The icon on white as a 24-bit BMP, the only kind of picture the wizard's last page takes. */
function finishBitmap(paths: readonly string[]): Uint8Array | null {
  const [width, height] = [328, 628];
  const png = iconOnCanvas(iconSources(paths), 192, width, height);
  if (!png) return null;
  const { data } = decodePng(png);
  const stride = (width * 3 + 3) & ~3;
  const out = new Uint8Array(54 + stride * height);
  const dv = new DataView(out.buffer);
  out.set([0x42, 0x4d]);
  dv.setUint32(2, out.length, true);
  dv.setUint32(10, 54, true);
  dv.setUint32(14, 40, true);
  dv.setInt32(18, width, true);
  dv.setInt32(22, height, true);
  dv.setUint16(26, 1, true);
  dv.setUint16(28, 24, true);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const from = (y * width + x) * 4;
      const to = 54 + (height - 1 - y) * stride + x * 3;
      const alpha = data[from + 3]! / 255;
      for (let c = 0; c < 3; c++) out[to + c] = Math.round(data[from + 2 - c]! * alpha + 255 * (1 - alpha));
    }
  }
  return out;
}

/** The license as the wizard reads it: a text needs a byte order mark and CRLF. */
function licenseFile(path: string, work: string): string {
  if (/\.rtf$/i.test(path)) return path;
  const bytes = readFileSync(path);
  const utf16 = bytes[0] === 0xff && bytes[1] === 0xfe;
  const content = utf16 ? bytes.subarray(2).toString("utf16le") : bytes.toString("utf8").replace(/^\ufeff/, "");
  const out = join(work, "license.txt");
  writeFileSync(out, `\ufeff${content.replace(/\r?\n/g, "\r\n")}`);
  return out;
}

async function compiler(o: NsisOptions, work: string, log: PackageContext["log"]): Promise<string> {
  if (o.makensis) return o.makensis;
  const root = join(work, "nsis");
  for (const { name, data } of unpack(await pinnedFile(NSIS, log), "nsis.zip")) {
    if (!NSIS_PARTS.test(name)) continue;
    const path = join(root, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, data);
  }
  return join(root, "makensis.exe");
}

async function compile(makensis: string, script: string, work: string, defines: Record<string, string>): Promise<void> {
  // An installed NSIS points these at itself.
  const { NSISDIR: _dir, NSISCONFDIR: _conf, ...env } = process.env;
  const p = Bun.spawn(
    [
      makensis,
      "/V2",
      "/NOCONFIG",
      "/NOCD",
      "/INPUTCHARSET",
      "UTF8",
      ...Object.entries(defines).map(([name, value]) => `/D${name}=${value}`),
      join(SCRIPTS, script),
    ],
    { cwd: work, env, stdout: "pipe", stderr: "pipe", windowsHide: true },
  );
  const [out, err, code] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
  if (code !== 0)
    throw new Error(`makensis failed on ${script} (exit ${code}):\n${`${out}\n${err}`.trim().slice(-4000)}`);
}

async function write(ctx: PackageContext): Promise<Artifact[]> {
  const { app, config } = ctx;
  const { identity } = config;
  const o = config.windows.nsis;
  const { exe, files } = buildPayload(ctx);
  const arch = MACHINES[readPe(ctx.exe).machine];
  if (!arch) throw new Error(`${ctx.exe} is neither an x64 nor an ARM64 program`);
  const taken = files.find((f) => f.toLowerCase() === UNINSTALLER || f.toLowerCase().startsWith("file-types/"));
  if (taken) throw new Error(`${join(ctx.buildDir, taken)}: the name is reserved for the setup's own files; rename it`);

  const work = join(ctx.workDir, "nsis-build");
  mkdirSync(join(work, "file-types"), { recursive: true });
  const signed = await signedCopies(ctx, files);
  const payload: SetupFile[] = files.map((path) => ({
    path,
    source: signed.get(path) ?? resolve(ctx.buildDir, path),
  }));
  const types = config.fileAssociations.map((f): SetupFileType => {
    const extension = f.extensions[0]!;
    const ico = f.icon && icon([f.icon]);
    const path = ico ? `file-types/${extension}.ico` : exe;
    if (ico) {
      const source = join(work, path);
      writeFileSync(source, ico);
      payload.push({ path, source });
    }
    return {
      progId: `${identity.id}.${extension}`,
      name: f.name.replace(/`/g, "'"),
      extensions: f.extensions,
      icon: path,
      claim: f.role !== "none",
    };
  });
  writeFileSync(
    join(work, "payload.nsh"),
    `\ufeff${payloadScript(
      payload,
      types,
      config.protocols.map((p) => p.scheme),
    )}`,
  );

  const name = fileNameOf(identity.displayName, app.exeName);
  const size = payload.reduce((n, f) => n + statSync(f.source).size, 0);
  const version = identity.version.split(".");
  const defines: Record<string, string> = {
    APP_KEY: identity.id,
    APP_ID: quoted(dollars(app.launch.id)),
    APP_USER_MODEL_ID: quoted(dollars(notificationId(app.launch.id))),
    APP_NAME: text(identity.displayName),
    APP_NAME_ACCEL: text(identity.displayName.replace(/&/g, "&&")),
    APP_FILE_NAME: text(name),
    APP_DATA_FOLDER: dataFolder(app.name),
    APP_DESCRIPTION: text(identity.description.slice(0, 250)),
    APP_PUBLISHER: text(identity.publisher),
    FILE_NAME: quoted(line(identity.displayName)),
    FILE_PUBLISHER: quoted(line(identity.publisher)),
    FILE_COPYRIGHT: quoted(line(identity.copyright)),
    APP_VERSION: identity.version,
    APP_VERSION4: [...version, "0", "0", "0"].slice(0, 4).join("."),
    APP_EXE: quoted(dollars(windowsPath(exe))),
    APP_ARCH: arch,
    APP_SIZE_KB: String(Math.ceil(size / 1024)),
    START_MENU_SHORTCUT: o.createStartMenuShortcut ? "1" : "0",
    DESKTOP_SHORTCUT: o.createDesktopShortcut ? "1" : "0",
  };
  const appIcon = icon(config.icons);
  if (appIcon) {
    writeFileSync(join(work, "app.ico"), appIcon);
    defines.APP_ICON = "app.ico";
  }
  if (!o.oneClick) {
    defines.WIZARD = "1";
    const bitmap = finishBitmap(config.icons);
    if (bitmap) {
      writeFileSync(join(work, "finish.bmp"), bitmap);
      defines.FINISH_BITMAP = "finish.bmp";
    }
    if (o.license) defines.LICENSE_FILE = licenseFile(o.license, work);
    if (o.allowToChangeInstallationDirectory) defines.CHOOSE_FOLDER = "1";
  }
  if (o.perMachine) defines.FOR_ALL = "1";
  if (o.runAfterFinish) defines.RUN_APP = "1";
  if (o.deleteAppDataOnUninstall) defines.DELETE_DATA = "1";

  const makensis = await compiler(o, work, ctx.log);
  await compile(makensis, "uninstall.nsi", work, defines);
  if (ctx.sign) await ctx.sign(join(work, UNINSTALLER), "nsis");

  const fileName = (o.fileName ?? `${name}-${identity.version}-{arch}-setup.exe`).replace("{arch}", arch.toLowerCase());
  const draft = join(work, "installer.exe");
  ctx.log.info(`compressing ${(size / 2 ** 20).toFixed(1)} MiB`);
  await compile(makensis, "setup.nsi", work, defines);
  if (ctx.sign) await ctx.sign(draft, "nsis");
  else ctx.log.warn(`${fileName} is unsigned: Windows warns whoever downloads it. Use sk sign or "windows.sign".`);
  const out = join(ctx.outDir, fileName);
  renameSync(draft, out);
  ctx.log.info(`${fileName}: ${payload.length} files, ${(statSync(out).size / 2 ** 20).toFixed(1)} MiB`);
  return [{ path: out, kind: "installer", format: "nsis", signed: !!ctx.sign }];
}

export const format: PackageFormat<"nsis"> = {
  name: "nsis",
  platform: "windows",
  optIn: true,
  optionKeys: NSIS_KEYS,
  parseOptions,
  validate,
  write,
};
