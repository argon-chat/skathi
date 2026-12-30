const targets = Object.entries({ Windows: "windows", Darwin: "macos", Linux: "linux" });

function freshArray(overload: unknown): boolean {
  if (typeof overload !== "object" || !overload || !("result" in overload)) return false;
  const { result } = overload;
  if (typeof result !== "object" || !result || !("type" in result)) return false;
  const { type } = result;
  return (
    typeof type === "object" &&
    !!type &&
    "freshness" in type &&
    type.freshness === "Yes" &&
    "parts" in type &&
    Array.isArray(type.parts) &&
    type.parts.some((part: unknown) => typeof part === "object" && !!part && "class" in part && part.class === "Array")
  );
}

export function entry(value: unknown, id: number) {
  if (
    typeof value !== "object" ||
    !value ||
    !("id" in value) ||
    value.id !== id ||
    !("token" in value) ||
    typeof value.token !== "string" ||
    !("name" in value) ||
    typeof value.name !== "string" ||
    !("holder" in value) ||
    !(value.holder === null || typeof value.holder === "string") ||
    !("instanceClass" in value) ||
    !(value.instanceClass === null || typeof value.instanceClass === "string") ||
    !("inheritsFrom" in value) ||
    !(value.inheritsFrom === null || typeof value.inheritsFrom === "string") ||
    !("sameObjectAs" in value) ||
    !(value.sameObjectAs === null || typeof value.sameObjectAs === "string") ||
    !("kind" in value) ||
    typeof value.kind !== "string" ||
    !("origin" in value) ||
    typeof value.origin !== "string" ||
    !("isSymbolName" in value) ||
    typeof value.isSymbolName !== "boolean" ||
    !("platforms" in value) ||
    !Array.isArray(value.platforms)
  )
    throw Error("Invalid AOT host entry at " + id);
  const platforms: unknown[] = value.platforms;
  return {
    id,
    token: value.token,
    name: value.name,
    holder: value.holder,
    instanceClass: value.instanceClass,
    sameObjectAs: value.sameObjectAs,
    inheritsFrom: value.inheritsFrom,
    symbol: value.isSymbolName,
    kind: value.kind,
    host: value.origin === "Host",
    targets: targets.filter(([platform]) => platforms.includes(platform)).map(([, os]) => os),
    freshArray: "overloads" in value && Array.isArray(value.overloads) && value.overloads.some(freshArray),
  };
}

export function hostTable(dump: unknown): string {
  if (
    typeof dump !== "object" ||
    !dump ||
    !("entries" in dump) ||
    !Array.isArray(dump.entries) ||
    !("classes" in dump) ||
    !Array.isArray(dump.classes)
  )
    throw Error("Missing host entries in the pinned AOT table");

  const classes = new Map<string, number>();
  dump.classes.forEach((value: unknown, id: number) => {
    if (
      typeof value !== "object" ||
      !value ||
      !("token" in value) ||
      typeof value.token !== "string" ||
      !("origin" in value)
    )
      throw Error("Invalid AOT class at " + id);
    if (value.origin === "Host") classes.set(value.token, id);
  });
  const entries = dump.entries.map(entry).filter((row) => !row.symbol && row.targets.length);
  const namespaces = new Set(entries.filter((row) => row.host && row.kind === "Function").map((row) => row.holder));
  const globals = new Map<string, string>();
  const constructors = new Map<string, number>();
  for (const row of entries) {
    if (row.holder !== "GlobalThis") continue;
    // The engine owns console, while the host provides its functions.
    if (!row.host && !(row.kind === "Namespace" && namespaces.has(row.token))) continue;
    if (row.kind === "Constructor") {
      const id = row.instanceClass === null ? undefined : classes.get(row.instanceClass);
      if (id === undefined) throw Error("Missing AOT host class for " + row.token);
      constructors.set(row.name, id);
    }
    globals.set(row.token, row.name);
  }
  const prototypes = new Map<string, string>();
  for (const row of entries) {
    if (!row.holder || row.name !== "prototype") continue;
    const owner = globals.get(row.holder);
    if (owner && constructors.has(owner)) prototypes.set(row.token, owner);
  }

  const cells: string[] = [];
  const arrays: string[] = [];
  for (const row of entries) {
    if (!row.holder) continue;
    let owner: string;
    if (globals.has(row.token)) {
      owner = "Global";
    } else {
      if (!row.host) continue;
      const global = globals.get(row.holder);
      const proto = prototypes.get(row.holder);
      if (global && (prototypes.has(row.token) || ["Function", "Method", "Accessor"].includes(row.kind))) {
        owner = "Static(" + JSON.stringify(global) + ")";
      } else if (proto && ["Method", "Accessor", "Constructor"].includes(row.kind)) {
        owner = "Prototype(" + JSON.stringify(proto) + ")";
        if (row.freshArray && row.kind === "Method")
          arrays.push(`        (${JSON.stringify(proto)}, ${JSON.stringify(row.name)}),`);
      } else continue;
    }
    if (row.targets.length < targets.length) {
      const conditions = row.targets.map((os) => `target_os = "${os}"`).join(", ");
      cells.push(`        #[cfg(${row.targets.length === 1 ? conditions : `any(${conditions})`})]`);
    }
    cells.push(`        (${row.id}, Owner::${owner}, ${JSON.stringify(row.name)}),`);
  }
  return [
    "pub(crate) mod host {",
    "    pub(crate) enum Owner {",
    "        Global,",
    "        Static(&'static str),",
    "        Prototype(&'static str),",
    "    }",
    "    pub(crate) const CLASSES: &[(u32, &str)] = &[",
    ...Array.from(constructors, ([name, id]) => `        (${id}, ${JSON.stringify(name)}),`),
    "    ];",
    "    #[rustfmt::skip]",
    "    pub(crate) const CELLS: &[(u32, Owner, &str)] = &[",
    ...cells,
    "    ];",
    "    pub(crate) const FRESH_ARRAY_METHODS: &[(&str, &str)] = &[",
    ...arrays,
    "    ];",
    "}",
  ].join("\n");
}
