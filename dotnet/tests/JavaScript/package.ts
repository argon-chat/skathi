import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { CLI_VERSION } from "../../../packages/cli/cli/host";

export async function testJavaScriptPackage(work: string, env: NodeJS.ProcessEnv): Promise<void> {
  const root = resolve(import.meta.dir, "../../..");
  const project = join(work, "JavaScript");
  mkdirSync(project);
  execFileSync(process.execPath, ["packages/cli/cli/sk.ts", "build", "dotnet/tests/JavaScript/app", "--payload-only"], {
    cwd: root,
    windowsHide: true,
    stdio: "inherit",
  });
  for (const file of ["JavaScript.csproj", "Program.cs"])
    copyFileSync(join(import.meta.dir, file), join(project, file));
  copyFileSync(join(import.meta.dir, "app/dist/debug/.sk/app.skpk"), join(project, "app.skpk"));
  for (const mode of ["jit", "aot"]) {
    const out = join(work, "js-" + mode);
    const args = [
      "publish",
      "-c",
      "Release",
      "-r",
      "win-x64",
      "-o",
      out,
      "--disable-build-servers",
      "--nologo",
      `-p:SkathiVersion=${CLI_VERSION}`,
    ];
    if (mode === "aot") args.push("-p:PublishAot=true", "-p:IlcOptimizationPreference=Size");
    else args.push("--no-self-contained");
    execFileSync("dotnet", args, { cwd: project, env, windowsHide: true, stdio: "inherit" });
    if (readdirSync(out).some((file) => /redjs|javascriptcore|webkit/i.test(file)))
      throw new Error("Only the Skathi engine should supply the page's JS runtime.");
    const run = spawnSync(join(out, "JavaScript.exe"), [], {
      cwd: out,
      windowsHide: true,
      encoding: "utf8",
      timeout: 60_000,
      env: { ...env, SK_WINDOW_FOCUS: "never", SK_DEVTOOLS: "0", SK_DATA_DIR: join(work, `profile-js-${mode}`) },
    });
    if (run.error) throw run.error;
    if (run.status !== 0 || !run.stdout.includes("Live JavaScript bindings passed"))
      throw new Error(`Packaged JavaScript consumer (${mode}) returned ${run.status}\n${run.stdout}\n${run.stderr}`);
    console.log(`Packaged JavaScript consumer passed (${mode}).`);
  }
}
