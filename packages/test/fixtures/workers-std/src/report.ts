export interface Report {
  binary: number;
  collections: number;
  encoding: string;
  intrinsics: number;
  memory: number;
  numeric: number;
  os: boolean;
  runtime: boolean;
  gc: boolean;
  text: number[];
  time: number;
  toml: number;
  units: number;
  settings: string;
}

export interface Failed {
  failed: string;
}
