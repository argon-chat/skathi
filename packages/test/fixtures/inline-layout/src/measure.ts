/** Every element's boxes, `[x, y, w, h]` from the case's corner: its bounding box, then its fragments. */
export type Boxes = Record<string, Record<string, number[][]>>;

/** Evaluated in the app and in a browser alike. */
export const MEASURE = `JSON.stringify(Object.fromEntries([...document.querySelectorAll(".case")].map((c) => {
  const o = c.getBoundingClientRect();
  const box = (r) => [r.left - o.left, r.top - o.top, r.width, r.height].map((v) => Math.round(v * 100) / 100);
  return [c.id, Object.fromEntries([...c.querySelectorAll("[data-k]")].map((e) =>
    [e.getAttribute("data-k") + " " + e.tagName.toLowerCase(), [box(e.getBoundingClientRect()), ...[...e.getClientRects()].map(box)]]))];
})))`;

/** The boxes of each word of the elements that hold one text, read the same way. */
export const WORDS = `JSON.stringify(Object.fromEntries([...document.querySelectorAll(".case")].map((c) => {
  const o = c.getBoundingClientRect();
  const box = (r) => [r.left - o.left, r.top - o.top, r.width, r.height].map((v) => Math.round(v * 100) / 100);
  const words = (text) => [...text.data.matchAll(/\\S+/g)].flatMap((word) => {
    const range = document.createRange();
    range.setStart(text, word.index);
    range.setEnd(text, word.index + word[0].length);
    return [...range.getClientRects()].map(box);
  });
  const texts = [...c.querySelectorAll("[data-k]")].filter((e) => e.childNodes.length === 1 && e.firstChild.nodeType === 3);
  return [c.id, Object.fromEntries(texts.map((e) =>
    [e.getAttribute("data-k") + " " + e.tagName.toLowerCase() + " words", words(e.firstChild)]))];
})))`;
