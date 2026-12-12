declare module "native:contract" {
  export function echo<T>(arg: T): T;
  export function echo(): undefined;
  export function identity(): { id: number; name: string; app: boolean };
  export function fail(data: unknown): never;
  export function invalid(): never;
  export function later(index: number): Promise<Uint8Array>;
  export function pending(): Promise<never>;
  export function immediate<T>(value: T): Promise<T>;
  export function unsuccessful(value?: unknown): Promise<never>;
  export function on(event: "tick" | "done", handler: (data: Uint8Array) => void): () => void;
}
