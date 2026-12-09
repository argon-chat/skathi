import type { Paint } from "./term";

export interface Frame {
  paint: Paint;
  unicode: boolean;
  /** Columns the output may take; a table wider than this shortens its `shrink` column. */
  width?: number | undefined;
}

export interface Column {
  title: string;
  align?: "left" | "right";
  /** The one column cut in the middle when the table is wider than the terminal. */
  shrink?: boolean;
}

const ANSI = /\x1b\[[0-9;]*m/g;
const visible = (text: string) => [...text.replace(ANSI, "")].length;

function pad(text: string, width: number, align: "left" | "right" = "left"): string {
  const fill = " ".repeat(Math.max(0, width - visible(text)));
  return align === "right" ? fill + text : text + fill;
}

function cut(text: string, width: number, ellipsis: string): string {
  const chars = [...text.replace(ANSI, "")];
  if (chars.length <= width) return text;
  if (width <= ellipsis.length) return chars.slice(0, width).join("");
  const keep = width - ellipsis.length;
  const head = Math.ceil(keep / 2);
  return chars.slice(0, head).join("") + ellipsis + chars.slice(chars.length - (keep - head)).join("");
}

function glyphs(unicode: boolean) {
  return unicode
    ? { tl: "╭", tr: "╮", bl: "╰", br: "╯", h: "─", v: "│", lt: "├", rt: "┤", tt: "┬", bt: "┴", x: "┼", dots: "…" }
    : { tl: "+", tr: "+", bl: "+", br: "+", h: "-", v: "|", lt: "+", rt: "+", tt: "+", bt: "+", x: "+", dots: "..." };
}

function topBorder(title: string, inner: number, frame: Frame): string {
  const g = glyphs(frame.unicode);
  const label = ` ${title} `;
  const start = Math.max(0, Math.floor((inner - visible(label)) / 2));
  const edge = frame.paint.blue;
  return (
    edge(g.tl + g.h.repeat(start)) +
    frame.paint.bold(label) +
    edge(g.h.repeat(Math.max(0, inner - start - visible(label))) + g.tr)
  );
}

/** A rounded panel of label/value rows under a title, as a summary above a table. */
export function panel(title: string, rows: [string, string][], frame: Frame): string {
  const g = glyphs(frame.unicode);
  const labelWidth = Math.max(...rows.map(([k]) => visible(k)));
  let lines = rows.map(([k, v]) => `${frame.paint.dim(pad(k, labelWidth))}  ${v}`);
  let inner = Math.max(visible(title) + 4, ...lines.map((l) => visible(l) + 2));
  if (frame.width && inner + 2 > frame.width) {
    inner = Math.max(visible(title) + 4, frame.width - 2);
    lines = rows.map(([k, v]) => `${frame.paint.dim(pad(k, labelWidth))}  ${cut(v, inner - labelWidth - 4, g.dots)}`);
  }
  const side = frame.paint.blue(g.v);
  return [
    topBorder(title, inner, frame),
    ...lines.map((l) => `${side} ${pad(l, inner - 2)} ${side}`),
    frame.paint.blue(g.bl + g.h.repeat(inner) + g.br),
  ].join("\n");
}

/** A rounded table with its title in the top border, a header row and one line per row. */
export function table(title: string, columns: Column[], rows: string[][], frame: Frame): string {
  const g = glyphs(frame.unicode);
  const widths = columns.map((c, i) => Math.max(visible(c.title), ...rows.map((r) => visible(r[i] ?? ""))));
  const total = () => widths.reduce((a, w) => a + w + 3, 1);
  const shrink = columns.findIndex((c) => c.shrink);
  let body = rows;
  if (frame.width && shrink >= 0 && total() > frame.width) {
    widths[shrink] = Math.max(visible(columns[shrink]!.title), widths[shrink]! - (total() - frame.width), 8);
    body = rows.map((r) => r.map((cell, i) => (i === shrink ? cut(cell, widths[shrink]!, g.dots) : cell)));
  }
  const side = frame.paint.dim(g.v);
  const line = (cells: string[]) =>
    side + cells.map((cell, i) => ` ${pad(cell, widths[i]!, columns[i]!.align)} `).join(side) + side;
  const rule = (l: string, m: string, r: string) =>
    frame.paint.dim(l + widths.map((w) => g.h.repeat(w + 2)).join(m) + r);
  const indent = " ".repeat(Math.max(0, Math.floor((total() - visible(title)) / 2)));
  return [
    indent + frame.paint.cyan(frame.paint.bold(title)),
    rule(g.tl, g.tt, g.tr),
    line(columns.map((c) => frame.paint.bold(c.title))),
    rule(g.lt, g.x, g.rt),
    ...body.map(line),
    rule(g.bl, g.bt, g.br),
  ].join("\n");
}
