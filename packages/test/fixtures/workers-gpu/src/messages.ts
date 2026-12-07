/** What the worker posts: the values the shader wrote, in a transferred buffer, or why it could not run. */
export type Outcome = { bytes: ArrayBuffer; workgroup: number; validation: string | null } | { failed: string };
