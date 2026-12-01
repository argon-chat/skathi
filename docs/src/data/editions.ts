// Which shipped edition carries what. Anything not listed here is in every shipped edition, and its pages
// carry no edition label. Mirrors the feature list of iot/host/Cargo.toml against the defaults of
// crates/sk-app/Cargo.toml.

export type Edition = "desktop" | "iot";

export const editions: Readonly<Record<Edition, { label: string }>> = {
  desktop: { label: "Desktop" },
  iot: { label: "IoT" },
};

export const shipped: readonly Edition[] = ["desktop", "iot"];

const desktop: readonly Edition[] = ["desktop"];

/** Keys: `<reference>/<slug>` for one entry, `<reference>#<category>` for a whole group, `page:<id>` for a docs page. */
const limited: Readonly<Record<string, readonly Edition[]>> = {
  "web-platform/webgpu": desktop,
  "web-platform/spatial-audio": desktop,
  "web-platform/navigator-media-session": desktop,
  "web-platform/media-metadata": desktop,
  "web-platform/gamepad": desktop,
  "web-platform/navigator-connection": desktop,
  "web-platform/file-system-access": desktop,
  "web-platform/input-type-file": desktop,
  "web-platform/navigator-share": desktop,
  "web-platform/navigator-can-share": desktop,
  "web-platform/passkeys": desktop,
  "web-platform/navigator-set-app-badge": desktop,
  "web-platform/navigator-clear-app-badge": desktop,
  "web-platform/navigator-wake-lock": desktop,
  "app-api#Tray": desktop,
  "app-api#Notifications": desktop,
  "app-api#Global hotkeys": desktop,
  "app-api#Screen capture": desktop,
  "std#skathi:gpu": desktop,
  "std#skathi:network": desktop,
  "std#skathi:gamepad": desktop,
  "std/app-tray": desktop,
  "std/app-notifications": desktop,
  "std/app-hotkeys": desktop,
  "std/app-capture": desktop,
  "page:elements/iframe": desktop,
};

const label = (list: readonly Edition[] | undefined): readonly Edition[] | undefined =>
  list && list.length < shipped.length ? list : undefined;

/** The editions an API reference entry is in, when that is not every shipped edition. */
export function entryEditions(reference: string, entry: { slug: string; category: string }) {
  return label(limited[`${reference}/${entry.slug}`] ?? limited[`${reference}#${entry.category}`]);
}

/** The editions a docs page is about, when that is not every shipped edition. */
export const pageEditions = (id: string) => label(limited[`page:${id}`]);

/** The editions a `skathi:*` module is in, when that is not every shipped edition. */
export const moduleEditions = (name: string) => label(limited[`std#${name}`]);

/** "Desktop only", or "Desktop and IoT" once a third edition ships. */
export function editionText(list: readonly Edition[]): string {
  const names = list.map((id) => editions[id].label);
  return names.length === 1 ? `${names[0]} only` : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}
