#!/usr/bin/env bun
// sk — create, develop and package a Skathi app for Windows, macOS or Linux, without a
// Rust toolchain. Every command and option is declared once here; help.ts lays the help out.

import { spawn } from "node:child_process";
import { statSync } from "node:fs";
import { resolve } from "node:path";
import {
  Command,
  CommanderError,
  Option,
  type CommandUnknownOpts,
  type OptionValues,
} from "@commander-js/extra-typings";
import { aotFlags } from "./aot-build";
import { signWindowsFiles, type WindowsSigningOptions } from "./windows-signing";
import { buildApp, summary } from "./build-app";
import {
  ConfigError,
  EDITIONS,
  isEdition,
  miniVariant,
  parseVariant,
  PARTS_NOT_SELECTABLE,
  platformVariants,
  variantList,
  VARIANTS,
  type Edition,
  type Variant,
} from "./config";
import { createCommand } from "./create";
import { dev, devHost } from "./dev";
import { helpFormat, section } from "./help";
import {
  addHost,
  BUN_RANGE,
  buildHost,
  CLI_VERSION,
  DEV_HOST,
  HostError,
  hostInfo,
  requireCheckoutBuild,
  resolveHost,
} from "./host";
import { fetchHost } from "./host-fetch";
import {
  defaultPayloadPath,
  formatInfo,
  formatView,
  infoJson,
  loadPayload,
  payloadMismatches,
  viewJson,
} from "./payload-info";
import { currentPlatform, parsePlatform, type Platform } from "./platform";
import { colorEnabled, lineProgress, logTo, paint, progressFor, unicodeTerminal } from "./term";
import type { Frame } from "./term-table";
import { PIN } from "../effects/redslangc";
import { cacheRoots, formatInventory, formatPrune, inventory, needed, prune } from "./workload-cache";

interface Run {
  /** What follows `--`: the app's own arguments for `sk run`. */
  rest: string[];
  color: boolean | undefined;
  code: number;
  /** The command being parsed, for usage errors. */
  at: string;
}

const track = (run: Run) => (_: CommandUnknownOpts, sub: CommandUnknownOpts) => {
  run.at = `${run.at} ${sub.name()}`;
};

const payloadFrame = (run: Run): Frame => ({
  paint: paint(colorEnabled(process.stdout, run.color)),
  unicode: unicodeTerminal(),
  width: process.stdout.isTTY ? process.stdout.columns : undefined,
});

/** `--color` / `--no-color` anywhere on the line, read before parsing so usage errors are coloured too. */
export const colorArg = (args: string[]): boolean | undefined =>
  args.includes("--no-color") ? false : args.includes("--color") ? true : undefined;

const INSTALLABLE: readonly Variant[] = [...platformVariants(currentPlatform()), DEV_HOST];
const BY_DEFAULT = (variants: readonly Variant[]) => variants.filter((v) => !miniVariant(v));

function installable(v: string): Variant {
  const name = v.trim();
  if (INSTALLABLE.includes(name)) return name;
  throw new ConfigError(`${JSON.stringify(v)} is not a workload variant — ${INSTALLABLE.join(", ")}`);
}

function editionOption(v: string | undefined): Edition | undefined {
  if (v === undefined || isEdition(v)) return v;
  throw new ConfigError(`--edition: ${JSON.stringify(v)} is not an edition — ${EDITIONS.join(", ")}`);
}

function refuseParts(o: { without?: unknown; features?: unknown }): void {
  if (o.without !== undefined) throw new ConfigError(`--without: ${PARTS_NOT_SELECTABLE}`);
  if (o.features !== undefined) throw new ConfigError(`--features: ${PARTS_NOT_SELECTABLE}`);
}

const hidden = <Flags extends string>(flags: Flags) => new Option(flags).hideHelp();

/** Only a published app is trimmed. */
const trimOption = (mode: string) =>
  mode === "publish"
    ? new Option(
        "--trim",
        "Experimental: cut WebGPU, Web Audio and Lottie out of the exe when the app does not use them (Windows x64)",
      )
    : hidden("--trim");

const collect = (value: string, all: string[]) => [...all, value];

