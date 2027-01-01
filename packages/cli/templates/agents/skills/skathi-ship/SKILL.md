---
name: skathi-ship
description: Build, publish, package and sign a Skathi app — sk build, sk publish and sk package, the "package" section of sk.config.json, MSIX, NSIS, DMG and AppImage, code signing, asset packs and single-file builds, devtools in a shipped build, AOT. Use when asked to make a release build or an installer, set up a release pipeline, fix a packaging or signing error, or decide what goes into the shipped app.
---

# Build and ship

| Command      | Writes                                                              | Devtools                       |
| ------------ | ------------------------------------------------------------------- | ------------------------------ |
| `sk dev`     | Nothing to ship: the app with hot reload                            | yes                            |
| `sk build`   | A debug build in `dist/debug`                                       | always                         |
| `sk publish` | The build to ship in `dist/release`, a `.app` bundle on macOS       | only with `"publishDevtools": true` |
| `sk package` | Runs `sk publish`, then writes installers into `dist/package`       | as `sk publish`                |

## 1. Before building

1. Run the project's `check` script with warnings as failures, `sk check --deny-warnings`, and the
   `typecheck` script. `sk check` also validates the `"package"` section (`SK8001`, `SK8002`) and the
   permissions the code needs (`SK6xxx`).
2. Read `sk.config.json`: `name`, `productName`, `version`, `platforms` and, for an installer, `id`,
   a reverse-DNS name. The file has a JSON schema; keys are in https://skathi.land/sk-config.md.
3. Do not change `version`, signing settings or `publishDevtools` unless asked. They are the
   owner's release decisions.

## 2. What ships

- Ship the release folder, or the `.app` bundle, **as a unit**. Keep any `.skpk` packs beside
  the executable. The host checks each against the hash recorded in the build.
- On Windows and Linux, `"publishSingleFile": true` embeds asset packs and any required locale data
  in the published executable. Mini AOT always embeds the packs. With this setting it also embeds
  all worker and audio worklet images. Otherwise ship each `*.worker.image.dll` and `*.worklet.image.dll`
  on Windows or `*.worker.image.so` and `*.worklet.image.so` on Linux beside the executable. On macOS
  leave the option unset and ship the signed `.app` with its `.dylib` files.
- By default JavaScriptCore builds on Windows and Linux ship ICU data as `icu.skpk`, about 12 MB.
  `"intl": "invariant"` leaves it out; dates, numbers and sorting then come out in the root locale.
  Choose it only for an app that shows no locale-formatted text.
- The prebuilt x64 hosts need a CPU at the x86-64-v3 level (AVX2), about 2013 and later.
- **Devtools.** A published build has none unless `"publishDevtools": true`. Keep it off for what
  users get: the inspector's local connection can evaluate JavaScript in the app. To inspect a
  release-like build, use `sk build`. `appDevtools` still exists in a build without them, so code
  that calls it needs no check.
- The installer's updates and the update channel are the app's own; Skathi has no updater.

## 3. Installers: `sk package`

```json
{
  "id": "com.example.notes",
  "package": {
    "publisher": "Example Ltd",
    "icon": "icon.png",
    "windows": { "formats": ["msix"], "msix": { "publisher": "CN=\"Example, Ltd.\", O=\"Example, Ltd.\", C=US" } },
    "macos": { "formats": ["dmg"] },
    "linux": { "formats": ["appimage"] }
  }
}
```

- Most keys default from the rest of the config. The icon is a square PNG of 512 px or more.
- `sk package` validates the whole section first and stops with every mistake, each with its key.
- `"nsis"` in the Windows `formats` writes a `setup.exe`, one-click unless `nsis.oneClick` is false. It
  is not a default: add it only when asked for a classic installer.
- A format is written on its own system: a DMG on a Mac, an AppImage on Linux, an NSIS setup on Windows.
  An MSIX can be written anywhere. Asked for a format this machine cannot write, say where it must
  run instead of working around it.
- Installers compare versions as numbers, so `1.4.0-beta.1` is packaged as `1.4.0`, with a warning.
- File types go in `fileAssociations`; an opened file arrives in `appLaunch.paths`. URL schemes go
  in `protocols`, at the top level and in the package both.
- `--no-build` packages what the last `sk publish` wrote; `--from <dir> --exe <file>` packages a
  folder built another way, such as a Rust program that embeds Skathi.

## 4. Signing

- Windows installs only a signed MSIX, and only when `package.windows.msix.publisher` equals the
  certificate's subject character for character, attribute order and quotes included. Copy it from
  the certificate: `(Get-PfxCertificate .\certificate.pfx).Subject`. A mismatch is `signtool` error
  `0x8007000B`.
- `sk build` and `sk publish` sign the Windows executables, `sk package` then signs the MSIX or the
  setup, and `sk sign` signs existing files. Providers: a PFX file, the Windows certificate store,
  Azure Key Vault. `--no-sign` skips configured signing for one run.
- **Never write a password, key or token into `sk.config.json` or a script.** A PFX password comes
  from the environment: `SK_SIGN_PFX_PASSWORD`, or the variable named by `passwordEnv`. If signing
  needs a secret that is not in the environment, stop and ask the owner for it.
- Signing a real release and uploading it anywhere are the owner's actions. Build and package
  locally; publish only when told to.

## 5. AOT

`sk publish --aot`, or `"aot": true`, compiles the app's JavaScript to machine code at build time.
It is experimental, Windows x64, Linux x64 and macOS arm64 only, and not faster than the JIT in Skathi's own
benchmark. Do not turn it on to "optimize" an app. When asked for it: `sk check` first, whose
`SK1xxx` findings are code that throws in an image, then read https://skathi.land/guides/aot.md.

## 6. Check what was built

Run the built program, not `sk dev`, and look at it with the `skathi-verify` skill. For a build with
devtools, `bunx sk ctl --app <name> ping` attaches to it by the `name` in `sk.config.json`. Check
that the assets load (a missing pack shows in `bunx sk ctl --app <name> logs`), and report the files
written, their sizes and what was and was not signed.

## Reference

- https://skathi.land/quick-start.md: build and publish.
- https://skathi.land/guides/packaging.md: every format, signing provider and option.
- https://skathi.land/devtools/release-builds.md: devtools in a shipped build.
- https://skathi.land/guides/aot.md
- https://skathi.land/embedding/shipping.md: shipping a Rust program that embeds Skathi.
