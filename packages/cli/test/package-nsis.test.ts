import { afterAll, expect, test } from "bun:test";
import { randomUUID } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { loadAppConfig } from "../cli/config";
import { encodePng } from "../cli/icon";
import { packageApp } from "../cli/package/command";
import { packageProblems, parsePackageConfig } from "../cli/package/config";
import { copyPe, powershell, signatureThumbprints, signingFixture } from "./authenticode-fixture";

const dirs: string[] = [];
afterAll(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));
const tmp = () => {
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "sk-nsis-")));
  dirs.push(dir);
  return dir;
};

test("a setup is written only when the formats name it", () => {
  const root = tmp();
  writeFileSync(join(root, "main.ts"), "");
  const formats = (windows: object) => {
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ id: "com.example.notes", package: { windows } }));
    return parsePackageConfig(loadAppConfig(root)).config.windows.formats;
  };
  expect(formats({ nsis: { oneClick: false } })).toEqual(["msix"]);
  expect(formats({ formats: ["nsis"] })).toEqual(["nsis"]);
});

test("the NSIS include is a project file even with an external config", async () => {
  const root = tmp();
  const configPath = join(tmp(), "outside.json");
  writeFileSync(join(root, "main.ts"), "");
  mkdirSync(join(root, "build", "folder.nsh"), { recursive: true });
  writeFileSync(join(root, "build", "installer.NSH"), "");
  const check = (include?: unknown) => {
    const windows = { formats: ["nsis"], nsis: { include } };
    writeFileSync(configPath, JSON.stringify({ id: "com.example.notes", package: { windows } }));
    return packageProblems(loadAppConfig(root, { configPath }), ["windows"]);
  };
  expect(check().config.windows.nsis.include).toBeNull();
  const valid = check("build/installer.NSH");
  expect(valid.config.windows.nsis.include).toBe(join(root, "build", "installer.NSH"));
  expect(valid.problems.filter((p) => p.severity === "error")).toEqual([]);
  for (const [value, why] of [
    [true, "non-empty string"],
    ["  ", "non-empty string"],
    ["main.ts", ".nsh file"],
    ["build/folder.nsh", "not a file"],
    ["build/missing.nsh", "does not exist"],
  ] as const) {
    const errors = check(value).problems.filter((p) => p.severity === "error");
    expect(errors).toHaveLength(1);
    expect(errors[0]).toMatchObject({ code: "SK8001", key: "package.windows.nsis.include" });
    expect(errors[0]!.message).toContain(why);
    await expect(packageApp({ target: root, configPath, platform: "windows", build: false })).rejects.toThrow(
      errors[0]!.message,
    );
  }
});

type Hive = "HKCU" | "HKLM";

/** What Windows knows of an app; null for what it does not have. */
function installed(hive: Hive, id: string, scheme: string): Record<string, string | null> {
  const json = powershell(
    String.raw`
function Value($key, $name) {
  $k = Get-Item -LiteralPath "$($env:SK_TEST_HIVE):\Software\$key" -ErrorAction Ignore
  if ($k) { $k.GetValue($name) }
}
$entry = "Microsoft\Windows\CurrentVersion\Uninstall\$env:SK_TEST_ID"
$type = "Classes\$env:SK_TEST_ID.$env:SK_TEST_SCHEME"
$menu = [Environment]::GetFolderPath(($env:SK_TEST_HIVE -eq 'HKLM' ? 'CommonPrograms' : 'Programs'))
$folder = (New-Object -ComObject Shell.Application).NameSpace($menu)
$link = Get-ChildItem -LiteralPath $menu -Filter "O'Brien*.lnk" | ForEach-Object { $folder.ParseName($_.Name) } |
  Where-Object { $_.ExtendedProperty('System.AppUserModel.ID') -eq $env:SK_TEST_ID }
[ordered]@{
  name = Value $entry 'DisplayName'
  version = Value $entry 'DisplayVersion'
  publisher = Value $entry 'Publisher'
  folder = Value $entry 'InstallLocation'
  schemeOwner = Value "Classes\$env:SK_TEST_SCHEME" 'VnOwner'
  schemeCommand = Value "Classes\$env:SK_TEST_SCHEME\shell\open\command" ''
  extension = Value "Classes\.$env:SK_TEST_SCHEME" ''
  fileType = Value $type ''
  fileIcon = Value "$type\DefaultIcon" ''
  fileCommand = Value "$type\shell\open\command" ''
  shortcut = $link ? $link.GetLink.Target.Path : $null
} | ConvertTo-Json -EscapeHandling EscapeNonAscii`,
    { SK_TEST_HIVE: hive, SK_TEST_ID: id, SK_TEST_SCHEME: scheme },
  );
  return JSON.parse(json) as Record<string, string | null>;
}

