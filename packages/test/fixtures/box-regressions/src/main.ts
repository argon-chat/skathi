import { createApp, h } from "@skathi-native/runtime";
import "./style.css";

const svg = (id: string, style: string) =>
  h("svg", { id, viewBox: "0 0 120 40", style }, [
    h("rect", { width: "120", height: "40", fill: "#eee" }),
    h("circle", { id: id + "-dot", cx: 10, cy: 10, r: 6 }),
  ]);

createApp({
  render: () =>
    h("main", [
      h("section", { style: "width: 240px" }, [
        svg("wide", "width:240px;height:auto"),
        svg("tall", "width:auto;height:60px"),
        svg("natural", "width:auto;height:auto"),
        svg("percent", "width:100%;height:auto"),
        svg("override", "width:120px;height:auto;aspect-ratio:2"),
        h("svg", { id: "attrs", width: "80", height: "40", style: "width:100px;height:auto" }),
        h("div", { id: "observed" }),
        h("div", { style: "display:block;width:210px" }, [svg("blockSvg", "display:block")]),
        svg("stretchSvg", "display:block;align-self:stretch"),
        h("svg", { id: "paddedSvg", style: "width:140px;height:60px;padding:8px 12px;border:2px solid" }),
        h("div", { id: "lateFont", style: "font:16px Arial, LateFace" }, "Latin"),
        h("div", { id: "contentSizing", style: "box-sizing:content-box;width:40px;padding:3px" }),
        h("div", { id: "origin", class: "scale" }),
        h("div", { id: "fixed", class: "scale" }),
        ...["Manrope, 'sylfaen', sans-serif", "Sylfaen", "Missing, 'SYLFAEN', sans-serif"].map((family, i) =>
          h("div", { id: "font" + i, style: "font:20px/24px " + family }, "Հայերեն"),
        ),
        h("div", { id: "latin", style: "font:20px/24px Manrope" }, "Latin"),
      ]),
      h("section", { style: "width: 330px" }, [
        ...[1, 2, 4].flatMap((w) =>
          ["square", "round", "top"].map((kind) =>
            h("div", {
              class: "dash",
              id: kind + w,
              style:
                (kind === "top" ? "border-top" : "border") +
                ": " +
                w +
                "px dashed black;" +
                (kind === "round" ? "border-radius:8px" : ""),
            }),
          ),
        ),
        h("div", { id: "outline", class: "dash", style: "outline:2px dashed black;outline-offset:2px" }),
        h("form", { id: "form" }, [h("input", { id: "height", value: "HH", style: "height:48px" })]),
        h("input", { id: "minimum", value: "HH", style: "min-height:48px" }),
        h("div", { style: "display:flex;height:48px;align-items:stretch" }, [
          h("input", { id: "stretch", value: "HH" }),
        ]),
        h("input", { id: "leading", value: "HH", style: "min-height:48px;line-height:32px" }),
        h("input", { id: "number", type: "number", step: "0.5", min: "-2", max: "2" }),
        h("textarea", { id: "area" }),
        h("div", { id: "style" }),
      ]),
    ]),
}).mount("#app");
