"""Build the Windows apps used by docs/pages/comparison.mdx."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
SDK = HERE.parents[1]
TARGET = SDK / "target"
OUT = TARGET / "comparison" / "apps"
TRIPLE = "x86_64-pc-windows-msvc"
RELEASE = OUT.parent / TRIPLE / "release"
CLI = SDK / "packages/cli/cli/sk.ts"


def run(*args, cwd=HERE, **env):
    subprocess.run(args, cwd=cwd, env=os.environ | env, check=True)


def publish(app, *args):
    run("bun.exe", CLI, "publish", app, "--payload-only", *args)
    return app / "dist/release/.sk"


def host(binary, *options, **env):
    run("cargo", "build", "--locked", "--release", "--bin", binary,
        "--target", TRIPLE, "--target-dir", OUT.parent, "--config",
        'target.x86_64-pc-windows-msvc.linker="rust-lld"', *options,
        cwd=HERE / "embedder", **env)
    return RELEASE / (binary + ".exe")


def stage(source, group):
    directory = OUT / group
    directory.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, directory / source.name)


def build_compiler():
    tool = SDK / "tools/sk-aot"
    run("cargo", "build", "--locked", "--release", "--target", TRIPLE,
        "--target-dir", tool / "target", cwd=tool)
    return tool / "target" / TRIPLE / "release/sk-aot.exe"


def runtimes(app, compiler, modes):
    config = OUT.parent / "runtime.config.json"
    config.parent.mkdir(parents=True, exist_ok=True)
    settings = json.loads((app / "sk.config.json").read_text(encoding="utf-8"))
    settings["publishSingleFile"] = True
    config.write_text(json.dumps(settings), encoding="utf-8")
    features = "no-devtools,audio,clipboard,storages,indexeddb,webgpu"
    for mode in modes:
        engine = "mini" if mode == "mini" else "prod,icu-root"
        run("cargo", "build", "--locked", "--release", "--target", TRIPLE,
            "--target-dir", OUT.parent, "-p", "sk-app", "--bin", "sk-app",
            "--no-default-features", "--features", f"{engine},{features}", cwd=SDK)
        workload = OUT.parent / ("mini.exe" if mode == "mini" else "jsc.exe")
        shutil.copy2(RELEASE / "sk-app.exe", workload)
        run("bun.exe", CLI, "publish", app, "--aot" if mode == "mini" else "--no-aot",
            "--workload", workload, "--aot-compiler", compiler, "--config", config,
            "--out", OUT / f"runtime-{mode}")
    bundles = {(OUT / f"runtime-{mode}" / ".sk/app.prod.js").read_bytes() for mode in modes}
    if len(bundles) != 1:
        raise RuntimeError(f"Different app.prod.js across {modes}")


def skathi(groups):
    app = HERE / "app"
    run("bun.exe", "install", "--frozen-lockfile", "--ignore-scripts", cwd=app)
    if groups.intersection({"aot", "runtimes"}):
        runtimes(app, build_compiler(), ["jit", "mini"] if "runtimes" in groups else ["mini"])
        if "aot" in groups:
            stage(OUT / "runtime-mini/compare-skathi.exe", "aot")
        if not groups.difference({"aot", "runtimes"}):
            return
    payload = publish(app, "--no-aot") / "app.skpk"
    if "jit" in groups:
        stage(host("compare-skathi"), "jit")
    if "standalone" in groups:
        run("cargo", "build", "--locked", "--release", "-p", "sk-app", "--bin", "sk-app",
            "--no-default-features", "--features", "prod,icu-root,no-devtools",
            "--target", TRIPLE, "--target-dir", OUT.parent, "--config",
            'target.x86_64-pc-windows-msvc.linker="rust-lld"', cwd=SDK)
        stage(RELEASE / "sk-app.exe", "standalone")
        stage(payload, "standalone")
    if "full" in groups:
        stage(host("compare-skathi", "--no-default-features", "--features", "full"), "full")
    if "native" in groups:
        native_app = HERE / "marshal/app"
        run("bun.exe", "install", "--frozen-lockfile", "--ignore-scripts", cwd=native_app)
        marshal = publish(native_app, "--no-aot")
        for name, flags in [("vec", []), ("slice", ["--features", "direct"])]:
            stage(host("marshal", *flags), name)
            stage(marshal / "app.skpk", name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    names = ["jit", "standalone", "native", "full", "aot", "electron", "tauri"]
    parser.add_argument("groups", nargs="*", help="default: " + " ".join(names) + ". Optional: runtimes")
    parser.add_argument("--electron-zip-dir", type=Path,
                        help="directory containing the pinned Electron release ZIP")
    args = parser.parse_args()
    groups = set(args.groups or names)
    unknown = groups.difference(names, {"runtimes"})
    if unknown:
        parser.error("unknown build: " + ", ".join(unknown))
    if groups.difference({"electron", "tauri"}):
        skathi(groups)
    if "electron" in groups:
        app = HERE / "electron"
        run("npm.cmd", "ci", "--no-audit", "--no-fund", cwd=app)
        run("npm.cmd", "run", "build", cwd=app)
        flags = ["--", f"--electron-zip-dir={args.electron_zip_dir.resolve()}"] if args.electron_zip_dir else []
        run("npm.cmd", "run", "package", *flags, cwd=app)
    if "tauri" in groups:
        app = HERE / "tauri"
        run("npm.cmd", "ci", "--no-audit", "--no-fund", cwd=app)
        target = TARGET / "compare-tauri"
        run("npm.cmd", "run", "tauri", "build", "--", "--target", TRIPLE, cwd=app,
            CARGO_TARGET_DIR=str(target), CARGO_ENCODED_RUSTFLAGS="")
        stage(target / TRIPLE / "release/tauri-app.exe", "tauri")


if __name__ == "__main__":
    main()