/** `/D=` takes the rest of the line as it is, without quotes. */
const run = (exe: string, args: string): Promise<number> =>
  Bun.spawn([exe, args], { windowsHide: true, windowsVerbatimArguments: true }).exited;

const filesIn = (dir: string): string[] =>
  readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile())
    .map((e) => relative(dir, join(e.parentPath, e.name)))
    .sort();

/** Runs a script beside the test, from its first output until the returned function is called. */
async function beside(script: string, env: Record<string, string>): Promise<() => Promise<number>> {
  const child = Bun.spawn(["pwsh", "-NoProfile", "-Command", script], {
    env: { ...process.env, ...env },
    stdout: "pipe",
    windowsHide: true,
  });
  await child.stdout.getReader().read();
  return () => {
    child.kill();
    return child.exited;
  };
}

/** Keeps a file open, so that it cannot be replaced. */
const hold = (path: string) =>
  beside("$f = [IO.File]::Open($env:SK_TEST_FILE, 'Open', 'Read', 'Read'); 'open'; Start-Sleep 60", {
    SK_TEST_FILE: path,
  });

/** The same for a file that a setup puts in place and takes back: from when it reads `text` until `next` exists. */
const holdNew = (path: string, text: string, next: string) =>
  beside(
    String.raw`
'ready'
$end = [DateTime]::Now.AddMinutes(1)
while ([DateTime]::Now -lt $end) {
  Start-Sleep -Milliseconds 5
  if ($f) {
    if (Test-Path -LiteralPath $env:SK_TEST_NEXT) { $f.Close(); break }
    continue
  }
  try {
    $look = [IO.StreamReader]::new([IO.File]::Open($env:SK_TEST_FILE, 'Open', 'Read', 'ReadWrite, Delete'))
    $new = $look.ReadToEnd() -eq $env:SK_TEST_TEXT
    $look.Dispose()
    if ($new) { $f = [IO.File]::Open($env:SK_TEST_FILE, 'Open', 'Read', 'Read') }
  } catch { }
}`,
    { SK_TEST_FILE: path, SK_TEST_TEXT: text, SK_TEST_NEXT: next },
  );

async function uninstall(dir: string): Promise<void> {
  await run(join(dir, "uninstall.exe"), "/S");
  // It goes on in a copy of itself, which can delete the folder.
  for (let i = 0; i < 100 && existsSync(dir); i++) await Bun.sleep(100);
}

