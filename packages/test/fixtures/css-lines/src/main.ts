import { createApp, h } from "@skathi-native/runtime";

const box = (x: number, y: number, style: string, text = "") =>
  h("div", { style: `position:absolute;left:${x}px;top:${y}px;width:88px;height:36px;${style}` }, text);
const styles = ["solid", "wavy", "dashed", "dotted", "double"];
const line = (x: number, y: number, style: string) =>
  box(
    x,
    y,
    `width:240px;height:44px;font-size:23px;line-height:36px;color:black;text-decoration-color:red;${style}`,
    "MMMMMMMMMM",
  );
createApp({
  render: () =>
    h("div", { style: "width:600px;height:520px;background:white" }, [
      ...[1, 2, 4, 8].flatMap((w, i) =>
        [0, 1, 2, 3].map((row) =>
          box(
            96 * i,
            40 * row,
            `border:${w}px ${row < 2 ? "dotted" : "double"} black;border-radius:${row % 2 ? 14 : 0}px`,
          ),
        ),
      ),
      h("textarea", {
        id: "words",
        rows: 3,
        value: "mm mm\nmm mm mmmmmm",
        style:
          "position:absolute;left:120px;top:170px;width:96px;height:66px;padding:0;border:none;font-size:16px;line-height:22px;text-align:justify;background:white;color:black",
      }),
      box(416, 8, "outline:4px dotted black"),
      box(416, 64, "outline:6px double black"),
      box(414, 128, "border:4px dotted black;transform:rotate(30deg)"),
      box(6, 186, "border:6px solid black;border-top-style:dotted;border-bottom-style:double"),
      ...styles.flatMap((style, i) =>
        [2, 4].map((w, j) =>
          line(
            10 + 280 * j,
            240 + 46 * i,
            `text-decoration-line:underline;text-decoration-style:${style};text-decoration-thickness:${w}px`,
          ),
        ),
      ),
      line(10, 470, "text-decoration-line:underline overline;text-decoration-thickness:2px"),
      line(290, 470, "text-decoration-line:overline line-through;text-decoration-thickness:2px"),
    ]),
}).mount();
