import { OK, PLAN, all, importLine, os, section } from "./shared";

const IMPORT = importLine("appLaunch");
const UNTRUSTED = "Arguments and URLs come from whoever started the app: treat them as untrusted input.";
const PROTOCOL_PLATFORMS = os(OK, OK, PLAN);
const PROTOCOL_ELSEWHERE =
  "On Linux, `registerProtocol()` throws an `Error` named `NotSupportedError`, and the other two return `false`: not implemented yet.";

export const launch = section("Launch", [
  {
    slug: "app-launch",
    name: "appLaunch",
    kind: "property",
    summary:
      "How this process was started (command line, working folder, deep link, file arguments), the single-instance lock, and the `launch` event for later launches.",
    platforms: all(OK),
    syntax: `${IMPORT}

readonly appLaunch.argv: readonly string[]
readonly appLaunch.cwd: string
readonly appLaunch.url: string | null
readonly appLaunch.paths: readonly string[]
readonly appLaunch.singleInstance: boolean
appLaunch.registerProtocol(scheme: string): void
appLaunch.unregisterProtocol(scheme: string): boolean
appLaunch.isProtocolRegistered(scheme: string): boolean
appLaunch.addEventListener("launch", listener)`,
    notes: [
      "The web's `launchQueue.setConsumer()` receives the same launches as `LaunchParams` (`targetURL`, and `files` as file handles). `appLaunch` adds what a browser cannot say: the raw command line, the working folder and the lock.",
      'The launch identity, `"singleInstance"`, `"raiseOnSecondInstance"` and `"protocols"` are set in `sk.config.json`. See [singleInstance](/window-api/config-single-instance/).',
      UNTRUSTED,
      "A reload is not a launch: the values stay those of the process, and no event fires.",
    ],
    examples: [
      {
        title: "Open the files the app was started with, and later ones",
        lang: "ts",
        code: `import { appLaunch, appWindow } from "skathi:app";
import type { SkLaunchEvent } from "@skathi-native/runtime";

export function handleLaunches(open: (path: string) => void): void {
  appLaunch.paths.forEach(open);
  appLaunch.addEventListener("launch", (event) => {
    (event as SkLaunchEvent).paths.forEach(open);
    appWindow.show();
  });
}`,
        note: 'Needs `"singleInstance": true` for a later launch from the command line to reach this process; on macOS files opened from Finder arrive without it.',
      },
    ],
    related: ["launch-argv", "launch-url", "launch-single-instance", "launch-event", "launch-register-protocol"],
    aliases: ["process.argv", "requestSingleInstanceLock", "second-instance", "deep link", "launchQueue"],
  },
  {
    slug: "launch-argv",
    name: "appLaunch.argv / cwd / paths",
    kind: "property",
    summary:
      "The raw command line of this process, the folder it was started in, and the arguments that name existing files or folders.",
    platforms: all(OK),
    syntax:
      "readonly appLaunch.argv: readonly string[]\nreadonly appLaunch.cwd: string\nreadonly appLaunch.paths: readonly string[]",
    notes: [
      "`argv` is the whole command line, the executable first, host flags included; the arrays are frozen.",
      "`paths` holds the app's own arguments (host flags left out) that exist on disk, made absolute against `cwd`. Arguments starting with `-` and URLs are skipped.",
      'On macOS a document does not arrive on the command line: the files the app is started with from Finder ("Open With", a double click on an associated file, a drop on the Dock icon) are added to `paths` and to `launchQueue`\'s `LaunchParams.files`. Files opened that way while the app runs arrive as a `launch` event with `source: "open-file"`, and so do the starting files when macOS sends them after the app has read its launch; `launchQueue` gets them either way.',
      "`cwd` is the working directory at startup, absolute.",
      UNTRUSTED,
    ],
    examples: [
      {
        title: "Read a --profile option",
        lang: "ts",
        code: `import { appLaunch } from "skathi:app";

const at = appLaunch.argv.indexOf("--profile");
export const profile = (at >= 0 && appLaunch.argv[at + 1]) || "default";`,
      },
    ],
    edgeCases: ["A path is checked once at startup: it may be gone by the time the app opens it."],
    related: ["app-launch", "launch-event"],
    aliases: ["process.argv", "process.cwd", "command line"],
  },
  {
    slug: "launch-url",
    name: "appLaunch.url",
    kind: "property",
    summary: "The deep link (`myapp://…`) this process was started for, or `null`.",
    platforms: os(OK, OK, PLAN),
    syntax: "readonly appLaunch.url: string | null",
    notes: [
      'Set when Windows started the app for a scheme registered with `registerProtocol()` or the `"protocols"` key. The URL is taken whole from the command line, so quotes and spaces in it arrive unchanged.',
      'A command-line argument whose scheme is in `"protocols"` is the link too, on every platform: a Linux desktop entry for an app that also opens files passes links that way. Its text stays in `argv` as well; an argument with any other scheme is only in `argv`.',
      'On macOS a link to a scheme of the bundle\'s `CFBundleURLTypes` (`"protocols"`) arrives from the system rather than the command line: one opened while the app runs is a `launch` event, with or without `singleInstance`. macOS often sends the link that starts the app only after the app has finished launching, so it can be `appLaunch.url` or the first `launch` event. `launchQueue` gets it either way: read deep links there.',
      'With `singleInstance`, a link opened while the app runs arrives as a `launch` event with `source: "open-url"` and `url` instead.',
      UNTRUSTED,
    ],
    examples: [
      {
        title: "Route a deep link",
        lang: "ts",
        code: `import type { SkLaunchEvent } from "@skathi-native/runtime";
import { appLaunch } from "skathi:app";

function route(link: string | null, go: (path: string) => void): void {
  if (!link || !URL.canParse(link)) return;
  const url = new URL(link);
  const id = url.pathname.slice(1);
  if (url.protocol === "notes:" && url.hostname === "note" && /^[\\w-]+$/.test(id)) go(\`/note/\${id}\`);
}

export function deepLinks(go: (path: string) => void): void {
  route(appLaunch.url, go);
  appLaunch.addEventListener("launch", (e) => route((e as SkLaunchEvent).url, go));
}`,
      },
    ],
    limitations: ["On Linux, no scheme is registered."],
    related: ["launch-register-protocol", "launch-event", "app-launch"],
    aliases: ["deep link", "open-url", "protocol handler", "custom URL scheme"],
  },
  {
    slug: "launch-single-instance",
    name: "appLaunch.singleInstance",
    kind: "property",
    summary:
      'Whether this process holds the single-instance lock: `"singleInstance": true` is set and it was the first to start.',
    platforms: all(OK),
    platformSince: { macos: "0.3.0" },
    syntax: "readonly appLaunch.singleInstance: boolean",
    notes: [
      'With `"singleInstance": true` in `sk.config.json`, a second launch hands its command line, working folder and URL to the running process and exits before it opens a window. The running one gets a `launch` event and, unless `"raiseOnSecondInstance": false`, its window is brought to the front.',
      "`false` when the key is not set, when the environment variable `SK_SINGLE_INSTANCE` is `0` or `off`, in the devtools inspector, or when the lock could not be taken (the app then runs as a separate instance and says why on stderr).",
      'The lock is per user and per app identity (`"id"`, else the app name), so two development copies of one app share it.',
      "It works on Windows, Linux and, macOS.",
    ],
    examples: [
      {
        title: "Say how the app was started",
        lang: "ts",
        code: `import { appLaunch } from "skathi:app";

console.log(appLaunch.singleInstance ? "Single instance: later launches come here." : "Running as a separate instance.");`,
      },
    ],
    edgeCases: [
      "A second launch that gets no answer within 5 s exits without starting a second copy; so does one that finds the lock held by a process that is not this app.",
      "A launch while the app is quitting waits for it to exit and then becomes the new instance.",
    ],
    related: ["launch-event", "app-launch"],
    aliases: ["requestSingleInstanceLock", "single instance", "singleInstance"],
  },
  {
    slug: "launch-event",
    name: "appLaunch launch event",
    kind: "event",
    summary: "Fires in the running app when the app is started again and the second launch is handed over.",
    platforms: all(OK),
    platformSince: { macos: "0.3.0" },
    syntax: `appLaunch.addEventListener("launch", (event: SkLaunchEvent) => void)

interface SkLaunchEvent extends Event {
  readonly argv: readonly string[];
  readonly cwd: string;
  readonly url: string | null;
  readonly paths: readonly string[];
  readonly source: "second-instance" | "open-url" | "open-file";
}`,
    notes: [
      "`argv`, `cwd` and `url` are the second launch's; `paths` are its file arguments resolved against its own working folder.",
      '`source` is `"open-url"` when the launch carries a link to a registered scheme, `"open-file"` when macOS asks the running app to open files (Finder, Open With, the Dock icon), and `"second-instance"` otherwise. For the two that come from macOS itself, `argv` is empty and `cwd` is `""`. A click on the Dock icon with no window shows the window without an event.',
      "After the event, `launchQueue`'s consumer receives the same launch as `LaunchParams`.",
      'The window is also brought to the front, unless `"raiseOnSecondInstance"` is `false`, either process runs with `SK_WINDOW_FOCUS=never`, or `SK_LAUNCH_RAISE=off` is set.',
      UNTRUSTED,
    ],
    examples: [
      {
        title: "Show the window again when the user starts the app",
        lang: "vue",
        code: `<script setup lang="ts">
import { onUnmounted, ref } from "vue";
import type { SkLaunchEvent } from "@skathi-native/runtime";
import { appLaunch, appWindow } from "skathi:app";

const opened = ref<string[]>([]);
function onLaunch(event: Event) {
  opened.value.push(...(event as SkLaunchEvent).paths);
  appWindow.show();
}
appLaunch.addEventListener("launch", onLaunch);
onUnmounted(() => appLaunch.removeEventListener("launch", onLaunch));
</script>

<template>
  <li v-for="path in opened" :key="path">{{ path }}</li>
</template>`,
      },
    ],
    limitations: [
      'Fires for a second launch only with `"singleInstance": true`: otherwise each launch is its own process. On macOS files and links the system opens the app with arrive without it, since macOS keeps one instance of a bundle.',
    ],
    related: ["launch-single-instance", "launch-url", "app-launch"],
    aliases: ["second-instance", "SkLaunchEvent", "open-file"],
  },
  {
    slug: "launch-register-protocol",
    name: "appLaunch.registerProtocol()",
    kind: "method",
    summary: "Makes links with a custom scheme (`notes://…`) start this app, for the current user.",
    platforms: PROTOCOL_PLATFORMS,
    syntax: "appLaunch.registerProtocol(scheme: string): void",
    params: [
      {
        name: "scheme",
        type: "string",
        description:
          "A letter, then up to 62 letters, digits, `+`, `-` or `.`. Case, a trailing `:` and `//` are ignored.",
      },
    ],
    returns: "`undefined`.",
    notes: [
      "A link then starts the app with the URL, which arrives as `appLaunch.url`, or as a `launch` event when the app is already running (on Windows, with `singleInstance`).",
      "On Windows it writes the scheme under `HKEY_CURRENT_USER\\Software\\Classes`: no administrator rights.",
      'On Windows a packaged app registers the schemes listed in `"protocols"` in `sk.config.json` by itself at every start; call this only for a scheme the user turns on at run time.',
      'On macOS the bundle must declare the scheme: list it in `"protocols"`, which `sk build` and `sk dev` write to `CFBundleURLTypes`, or in the Info.plist of a bundle of your own. macOS then knows the app as one that can open the links, and this call makes it the user\'s default among the apps that declare the scheme, taking it over from another one.',
      "On macOS the change is in effect when the call returns. If macOS asks the user first, the call does not wait for the answer: an advisory says that links do not open the app yet, and `isProtocolRegistered()` tells when they do.",
      "In a development host it points the scheme at the development build and prints an advisory; unregister it when done.",
    ],
    examples: [
      {
        title: "An opt-in link handler",
        lang: "ts",
        code: `import { appLaunch } from "skathi:app";

export function setLinkHandler(on: boolean): boolean {
  if (on) appLaunch.registerProtocol("notes");
  else appLaunch.unregisterProtocol("notes");
  return appLaunch.isProtocolRegistered("notes");
}`,
      },
    ],
    edgeCases: [
      "It throws a `TypeError` for an invalid scheme; for a reserved one (`http`, `https`, `file`, `ftp`, `mailto`, `tel`, `data`, `blob`, `javascript`, `about`, `vbscript`, `search-ms`, any `ms-*`); on Windows, for a scheme registered to another app, which Skathi never takes over; and in an MSIX-packaged app, which declares its protocols in its manifest instead.",
      "On macOS it also throws a `TypeError` when the app does not run from a bundle, when the bundle does not declare the scheme, and when the app is in a temporary folder, where macOS does not offer it for links.",
      "With several copies of one app on a Mac, macOS chooses the copy that opens the links.",
      'On Windows, without `"singleInstance": true`, every link starts a new process.',
    ],
    limitations: [PROTOCOL_ELSEWHERE],
    related: ["launch-unregister-protocol", "launch-is-protocol-registered", "launch-url"],
    aliases: ["setAsDefaultProtocolClient", "protocol handler", "custom URL scheme", "deep link"],
  },
  {
    slug: "launch-unregister-protocol",
    name: "appLaunch.unregisterProtocol()",
    kind: "method",
    summary: "Stops links with a custom scheme from opening this app.",
    platforms: PROTOCOL_PLATFORMS,
    syntax: "appLaunch.unregisterProtocol(scheme: string): boolean",
    params: [{ name: "scheme", type: "string", description: "The scheme, as given to `registerProtocol()`." }],
    returns:
      "`true` when links no longer open this app; `false` when they did not before, still do, or the scheme is invalid.",
    notes: [
      "It never removes another app's registration, nor on Windows what the app's installer registered for every user: links keep opening the app and the call returns `false`.",
      "On macOS a bundle cannot withdraw a scheme it declares, so the call makes another app that declares it the default. When no other app does, links keep opening this one and the call returns `false`; they stop when the app is deleted, or when a build without the scheme replaces it.",
      "On Windows, running the executable with `--sk-unregister-protocols` removes every scheme that is registered to the app for the current user and exits, for an uninstaller of yours; the one `sk package` writes does this itself.",
    ],
    examples: [
      {
        title: "Clean up a development registration",
        lang: "ts",
        code: `import { appLaunch } from "skathi:app";

if (appLaunch.unregisterProtocol("notes")) console.log("notes:// no longer opens this build.");`,
      },
    ],
    limitations: [PROTOCOL_ELSEWHERE],
    related: ["launch-register-protocol", "launch-is-protocol-registered"],
    aliases: ["removeAsDefaultProtocolClient"],
  },
  {
    slug: "launch-is-protocol-registered",
    name: "appLaunch.isProtocolRegistered()",
    kind: "method",
    summary: "Whether links with a custom scheme open this app for the current user.",
    platforms: PROTOCOL_PLATFORMS,
    syntax: "appLaunch.isProtocolRegistered(scheme: string): boolean",
    params: [{ name: "scheme", type: "string", description: "The scheme to check." }],
    returns:
      "`true` only when the scheme opens this app; `false` when it is free, belongs to another app, or is invalid.",
    notes: [
      "On macOS an app that is the only one to declare the scheme opens its links without `registerProtocol()`, so this can be `true` from the start. `false` also means that links open another copy of the app.",
    ],
    examples: [
      {
        title: "A checkbox that shows the real state",
        lang: "vue",
        code: `<script setup lang="ts">
import { ref } from "vue";
import { appLaunch } from "skathi:app";

const registered = ref(appLaunch.isProtocolRegistered("notes"));
function toggle() {
  if (registered.value) appLaunch.unregisterProtocol("notes");
  else appLaunch.registerProtocol("notes");
  registered.value = appLaunch.isProtocolRegistered("notes");
}
</script>

<template>
  <label><input type="checkbox" :checked="registered" @change="toggle" /> Open notes:// links with this app</label>
</template>`,
      },
    ],
    limitations: [PROTOCOL_ELSEWHERE],
    related: ["launch-register-protocol", "launch-unregister-protocol"],
    aliases: ["isDefaultProtocolClient"],
  },
]);