async function installUpgradeUninstall(hive: Hive): Promise<void> {
  const scheme = `sk${randomUUID().slice(0, 8)}`;
  const id = `com.example.${scheme}`;
  // Between them they hold every character that means something to NSIS.
  const displayName = 'O\'Brien & "Söhne" $5 {x} `日本`';
  const fileName = displayName.replaceAll('"', "");
  const odd = join("sub $dir", "`100%` it's 日本.txt");
  const chosen = join(tmp(), "It's $5 installed");
  // For every user, one that holds something else and that they could all change gets a folder for the app inside.
  const dir = hive === "HKLM" ? join(chosen, fileName) : chosen;
  const exe = join(dir, "Notes.exe");
  const menu = join(process.env[hive === "HKLM" ? "ProgramData" : "APPDATA"]!, "Microsoft/Windows/Start Menu/Programs");
  const otherShortcut = join(menu, `${fileName}.lnk`);

  const keys = tmp();
  const fixture = signingFixture(keys);
  const password = randomUUID();
  process.env.SK_TEST_NSIS_PFX = password;
  fixture.writePfx(join(keys, "signer.pfx"), password);
  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: fixture.timestamp });

  const apps = tmp();
  const pack = async (version: string, only: string): Promise<string> => {
    const app = join(apps, version);
    const build = join(app, "build");
    for (const path of ["assets.skpk", only, odd]) {
      mkdirSync(dirname(join(build, path)), { recursive: true });
      writeFileSync(join(build, path), version);
    }
    copyPe("ping.exe", join(build, "Notes.exe"));
    writeFileSync(join(app, "main.ts"), "");
    const data = new Uint8Array(64 * 64 * 4).fill(200);
    writeFileSync(join(app, "icon.png"), encodePng({ width: 64, height: 64, data }));
    const config = {
      name: "notes",
      id,
      version,
      protocols: [scheme],
      windows: {
        sign: {
          provider: "pfx",
          file: join(keys, "signer.pfx"),
          passwordEnv: "SK_TEST_NSIS_PFX",
          timestampUrl: server.url.href,
        },
      },
      package: {
        displayName,
        publisher: "Ca$h & Söhne",
        icon: "icon.png",
        fileAssociations: [{ extensions: [scheme], name: 'A\n"Ca$h" document', icon: "icon.png" }],
        windows: { formats: ["nsis"], nsis: { perMachine: hive === "HKLM", createDesktopShortcut: false } },
      },
    };
    writeFileSync(join(app, "sk.config.json"), JSON.stringify(config));
    const { artifacts } = await packageApp({ target: app, from: build, exe: "Notes.exe" });
    return artifacts[0]!.path;
  };

  const expectInstalled = (version: string, only: string) => {
    const icon = join("file-types", `${scheme}.ico`);
    expect(filesIn(dir)).toEqual(["Notes.exe", "assets.skpk", icon, only, odd, "uninstall.exe"].sort());
    for (const path of ["assets.skpk", only, odd]) expect(readFileSync(join(dir, path), "utf8")).toBe(version);
    expect(installed(hive, id, scheme)).toEqual({
      name: displayName,
      version,
      publisher: "Ca$h & Söhne",
      folder: dir,
      schemeOwner: id,
      schemeCommand: `"${exe}" --sk-protocol-launch -- "%1"`,
      extension: `${id}.${scheme}`,
      fileType: 'A "Ca$h" document',
      fileIcon: `"${join(dir, icon)}",0`,
      fileCommand: `"${exe}" "%1"`,
      shortcut: exe,
    });
  };

  try {
    const first = await pack("1.0.0", "first.txt");
    const second = await pack("1.1.0", "second.txt");
    writeFileSync(otherShortcut, "another app's");
    mkdirSync(dir, { recursive: true });
    expect(await run(first, `/S /D=${chosen}`)).toBe(0);
    expectInstalled("1.0.0", "first.txt");
    for (const path of [first, exe, join(dir, "uninstall.exe")]) {
      expect(signatureThumbprints(path)).toEqual(fixture.thumbprints);
    }
    if (hive === "HKLM") {
      const onlyAdministrators = `
$app, $programs = $env:SK_TEST_DIR, $env:ProgramFiles | ForEach-Object { Get-Acl -LiteralPath $_ }
$owner = $app.GetOwner([Security.Principal.SecurityIdentifier]).Value
$owner -eq 'S-1-5-32-544' -and ($app.Access | Out-String) -eq ($programs.Access | Out-String)`;
      expect(powershell(onlyAdministrators, { SK_TEST_DIR: dir })).toBe("True");
    }

    const copy = join(tmp(), "copy");
    cpSync(dir, copy, { recursive: true });
    await uninstall(copy);
    expect(existsSync(copy)).toBe(false);

    const expectBlockedBy = async (path: string) => {
      const release = await hold(join(dir, path));
      const code = await run(second, "/S");
      await release();
      expect(code).toBe(2);
    };
    const theirs = join(dir, "second.txt");
    writeFileSync(theirs, "the user's");
    await expectBlockedBy("assets.skpk");
    // Until the other old files are back, one of the new ones cannot be taken away: that needs a second try.
    const release = await holdNew(join(dir, "assets.skpk"), "1.1.0", join(dir, "first.txt"));
    await expectBlockedBy("second.txt");
    await release();
    expect(readFileSync(theirs, "utf8")).toBe("the user's");
    rmSync(theirs);
    expectInstalled("1.0.0", "first.txt");

    // A setup that is stopped while it replaces the files leaves the only copies here.
    const work = `.setup-${id}`;
    const onlyCopies = join(dir, work, "1");
    const files = filesIn(dir);
    const names = readdirSync(dir);
    mkdirSync(onlyCopies, { recursive: true });
    for (const name of names) renameSync(join(dir, name), join(onlyCopies, name));
    mkdirSync(join(dir, work, "new"));
    writeFileSync(join(dir, work, "new", "assets.skpk"), "half");
    await expectBlockedBy(join(work, "new", "assets.skpk"));
    expect(filesIn(onlyCopies)).toEqual(files);
    renameSync(join(onlyCopies, "Notes.exe"), exe);

    // In a hidden console of its own: a program without any window is stopped only after 30 seconds.
    const app = powershell(
      "(Start-Process -FilePath $env:SK_TEST_APP -ArgumentList '-n 300 127.0.0.1' -WindowStyle Hidden -PassThru).Id",
      { SK_TEST_APP: exe },
    );
    expect(await run(second, "/S")).toBe(0);
    expect(() => process.kill(Number(app), 0)).toThrow();
    expectInstalled("1.1.0", "second.txt");
    await uninstall(dir);
    expect(readFileSync(otherShortcut, "utf8")).toBe("another app's");
  } finally {
    await server.stop(true);
    if (existsSync(exe)) await uninstall(dir);
    rmSync(otherShortcut, { force: true });
  }
  expect(existsSync(dir)).toBe(false);
  expect(Object.values(installed(hive, id, scheme)).filter((v) => v !== null)).toEqual([]);
}

