export type Ask = { kind: "run" | "echo"; port: number } | { kind: "listen" };

export interface Report {
  fs: { read: string; walked: string[]; watched: boolean };
  image: { size: number[]; pixels: number[] };
  process: { stdout: string; code: number | null };
  ffi: {
    strlen: string;
    abs: number;
    sorted: number[];
    pool: { calls: number } | null;
  };
  network: { echo: string; online: string; type: string };
}

export type Reply = { report: Report } | { echo: string } | { listening: true } | { heard: string[] };

export interface Held {
  pid: number;
  path: string;
}
