const label: string = "Größe: ½";
const data = import.meta.glob<{ name: string }>("./data/*.json", { eager: true });

export function failPlain(depth: number): string {
  if (depth > 2) return label + depth + Object.keys(data).join();
  throw new Error(`sk-map-plain-token ${label.length + depth}`);
}
