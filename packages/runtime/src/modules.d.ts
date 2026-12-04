// Non-JS files an app imports for their side effect; the builder bundles them.

declare module "*.css" {}

/** A TOML document, as `TOML.parse` from `skathi:toml` reads it when the app starts. */
declare module "*.toml" {
  const document: Record<string, unknown>;
  export default document;
}

/** An audio worklet module, built into one classic script: the URL to give `audioWorklet.addModule()`. */
declare module "*?worklet" {
  const url: string;
  export default url;
}

/** A module worker of the file, built into one script with what it imports: `new MyWorker({ name })`. */
declare module "*?worker" {
  const WorkerConstructor: new <Send = unknown, Receive = unknown>(options?: {
    name?: string;
  }) => Worker<Send, Receive>;
  export default WorkerConstructor;
}

/** The same as `?worker`: the bundle ships with the app rather than inside the importing module. */
declare module "*?worker&inline" {
  const WorkerConstructor: new <Send = unknown, Receive = unknown>(options?: {
    name?: string;
  }) => Worker<Send, Receive>;
  export default WorkerConstructor;
}

/** The URL of the file's module worker bundle: `new Worker(url, { type: "module" })`. */
declare module "*?worker&url" {
  const url: string;
  export default url;
}
