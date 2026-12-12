declare module "native:context" {
  export function page(): number;
  export function posted(): boolean;
  export function granted(): string;
  export function denied(): string;
}