function signingOptions<A extends unknown[], O extends OptionValues, G extends OptionValues>(cmd: Command<A, O, G>) {
  return cmd
    .optionsGroup("Windows signing")
    .option("--pfx <file>", "Sign with a local PKCS#12 certificate and private key")
    .option("--pfx-password-env <name>", "Read the PFX password from this variable (default: SK_SIGN_PFX_PASSWORD)")
    .option("--thumbprint <sha1>", "Select a certificate in the Windows personal store by thumbprint")
    .option("--store-location <location>", "CurrentUser (default) or LocalMachine")
    .option("--timestamp-url <url>", "RFC 3161 timestamp server (SIGN_TR, default: DigiCert)")
    .optionsGroup("Azure Key Vault")
    .option("--powershell-vault", "Read the five SIGN_* credentials using PowerShell SecretManagement")
    .option("--kvu <url>", "Vault URL (SIGN_KVU)")
    .option("--kvc <name>", "Signing certificate name (SIGN_KVC)")
    .option("--kvi <id>", "Application client ID (SIGN_KVI)")
    .option("--kvs <secret>", "Client secret (SIGN_KVS)")
    .option("--kvt <id>", "Microsoft Entra tenant ID (SIGN_KVT)")
    .optionsGroup("Options");
}

function signingSelection(
  platform: Platform,
  sign: string | false | undefined,
  options: WindowsSigningOptions,
): WindowsSigningOptions | undefined {
  const { kvu, kvc, kvi, kvs, kvt, powershellVault, timestampUrl, pfx, pfxPasswordEnv, thumbprint, storeLocation } =
    options;
  const signing = {
    kvu,
    kvc,
    kvi,
    kvs,
    kvt,
    powershellVault,
    timestampUrl,
    pfx,
    pfxPasswordEnv,
    thumbprint,
    storeLocation,
  };
  const explicit = Object.values(signing).some((value) => value !== undefined);
  if (explicit && sign === false) throw new ConfigError("--no-sign conflicts with Windows signing options.");
  if (platform !== "windows") {
    if (explicit) throw new ConfigError("Authenticode signing requires a Windows target.");
    return undefined;
  }
  if (sign === false) return { enabled: false };
  const provider = sign === "azure" ? "azure-key-vault" : sign;
  if (provider !== undefined && provider !== "azure-key-vault" && provider !== "pfx" && provider !== "windows-store")
    throw new ConfigError("For Windows, use --sign azure, pfx or windows-store, or --no-sign.");
  return provider || explicit ? { ...signing, provider, enabled: true } : undefined;
}

/** The options of `names` given on the line, for pairs that contradict each other. */
function given(cmd: CommandUnknownOpts, ...names: string[]): Set<string> {
  const seen = new Set<string>();
  for (const name of names) cmd.on(`option:${name}`, () => seen.add(name));
  return seen;
}

/** Usage errors of `sk check` and `sk explain` exit 2, as their reports do. */
const exitWith =
  (code: number) =>
  (e: CommanderError): never => {
    throw e.exitCode === 0 ? e : new CommanderError(code, e.code, e.message);
  };

const BUILD_MODES = {
  build: {
    summary: "Debug build: devtools on, not minified",
    about: "A debug build in <app>/dist/debug: devtools (F12) on, the bundle not minified.",
  },
  publish: {
    summary: "Release build to ship",
    about:
      'The release build in <app>/dist/release: minified, devtools only with "publishDevtools": true in sk.config.json.',
  },
  run: {
    summary: "Build, then start the app",
    about: "sk build, then start the app with its output in this terminal. Arguments after -- go to the app.",
  },
} as const;

const CHECK_EXIT_CODES: [string, string][] = [
  ["0", "Clean"],
  ["1", "Errors (or warnings with --deny-warnings)"],
  ["2", "Bad usage or config, or the check failed"],
];

const RENAMED: Record<string, string> = { fetch: "install", path: "path", info: "info", add: "add", build: "build" };

function pruneCommand(parent: CommandUnknownOpts, run: Run) {
  return new Command("prune")
    .copyInheritedSettings(parent)
    .summary("Remove cached workloads this sk does not use")
    .description(
      `Remove what sk ${CLI_VERSION} does not need: other versions' workloads and sk-aot, redslangc builds other than ${PIN.version}, incomplete downloads, ` +
        "native images expanded by earlier versions and old toolchains.",
    )
    .option("--dry-run", "Show what would go, remove nothing")
    .option("--keep <version>", "Keep this version's workloads too; repeatable", collect, [])
    .option("--all", "Remove this version's workloads as well")
    .action((o) => {
      const roots = cacheRoots();
      const options = { current: CLI_VERSION, keep: o.keep, all: o.all === true, dryRun: o.dryRun === true, roots };
      const result = prune(inventory(roots), options);
      console.log(formatPrune(result, options, colorEnabled(process.stdout, run.color)));
    });
}

