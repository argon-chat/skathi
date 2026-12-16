import { createApp, h, ref } from "@skathi-native/runtime";

const masks = [
  "linear-gradient(to top,black 50%,transparent)",
  "linear-gradient(to left,black 75%,transparent), linear-gradient(to right,black 75%,transparent)",
  "radial-gradient(ellipse farthest-corner at center,black 50%,transparent)",
  "conic-gradient(from 0deg,black 75%,transparent)",
];
const spaces = [
  "srgb",
  "srgb-linear",
  "oklab",
  "oklch shorter hue",
  "oklch longer hue",
  "oklch increasing hue",
  "oklch decreasing hue",
  "hsl",
  "hwb",
  "lab",
  "lch",
];
const red = ref(true);
const cell = (x: number, y: number, style: string, id?: string) =>
  h("div", {
    id,
    style: `position:absolute;left:${x}px;top:${y}px;width:100px;height:100px;background:black;${style}`,
  });
createApp({
  render: () =>
    h("div", { style: "width:600px;height:520px;background:white" }, [
      cell(0, 0, "background:linear-gradient(to right in oklab, oklch(58.5% .233 277.117), oklch(65.6% .241 354.308))"),
      ...masks.map((mask, i) =>
        cell((i + 1) * 100, 0, `mask-image:${mask},linear-gradient(white,white);mask-composite:intersect`),
      ),
      ...[2, 3].flatMap((n) =>
        ["add", "subtract", "intersect", "exclude"].map((op, i) =>
          cell(
            i * 100,
            (n - 1) * 100,
            `mask-image:linear-gradient(to right,black,transparent),linear-gradient(to bottom,transparent,black)${n === 3 ? ",linear-gradient(#0006,#0006)" : ""};mask-composite:${op}`,
          ),
        ),
      ),
      ...["border-box", "padding-box", "content-box", "no-clip"].map((box, i) =>
        cell(
          400 + (i % 2) * 100,
          100 + Math.floor(i / 2) * 100,
          `box-sizing:border-box;border:10px solid black;padding:10px;mask-image:linear-gradient(to right,black,transparent);mask-repeat:no-repeat;mask-origin:${i === 3 ? "content-box" : box};mask-clip:${box}`,
        ),
      ),
      ...spaces.map((space, i) =>
        cell(
          (i % 5) * 110,
          304 + Math.floor(i / 5) * 24,
          `width:101px;height:20px;background:linear-gradient(to right in ${space},red,blue)`,
        ),
      ),
      cell(110, 352, "width:101px;height:20px;background:linear-gradient(to right in srgb,red,transparent)"),
      cell(
        220,
        352,
        "width:101px;height:20px;background:linear-gradient(to right in oklch,oklch(.6 .1 none),oklch(.6 .1 130))",
      ),
      cell(330, 352, "width:101px;height:20px;background:oklch(.6 .1 130)"),
      ...["alpha", "luminance"].map((mode, i) =>
        h(
          "svg",
          {
            width: "60",
            height: "60",
            viewBox: "0 0 60 60",
            style: `position:absolute;left:${160 + i * 80}px;top:400px;width:60px;height:60px`,
          },
          [
            h("defs", {}, [
              h("mask", { id: mode, style: `mask-type:${mode}` }, [
                h("rect", { width: "60", height: "60", fill: "black" }),
              ]),
            ]),
            h("rect", { width: "60", height: "60", mask: `url(#${mode})`, fill: "red" }),
          ],
        ),
      ),
      cell(
        320,
        400,
        "mask-image:linear-gradient(to right,black,transparent),url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='100' height='100'%3E%3Crect width='100' height='50'/%3E%3C/svg%3E\");mask-composite:intersect",
      ),
      cell(
        440,
        400,
        "mask-image:linear-gradient(black,black),none,linear-gradient(black,black);mask-composite:intersect,subtract",
      ),
      cell(150, 378, "width:102px;height:20px;background:linear-gradient(to right in srgb,red,25%,blue)"),
      cell(260, 378, "width:101px;height:20px;background:linear-gradient(to right in srgb,red,blue 50%,lime 50%)"),
      cell(
        370,
        378,
        "width:101px;height:20px;background:linear-gradient(to right in oklch longer hue,oklch(.65 .1 none),oklch(.65 .1 none))",
      ),
      cell(480, 378, "width:101px;height:20px;background:oklch(.65 .1 0)"),
      ...["border-box", "padding-box"].map((clip, i) =>
        cell(
          10 + 45 * i,
          470,
          "width:40px;height:40px;mask-image:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='100' height='50'%3E%3Crect width='100' height='50'/%3E%3C/svg%3E\");mask-size:40px 40px;mask-clip:" +
            clip,
        ),
      ),
      cell(
        100,
        470,
        "width:40px;height:40px;mask:linear-gradient(white,white) content-box,linear-gradient(black,black) luminance;-webkit-mask-composite:destination-out",
      ),
      cell(
        150,
        470,
        "width:60px;height:40px;mask-image:linear-gradient(white,white);mask-size:auto 10px;mask-repeat:no-repeat",
      ),
      cell(
        255,
        470,
        "width:60px;height:40px;border:6px solid black;mask-image:linear-gradient(black,black),linear-gradient(black,black);mask-mode:luminance;mask-clip:content-box,border-box;mask-composite:exclude",
      ),
      h("div", { style: "position:absolute;left:540px;top:470px;width:50px;height:40px;overflow:hidden" }, [
        cell(
          -60,
          0,
          "width:60px;height:40px;transform:translateX(60px);mask-image:linear-gradient(white,white);mask-clip:no-clip",
        ),
      ]),
      cell(
        215,
        470,
        "width:35px;height:40px;mask-image:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='10'%3E%3Crect width='10' height='10'/%3E%3C/svg%3E\");mask-size:0px 10px",
      ),
      h("div", {
        id: "rings",
        onClick: () => (red.value = !red.value),
        style: `position:absolute;left:40px;top:400px;width:80px;height:60px;color:${red.value ? "red" : "blue"};box-shadow:0 0 0 5px currentColor,inset 0 0 0 5px currentColor;text-shadow:0 1px currentColor`,
      }),
    ]),
}).mount();
