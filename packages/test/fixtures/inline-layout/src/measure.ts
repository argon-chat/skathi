/** Every element's boxes, `[x, y, w, h]` from the case's corner: its bounding box, then its fragments. */
export type Boxes = Record<string, Record<string, number[][]>>;

/** Evaluated in the app and in a browser alike. */
export const MEASURE = `JSON.stringify(Object.fromEntries([...document.querySelectorAll(".case")].map((c) => {
  const o = c.getBoundingClientRect();
  const box = (r) => [r.left - o.left, r.top - o.top, r.width, r.height].map((v) => Math.round(v * 100) / 100);
  return [c.id, Object.fromEntries([...c.querySelectorAll("[data-k]")].map((e) =>
    [e.getAttribute("data-k") + " " + e.tagName.toLowerCase(), [box(e.getBoundingClientRect()), ...[...e.getClientRects()].map(box)]]))];
})))`;
