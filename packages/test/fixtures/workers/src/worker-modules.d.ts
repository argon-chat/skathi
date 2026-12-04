/** A `?worker` import: Vite's constructor of a module worker. */
declare module "*?worker" {
  const WorkerConstructor: new (options?: { name?: string }) => {
    onmessage: ((event: MessageEvent) => void) | null;
    onerror: ((event: { message: string }) => void) | null;
    postMessage(message: unknown): void;
    terminate(): void;
  };
  export default WorkerConstructor;
}