// Opt in on an account where the test may install an app and remove it again.
const installs = process.platform === "win32" && process.env.SK_TEST_WINDOWS_INSTALL === "1";
const elevated =
  installs &&
  powershell(
    "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')",
    {},
  ) === "True";

test.skipIf(!installs)(
  "a signed setup installs for the user, upgrades the running app, undoes a failed upgrade and uninstalls",
  () => installUpgradeUninstall("HKCU"),
  120_000,
);
test.skipIf(!elevated)("a signed setup does the same for every user", () => installUpgradeUninstall("HKLM"), 120_000);

function hookProject() {
  const root = tmp();
  const build = join(root, "release");
  const hooks = join(root, "build");
  const include = "build/installer ${APP_KEY} $%TEMP% 日本.nsh";
  const id = `com.example.sk${randomUUID().slice(0, 8)}`;
  mkdirSync(build);
  mkdirSync(hooks);
  writeFileSync(join(root, "main.ts"), "");
  copyPe("ping.exe", join(build, "Notes.exe"));
  const pack = async (version: string, script: string) => {
    const nsis = { include, runAfterFinish: false, createDesktopShortcut: false, createStartMenuShortcut: false };
    const windows = { formats: ["nsis"], nsis };
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ id, version, package: { windows } }));
    writeFileSync(join(root, include), script);
    writeFileSync(join(build, "version.txt"), version);
    const { artifacts } = await packageApp({ target: root, from: build, exe: "Notes.exe" });
    return artifacts[0]!.path;
  };
  return { hooks, include: join(root, include), pack };
}