export function cli(run: Run): Command {
  const outColor = colorEnabled(process.stdout, run.color);
  const errColor = colorEnabled(process.stderr, run.color);
  const p = paint(outColor);
  const program = new Command("sk")
    .description("Skathi apps for Windows, macOS and Linux")
    .version(CLI_VERSION, "-v, --version", "Print the version")
    .addHelpOption(hidden("-h, --help"))
    .option("--no-color", "Plain output (--color forces colour)")
    .addOption(hidden("--color"))
    .configureHelp(helpFormat(outColor || errColor))
    .configureOutput({
      writeOut: (s) => process.stdout.write(s),
      writeErr: (s) => process.stderr.write(s),
      outputError: () => {},
      getOutHasColors: () => outColor,
      getErrHasColors: () => errColor,
    })
    .showSuggestionAfterError()
    .exitOverride()
    .hook("preSubcommand", track(run))
    .addHelpText(
      "after",
      () => `\n${p.dim("Run sk <command> --help for its options. [app] is a directory (default: .).")}`,
    );

  program
    .command("create")
    .summary("Start a new app")
    .description("Start a new app. In a terminal it asks for whatever the options leave open.")
    .argument("[dir]")
    .option("--name <name>", "The app's name (default: the directory's)")
    .option(
      "--template <name>",
      "showcase (every feature), minimal (Vue or Svelte), player (Svelte music player), weather (Vue weather app), draw (Vue pen canvas on WebGPU), chip8 (Vue CHIP-8 emulator), sequencer (Svelte drum machine), rv32 (Vue RISC-V emulator running the Doom engine), git (Vue git client) or fluidsim (Vue 3D fluid sandbox on the GPU)",
    )
    .option("--framework <name>", "vue or svelte, for minimal (default: vue)")
    .option("--os <list>", "What to package for: windows, macos, linux")
    .option("--devtools", "Keep devtools (F12) in published builds")
    .addOption(hidden("--no-devtools"))
    .option(
      "--agents <kind>",
      "Files for coding agents: skills (AGENTS.md and skills), instructions (AGENTS.md only) or none (default: skills)",
    )
    .option("--pm <name>", "bun, npm, pnpm or yarn")
    .option("-y, --yes", "Ask nothing, take the defaults")
    .addOption(hidden("--without [parts]"))
    .addOption(hidden("--features [parts]"))
    .action(async (dir, o) => {
      refuseParts(o);
      run.code = await createCommand(dir, {
        name: o.name,
        template: o.template,
        framework: o.framework,
        os: o.os,
        devtools: o.devtools,
        agents: o.agents,
        pm: o.pm,
        yes: o.yes === true,
        color: run.color,
      });
    });

  program
    .command("dev")
    .summary("Run the app with hot reload")
    .description(
      "Run the app with hot reload: edits to .vue, .ts and .css apply without a restart; an edit to a shaders/*.slang effect recompiles it and reloads it in the running app.",
    )
    .argument("[app]")
    .option("--exe <workload>", "Run this dev workload instead of the cached one")
    .option("--shader-compiler <exe>", "Compile effect shaders with this redslangc (or SK_REDSLANGC)")
    .action(async (app, o) => {
      run.code = await dev(app ?? ".", { exe: o.exe, shaderCompiler: o.shaderCompiler, color: run.color });
    });

  program
    .command("types")
    .summary("Types for the native modules of an embedding program")
    .description(
      "Writes src/native-modules.d.ts using declarations from a .NET host or a Rust embedder, and the tags of its elements to src/native-elements.json. `sk dev --exe <program>` writes both too.",
    )
    .argument("[app]")
    .requiredOption("--exe <program>", "The embedding program")
    .action(async (app, o) => {
      const { typesCommand } = await import("./types");
      run.code = typesCommand(app ?? ".", o.exe);
    });

  for (const [mode, text] of Object.entries(BUILD_MODES)) {
    const cmd = signingOptions(
      program
        .command(mode)
        .summary(text.summary)
        .description(text.about)
        .argument("[app]")
        .option("--platform <os>", "windows, macos or linux (default: this OS)")
        .option("--out <dir>", "Output directory (default: <app>/dist/debug or dist/release)")
        .option("--define <K=V>", "A Vite-style define; repeatable", collect, [])
        .option("--config <path>", "An sk.config.json outside the app")
        .option("--sign <identity>", "Windows: azure, pfx or windows-store. macOS: codesign identity (- for ad hoc)")
        .option("--no-sign", "Leave the build unsigned")
        .option("--console", "Windows: keep the console window")
        .option("--aot", "Compile for Mini without JavaScriptCore (Windows x64, Linux x64 or macOS arm64 desktop)")
        .option("--no-aot", "Use JavaScriptCore even when the app enables AOT")
        .addOption(hidden("--mini"))
        .addOption(trimOption(mode))
        .addOption(hidden("--no-trim"))
        .option("--json", "Print the result as JSON")
        .optionsGroup("Advanced")
        .option("--workload <exe>", "Target this workload when stamping an executable or building a standalone payload")
        .option("--payload-only", "Write app.skpk and any sidecars to dist/<mode>/.sk without stamping an executable")
        .option("--aot-inputs", "Keep the typed sources for a later AOT compile")
        .option("--aot-compiler <exe>", "Compile native images with this sk-aot binary (or SK_AOT_COMPILER)")
        .option("--shader-compiler <exe>", "Compile effect shaders with this redslangc (or SK_REDSLANGC)")
        .option("--prebuilt-effects <dir>", "Use verified effect binaries from a build on the target OS")
        .addOption(hidden("--host <exe>"))
        .addOption(hidden("--variant <name>"))
        .addOption(hidden("--allow-workload-mismatch"))
        .addOption(hidden("--allow-host-mismatch"))
        .addOption(hidden("--without [parts]"))
        .addOption(hidden("--features [parts]")),
    );
    const seen = given(cmd, "aot", "no-aot", "sign", "no-sign", "trim", "no-trim");
    cmd.action(async (app, o) => {
      refuseParts(o);
      const platform = o.platform === undefined ? undefined : parsePlatform(o.platform);
      if (mode === "run" && platform && platform !== currentPlatform()) {
        throw new ConfigError(
          `sk run starts the app here; a ${platform} build cannot run on ${process.platform} — use sk build`,
        );
      }
      if (seen.has("sign") && seen.has("no-sign")) throw new ConfigError("--sign and --no-sign contradict each other");
      const sign = typeof o.sign === "string" ? o.sign.trim() : o.sign === false ? false : undefined;
      if (sign === "") throw new ConfigError("--sign needs a signing identity");
      const aot = aotFlags({
        aot: seen.has("aot") || o.mini === true,
        "no-aot": seen.has("no-aot"),
        ...(o.aotCompiler !== undefined && { "aot-compiler": o.aotCompiler }),
      });
      const progress = progressFor(process.stderr, errColor);
      const result = await buildApp({
        progress,
        target: app ?? ".",
        configPath: o.config,
        out: o.out,
        host: o.workload ?? o.host,
        variant: o.variant === undefined ? undefined : parseVariant(o.variant, "--variant"),
        console: o.console === true,
        payloadOnly: o.payloadOnly === true,
        allowHostMismatch: o.allowWorkloadMismatch === true || o.allowHostMismatch === true,
        defines: o.define,
        aotInputs: o.aotInputs === true,
        shaderCompiler: o.shaderCompiler,
        prebuiltEffects: o.prebuiltEffects,
        ...aot,
        trim: seen.has("no-trim") ? false : seen.has("trim") ? true : undefined,
        color: errColor,
        platform,
        sign,
        windowsSigning: signingSelection(platform ?? currentPlatform(), sign, o),
        mode: mode === "publish" ? "release" : "debug",
      }).finally(() => progress.end());
      if (o.json) {
        const s = result.stamp;
        console.log(
          JSON.stringify({
            exe: result.exe,
            skpk: result.skpk,
            aotInputs: result.aotInputs,
            symbols: result.symbols,
            effects: result.effects,
            native: result.native,
            ...(result.trim && { trim: result.trim }),
            name: result.config.name,
            productName: result.config.productName,
            version: result.config.version,
            variant: result.variant,
            host: result.host && {
              exe: result.host.exe,
              source: result.host.source,
              profile: result.host.info.profile,
            },
            assets: result.assets.length,
            bundleBytes: result.bundleBytes,
            payloadBytes: result.payloadBytes,
            ...(result.packs.length ? { packs: result.packs } : {}),
            ...(result.icu ? { icu: result.icu } : {}),
            stamp: s && {
              bytes: s.bytes,
              skew: s.skew,
              dataAligned: s.dataAligned,
              passes: s.passes,
              subsystem: s.subsystem,
              iconCount: s.iconCount,
              ms: s.ms,
            },
            ...(result.bundle && {
              platform: result.platform,
              app: result.bundle.app,
              bundle: {
                bundleId: result.bundle.bundleId,
                bytes: result.bundle.bytes,
                iconSizes: result.bundle.iconSizes,
                signed: result.bundle.signed,
                signNote: result.bundle.signNote,
                entitlements: result.bundle.entitlements,
                ms: result.bundle.ms,
              },
            }),
            warnings: result.warnings,
            ms: result.ms,
          }),
        );
      } else {
        console.log(summary(result, outColor));
      }
      if (mode !== "run" || !result.exe) return;
      // Inherited handles, so a GUI-subsystem exe's stderr still lands in this terminal.
      const child = spawn(result.exe, run.rest, { stdio: "inherit" });
      run.code = await new Promise<number>((done) => child.on("exit", (c) => done(c ?? 0)));
    });
  }

  signingOptions(program.command("sign"))
    .summary("Sign existing Windows executables, DLLs or MSIX packages")
    .argument("<files...>", "Files to sign in place")
    .option("--sign <provider>", "azure, pfx or windows-store (default: Azure Key Vault)")
    .action((files, options) => signWindowsFiles(files, signingSelection("windows", options.sign, options) ?? {}));

  const packageCmd = signingOptions(
    program
      .command("package")
      .summary("Release build, then the installable packages")
      .description(
        'sk publish, then the packages sk.config.json "package" lists for the OS (Windows: msix, nsis; macOS: dmg; Linux: appimage), in <app>/dist/package.',
      )
      .argument("[app]")
      .option("--format <list>", "Only these formats, comma-separated (default: package.<os>.formats)")
      .option("--out <dir>", "Output directory (default: package.out, else <app>/dist/package)")
      .option("--no-build", "Package what the last sk publish wrote to <app>/dist/release")
      .option("--prebuilt-effects <dir>", "Use verified effect binaries from a build on the target OS")
      .option("--from <dir>", "Package this folder instead of building, such as an embedding program's output")
      .option("--exe <file>", "With --from: the program inside the folder")
      .option("--config <path>", "An sk.config.json outside the app")
      .option("--platform <os>", "windows, macos or linux (default: this OS)")
      .option("--sign <provider>", "Windows: azure, pfx or windows-store")
      .option("--no-sign", "Skip configured Windows signing")
      .option("--aot", "Compile for Mini without JavaScriptCore (Windows x64, Linux x64 or macOS arm64 desktop)")
      .option("--no-aot", "Use JavaScriptCore even when the app enables AOT")
      .option("--json", "Print the written files as JSON"),
  );
  const packageSign = given(packageCmd, "sign", "no-sign");
  const packageAot = given(packageCmd, "aot", "no-aot");
  packageCmd.action(async (app, o) => {
    if (o.exe !== undefined && o.from === undefined)
      throw new ConfigError("--exe names the program inside --from <dir>");
    if (packageSign.has("sign") && packageSign.has("no-sign"))
      throw new ConfigError("--sign and --no-sign contradict each other");
    const platform = o.platform === undefined ? currentPlatform() : parsePlatform(o.platform);
    if (platform !== "windows" && packageSign.size)
      throw new ConfigError("sk package --sign and --no-sign require a Windows target.");
    const { packageApp, packageSummary } = await import("./package/command");
    const progress = progressFor(process.stderr, errColor);
    const result = await packageApp({
      target: app ?? ".",
      configPath: o.config,
      platform,
      windowsSigning: signingSelection(
        platform,
        typeof o.sign === "string" || o.sign === false ? o.sign : undefined,
        o,
      ),
      formats: o.format?.split(",").filter((f) => f.trim()),
      out: o.out,
      build: o.build,
      prebuiltEffects: o.prebuiltEffects,
      from: o.from,
      exe: o.exe,
      aot: aotFlags({ aot: packageAot.has("aot"), "no-aot": packageAot.has("no-aot") }).aot,
      progress,
      color: errColor,
    }).finally(() => progress.end());
    console.log(
      o.json
        ? JSON.stringify({ platform: result.platform, artifacts: result.artifacts }, null, 2)
        : packageSummary(result, outColor),
    );
  });

  const colorFlags = { color: run.color === true, "no-color": run.color === false };
  program
    .command("check")
    .summary("What breaks under AOT, and how well the code is typed")
    .description(
      "What in the bundle, app code and node_modules, breaks or slows down under AOT, and how well it is typed.",
    )
    .argument("[app]")
    .option("--format <format>", "json: one JSON report on stdout (schema skathi.check)")
    .option("--deny-warnings", "Fail on warnings too")
    .option("--no-deps", "Only the app's own code")
    .option("--config <path>", "An sk.config.json outside the app")
    .addHelpText("after", () => section(p, "Exit codes", CHECK_EXIT_CODES).join("\n"))
    .exitOverride(exitWith(2))
    .action(async (app, o) => {
      const { checkCommand } = await import("../check/command");
      run.code = await checkCommand(
        app,
        { format: o.format, config: o.config, "deny-warnings": o.denyWarnings, "no-deps": !o.deps, ...colorFlags },
        CLI_VERSION,
      );
    });

  program
    .command("explain")
    .summary("What a check code means and how to fix it")
    .description("What a check code means, an example, and how to fix it.")
    .argument("[code]")
    .option("--list", "Every code")
    .exitOverride(exitWith(2))
    .action(async (code, o) => {
      run.code = (await import("../check/command")).explainCommand(code, o.list === true, colorFlags);
    });

  program
    .command("symbolicate")
    .summary("Read a crash report: functions, files and lines (experimental)")
    .description(
      "Prints a crash report with functions, files and lines in place of the native stack's offsets. The symbols of a " +
        "released workload are downloaded once. Experimental.",
    )
    .argument("<report>", "The crash-<n>.txt the app wrote, or - for stdin")
    .option(
      "--symbols <path...>",
      "The app's <release>/.sk/symbols folder, for its JavaScript; a .sym file or a folder of them, for a host of your own",
    )
    .action(async (report, o) => {
      const { symbolicate } = await import("./symbolicate");
      if (report !== "-" && !statSync(report, { throwIfNoEntry: false })?.isFile()) {
        throw new ConfigError(`${report}: there is no such file`);
      }
      const text = report === "-" ? await Bun.stdin.text() : await Bun.file(report).text();
      process.stdout.write(
        await symbolicate(text, { ...(o.symbols && { symbols: o.symbols }), log: (line) => console.error(line) }),
      );
    });

  const workload = program
    .command("workload")
    .summary("Install, list and prune the engine workloads")
    .description(
      "A workload is the prebuilt engine executable an app is packed into. sk build and sk dev install " +
        "this version's on demand.",
    )
    .hook("preSubcommand", track(run));

  workload
    .command("list")
    .description("What is cached, its size, and what sk prune would remove")
    .option("--json", "Print the inventory as JSON")
    .action((o) => {
      const roots = cacheRoots();
      const entries = inventory(roots);
      const keep = { current: CLI_VERSION };
      if (o.json) {
        const listed = entries.map((e) => ({ ...e, needed: needed(e, keep) }));
        console.log(JSON.stringify({ root: roots.workloads, version: CLI_VERSION, entries: listed }, null, 2));
      } else console.log(formatInventory(entries, roots, keep, outColor));
    });

  workload
    .command("install")
    .description(`Download this version's workloads (default: ${BY_DEFAULT(INSTALLABLE).join(", ")})`)
    .argument("[variants...]")
    .option("--edition <name>", `${EDITIONS.join(", ")} (default: desktop)`)
    .action(async (variants, o) => {
      const edition = editionOption(o.edition);
      const progress = progressFor(process.stderr, errColor);
      try {
        for (const variant of variants.length ? variants.map(installable) : BY_DEFAULT(INSTALLABLE)) {
          progress.step(`${variant} workload`);
          const { path } = await fetchHost({
            variant,
            edition,
            onBytes: (done, total) => progress.bytes(done, total),
          });
          progress.detail(path);
        }
        progress.end();
      } catch (e) {
        progress.fail();
        throw e;
      }
    });

  workload
    .command("add")
    .description("Verify a workload and add it to the cache")
    .argument("<exe>")
    .action((exe) => {
      addHost(exe, (line) => console.log(line));
    });

  workload
    .command("build")
    .description(`In a Skathi checkout: build workloads with cargo (default: ${BY_DEFAULT(VARIANTS).join(" and ")})`)
    .argument("[variants...]")
    .option("--edition <name>", `${EDITIONS.join(", ")} (default: desktop)`)
    .action((variants, o) => {
      const edition = editionOption(o.edition);
      requireCheckoutBuild(edition ?? "desktop");
      // cargo draws its own progress on the terminal: plain lines around it.
      const lines = lineProgress((line) => console.error(line), errColor);
      try {
        const chosen = variants.length
          ? variants.map((v) => parseVariant(v, "sk workload build"))
          : BY_DEFAULT(VARIANTS);
        for (const variant of chosen) {
          lines.step(`${variant} workload`);
          lines.detail(buildHost(variant, logTo(lines), edition).path);
        }
        lines.end();
      } catch (e) {
        lines.fail();
        throw e;
      }
    });

  workload
    .command("path")
    .description("Which workload sk build would use")
    .option("--variant <name>", `${variantList(VARIANTS)} (default: standard)`)
    .option("--workload <exe>", "Check this one instead of looking for it")
    .option("--platform <os>", "windows, macos or linux (default: this OS)")
    .option("--edition <name>", `${EDITIONS.join(", ")} (default: desktop)`)
    .option("--json", "Print it with what it says about itself")
    .addOption(hidden("--host <exe>"))
    .action((o) => {
      const h = resolveHost({
        variant: o.variant === undefined ? "standard" : parseVariant(o.variant, "--variant"),
        host: o.workload ?? o.host,
        platform: o.platform === undefined ? undefined : parsePlatform(o.platform),
        edition: editionOption(o.edition),
      });
      console.log(o.json ? JSON.stringify({ exe: h.exe, source: h.source, info: h.info }, null, 2) : h.exe);
    });

  workload
    .command("info")
    .description("What a workload says about itself (default: the one sk build would use)")
    .argument("[exe]")
    .option("--variant <name>", `${variantList(VARIANTS)} (default: standard)`)
    .option("--edition <name>", `${EDITIONS.join(", ")} (default: desktop)`)
    .action((exe, o) => {
      const variant = o.variant === undefined ? "standard" : parseVariant(o.variant, "--variant");
      const edition = editionOption(o.edition);
      // `hostInfo` refuses a stamped exe itself: asking one for its info would launch the app inside it.
      console.log(JSON.stringify(hostInfo(exe ?? resolveHost({ variant, edition, allowMismatch: true }).exe), null, 2));
    });

  const payload = program
    .command("payload")
    .summary("Read what an app payload carries without running it")
    .description(
      "Reads an app.skpk, or the payload inside an executable or .app that sk build or sk publish packaged. " +
        "Without a file: dist/release/.sk/app.skpk of the app here, else dist/debug.",
    )
    .hook("preSubcommand", track(run));

  payload
    .command("info")
    .description("The app's name, version, the Skathi that built it and its workload")
    .argument("[file]")
    .option("--json", "Print sk/app.json as stored, with the container under payload")
    .option("--expect-version <version>", "Exit 1 unless the app's version is this one")
    .option("--workload <exe>", "Exit 1 unless this workload's Skathi built the payload")
    .action((file: string | undefined, o: { json?: boolean; expectVersion?: string; workload?: string }) => {
      const { info } = loadPayload(file ?? defaultPayloadPath(process.cwd()));
      console.log(o.json ? JSON.stringify(infoJson(info), null, 2) : formatInfo(info, payloadFrame(run)));
      const problems = payloadMismatches(info, {
        ...(o.expectVersion !== undefined && { version: o.expectVersion }),
        ...(o.workload !== undefined && { skathi: hostInfo(o.workload).skathi }),
      });
      for (const p of problems) console.error(`error: ${p}`);
      if (problems.length) run.code = 1;
    });

  payload
    .command("view")
    .description("Every entry with its size and verified checksum, largest first, and a total per kind")
    .argument("[file]")
    .option("--json", "Print it as JSON")
    .action((file: string | undefined, o: { json?: boolean }) => {
      const loaded = loadPayload(file ?? defaultPayloadPath(process.cwd()));
      if (o.json) {
        const { json, corrupt } = viewJson(loaded);
        console.log(JSON.stringify(json, null, 2));
        if (corrupt) run.code = 1;
        return;
      }
      const { text, corrupt } = formatView(loaded, payloadFrame(run));
      console.log(text);
      if (corrupt) run.code = 1;
    });

  workload.addCommand(pruneCommand(workload, run));
  program.addCommand(pruneCommand(program, run));

  program
    .command("host", { hidden: true })
    .argument("[command]")
    .argument("[args...]")
    .helpOption(false)
    .allowUnknownOption()
    .action((sub) => {
      throw new HostError(`sk host is now sk workload: sk workload ${RENAMED[sub ?? ""] ?? "--help"}`);
    });

  // Listed for --help only: main() hands `sk ctl` to the devtools client before commander parses.
  program
    .command("ctl")
    .summary("Drive a running app: read its tree, click, evaluate, take screenshots")
    .argument("[command]")
    .argument("[args...]")
    .helpOption(false)
    .allowUnknownOption();

  program
    .command("recording")
    .summary("Open a saved Performance recording in the inspector")
    .description("Opens a recording that the inspector's Performance panel saved. No app has to be running.")
    .argument("<file>")
    .option("--exe <workload>", "Open it with this dev workload instead of the cached one")
    .action(async (file, o) => {
      const path = resolve(file);
      if (!statSync(path, { throwIfNoEntry: false })?.isFile()) throw new ConfigError(`no recording at ${path}`);
      const progress = progressFor(process.stderr, errColor);
      const exe = await devHost({
        exe: o.exe,
        log: (line) => console.error(line),
        onBytes: (done, total) => progress.bytes(done, total),
      }).finally(() => progress.end());
      const child = spawn(exe, ["--devtools", "--recording", path], {
        stdio: "ignore",
        windowsHide: true,
        detached: process.platform !== "win32",
      });
      await new Promise<void>((started, failed) => {
        child.once("spawn", started);
        child.once("error", failed);
      });
      child.unref();
    });

  program.command("isolates").summary("List the running app’s isolates, grants, partition usage and shared pools");

  program.command("version", { hidden: true }).action(() => console.log(CLI_VERSION));

  return program;
}

