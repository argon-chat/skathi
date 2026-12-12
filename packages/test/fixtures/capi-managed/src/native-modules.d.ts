declare module "native:users" {
  export interface User {
    id: number;
    name: string;
    bytes: Uint8Array;
  }
  export function count(): number;
  export function caller(): string;
  export function callerId(): number;
  export function cancelled(): Promise<boolean>;
  export function scope(): number;
  export function sum(a: number, b: number): number;
  export function fail(message: string): never;
  export function cycle(): never;
  export function get(id: number): Promise<User>;
  export function update(user: User): Promise<User>;
  export function name(): Promise<string>;
  export function hold(): Promise<boolean>;
  export function immediate(id: number): Promise<number>;
  export function on(event: "changed", handler: (user: User) => void): () => void;
  export function on(event: "done", handler: (count: number) => void): () => void;
}