test.skipIf(!installs)(
  "makensis reports the include and the failing hook in each compiler pass",
  async () => {
    const { include, pack } = hookProject();
    for (const [hook, script] of [
      ["customPreInstall", "setup.nsi"],
      ["customInstall", "setup.nsi"],
      ["customUnInstall", "uninstall.nsi"],
    ] as const) {
      const result = pack("1.0.0", `!macro ${hook}\n  !error "failed in ${hook}"\n!macroend`);
      await expect(result).rejects.toThrow(`${script} with "package.windows.nsis.include" ${include}`);
      await expect(result).rejects.toThrow(`failed in ${hook}`);
    }
    expect(existsSync(await pack("1.0.0", "!macro customInstall\n  ClearErrors\n!macroend"))).toBe(true);
  },
  30_000,
);

test.skipIf(!installs)(
  "NSIS hooks can stop a move or uninstall and only run for the registered copy",
  async () => {
    const { hooks, pack } = hookProject();
    const script = readFileSync(join(import.meta.dir, "fixtures/nsis/installer.nsh"), "utf8");
    const first = await pack("1.0.0", script);
    const second = await pack("2.0.0", script);
    const old = join(tmp(), "old folder");
    const dest = join(tmp(), "new folder");
    const stop = join(hooks, "stop");
    const log = (hook: string) => readFileSync(join(hooks, hook), "utf16le");
    const version = (dir: string) => readFileSync(join(dir, "version.txt"), "utf8");
    try {
      expect(await run(first, `/S /D=${old}`)).toBe(0);
      expect(log("pre")).toBe(`0|${old}|${old}|`);
      expect(log("post")).toBe(`0|${old}|${old}|1.0.0`);

      mkdirSync(dest);
      writeFileSync(stop, "pre");
      expect(await run(second, `/S /D=${dest}`)).toBe(2);
      expect(log("pre")).toBe(`0|${dest}|${old}|1.0.0`);
      expect(log("post")).toBe(`0|${old}|${old}|1.0.0`);
      expect(readdirSync(dest)).toEqual([]);

      writeFileSync(join(dest, "version.txt"), "already here");
      writeFileSync(stop, "post");
      expect(await run(second, `/S /D=${dest}`)).toBe(2);
      expect(log("post")).toBe(`0|${dest}|${old}|2.0.0`);
      expect(version(old)).toBe("1.0.0");
      expect(readdirSync(dest)).toEqual(["version.txt"]);
      expect(version(dest)).toBe("already here");

      rmSync(stop);
      expect(await run(second, `/S /D=${dest}`)).toBe(0);
      expect(log("pre")).toBe(`0|${dest}|${old}|1.0.0`);
      expect(existsSync(old)).toBe(false);
      const copy = join(tmp(), "copy");
      cpSync(dest, copy, { recursive: true });
      await uninstall(copy);
      expect(existsSync(copy)).toBe(false);
      expect(existsSync(join(hooks, "uninstall"))).toBe(false);

      writeFileSync(stop, "uninstall");
      // _?= keeps the uninstaller in this process so we can read its exit code.
      expect(await run(join(dest, "uninstall.exe"), `/S _?=${dest}`)).toBe(2);
      expect(log("uninstall")).toBe(`0|${dest}|${dest}|2.0.0`);
      expect(version(dest)).toBe("2.0.0");
      rmSync(stop);
      rmSync(join(hooks, "uninstall"));
      await uninstall(dest);
      expect(log("uninstall")).toBe(`0|${dest}|${dest}|2.0.0`);
      expect(existsSync(dest)).toBe(false);
    } finally {
      rmSync(stop, { force: true });
      for (const dir of [old, dest]) if (existsSync(join(dir, "uninstall.exe"))) await uninstall(dir);
    }
  },
  60_000,
);