function usageError(e: CommanderError, at: string, color: boolean): void {
  const [first = "", ...more] = e.message.replace(/^error: /, "").split("\n");
  const unknown = /^unknown command '(.*)'$/.exec(first);
  const text = unknown
    ? `unknown command ${JSON.stringify(unknown[1])} (${at} --help lists them)`
    : `${first} (${at} --help lists the options)`;
  console.error([`${paint(color).red("error")}: ${text}`, ...more].join("\n"));
}

export async function main(argv: string[]): Promise<number> {
  if (argv[0] === "ctl" || argv[0] === "isolates") {
    const client = Bun.fileURLToPath(new URL("../devtools/ctl.ts", import.meta.url));
    const args = argv[0] === "ctl" ? argv.slice(1) : argv;
    const done = Bun.spawnSync([process.execPath, client, ...args], {
      stdio: ["inherit", "inherit", "inherit"],
    });
    return done.exitCode ?? 1;
  }
  const split = argv.indexOf("--");
  const head = split < 0 ? argv : argv.slice(0, split);
  const run: Run = { rest: split < 0 ? [] : argv.slice(split + 1), color: colorArg(head), code: 0, at: "sk" };
  try {
    await cli(run).parseAsync(head, { from: "user" });
  } catch (e) {
    if (!(e instanceof CommanderError)) throw e;
    const shown = e.code === "commander.helpDisplayed" || e.code === "commander.help" || e.code === "commander.version";
    if (!shown) usageError(e, run.at, colorEnabled(process.stderr, run.color));
    return e.exitCode;
  }
  return run.code;
}

if (import.meta.main) {
  if (!Bun.semver.satisfies(Bun.version, BUN_RANGE)) {
    // Package scripts run the first `bun` executable on PATH, which can be an older install.
    console.error(
      `error: Skathi needs Bun ${BUN_RANGE}, but this is Bun ${Bun.version} (${process.execPath}). ` +
        `Upgrade it (\`"${process.execPath}" upgrade\`) or put a newer Bun first on PATH.`,
    );
    process.exit(1);
  }
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (e) => {
      const known = e instanceof ConfigError || e instanceof HostError;
      const red = paint(colorEnabled(process.stderr, colorArg(process.argv.slice(2)))).red;
      if (known || (e instanceof Error && !process.env.SK_DEBUG)) console.error(`${red("error")}: ${e.message}`);
      else console.error(e);
      process.exit(1);
    },
  );
}
