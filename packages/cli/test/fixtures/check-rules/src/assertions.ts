interface User {
  id: number;
  name: string;
}
declare const row: string[];
declare const loose: unknown;
declare const either: User | string;
export const doubled = row as unknown as User;
export const throughAny = row as any as User;
export const angled = <User>(<unknown>row);
export const parsed = JSON.parse("{}") as User;
export const fromUnknown = loose as User;
export const narrowed = either as User;
const counts = new Map<string, number>();
export const total = counts.get("a")! + 1;
let late!: number;
export class Box {
  value!: string;
}
export function catchAll(callback: Function, options: Object, extra: {}): void {
  void [callback, options, extra, late];
}
export const inferred = JSON.parse("[]");
export async function load(response: Response): Promise<User[]> {
  const body = await response.json();
  for (const entry of JSON.parse("[]")) void entry;
  const { id } = JSON.parse("{}");
  return [body, id];
}
export const explicit = JSON.parse("{}") as any;

// Nothing below may be reported.
export const modes = ["a", "b"] as const;
const user: User = { id: 1, name: "Ada" };
export const widened = user as { id: number };
export const opened = user as unknown;
export const first = row[0]!;
export type Constrained<T extends {}> = T;
export const handlers: Record<string, Function> = {};
export function caught(): string {
  try {
    return row.join();
  } catch (error) {
    return String(error);
  }
}
export const typedParse: User = JSON.parse("{}");
const point = { id: 1 };
export const chained = (point as { id: number }) as { id: number; name: string };
