import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, cpSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { hostInfo } from "../packages/cli/cli/host";

const root = resolve(import.meta.dir, "..");
const cli = join(root, "packages/cli/cli/sk.ts");
const tests = join(root, "dotnet/tests");

function check(condition: boolean, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

function checkHostQueries(exe: string, app: string) {
  const info = hostInfo(exe);
  check(info.mode === "prod", "A regular host query must describe the production engine");
  const path = join(app, "src/native-modules.d.ts");
  const types = execFileSync(exe, ["--sk-host-types"], { encoding: "utf8", windowsHide: true, timeout: 15_000 });
  check(types.includes('declare module "native:') && !types.includes("Starting user code"), "Invalid types query");
  const query = () =>
    execFileSync(process.execPath, [cli, "types", app, "--exe", exe], {
      encoding: "utf8",
      windowsHide: true,
      timeout: 15_000,
    });
  query();
  check(readFileSync(path, "utf8") === types.replace(/\r\n/g, "\n"), "CLI declarations differ from the host");
  const time = statSync(path).mtimeMs;
  check(query().includes("unchanged") && statSync(path).mtimeMs === time, "sk types rewrote unchanged declarations");
}

async function editVue(exe: string, app: string, version: string) {
  const component = join(app, "src/App.vue");
  const original = readFileSync(component, "utf8");
  const dev = spawn(process.execPath, [cli, "dev", app, "--exe", exe], {
    cwd: root,
    windowsHide: true,
    env: {
      ...process.env,
      SK_WINDOW_FOCUS: "never",
      SK_DEVTOOLS: "0",
      SK_TEST_HIDDEN: version === "first" ? "1" : "0",
      SK_DATA_DIR: join(app, "dist/profile"),
    },
  });
  let log = "";
  let before: string | undefined;
  const collect = (data: Buffer) => {
    if (process.env.SK_DEBUG) process.stderr.write(data);
    log += data.toString();
    if (before) return;
    const match = /render (\d+ \S+) before (\w+)/.exec(log);
    if (!match || !log.includes("[sk-hmr] booted")) return;
    before = match[1];
    writeFileSync(component, original.replace('label("before")', 'label("after")'));
  };
  dev.stdout.on("data", collect);
  dev.stderr.on("data", collect);
  try {
    const status = await new Promise<number | null>((done, fail) => {
      const timeout = setTimeout(() => dev.kill(), 60_000);
      dev.on("error", fail);
      dev.on("close", (code) => {
        clearTimeout(timeout);
        done(code);
      });
    });
    check(
      status === 0 && before !== undefined && log.includes(`render ${before} after ${version}`),
      "Vue edit did not hot-reload in place\n" + log,
    );
    check(log.split("Starting user code").length === 2, "A query ran user code\n" + log);
    const types = readFileSync(join(app, "src/native-modules.d.ts"), "utf8");
    check(types.includes(`function ${version}()`), "sk dev did not refresh native declarations");
    console.log(`Managed dev host ${version} hot-reloaded in place (${before})`);
  } finally {
    writeFileSync(component, original);
  }
}

export async function testDotnetDev(kit: string, aot?: string) {
  const project = mkdtempSync(join(tests, "live-"));
  const app = join(project, "app");
  const source = join(project, "Program.cs");
  const bin = join(project, "bin/host");
  const exe = join(bin, "Development.exe");
  const build = () =>
    execFileSync("dotnet", ["build", project, "--output", bin, `-p:SkathiEngineDir=${kit}`], {
      cwd: root,
      windowsHide: true,
      stdio: "inherit",
    });
  try {
    const template = join(tests, "Development");
    for (const file of ["Program.cs", "Development.csproj"]) copyFileSync(join(template, file), join(project, file));
    cpSync(join(template, "app"), app, { recursive: true });
    build();
    if (aot) checkHostQueries(aot, app);
    checkHostQueries(exe, app);
    const library = join(bin, "dev/libskathi_0.dll");
    const time = statSync(library).mtimeMs;
    writeFileSync(join(app, "src/native-modules.d.ts"), "// stale\n");
    await editVue(exe, app, "first");
    writeFileSync(source, readFileSync(source, "utf8").replace("First()", "Second()").replace(" first", " second"));
    build();
    await editVue(exe, app, "second");
    check(statSync(library).mtimeMs === time, "A managed edit replaced the dev engine");
  } finally {
    rmSync(project, { recursive: true, force: true, maxRetries: 5 });
  }
}

if (import.meta.main) await testDotnetDev(resolve(process.argv[2] ?? "dist/skathi-win-x64"));
