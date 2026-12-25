import { createApp, h, ref, type VNode } from "@skathi-native/runtime";
import "./page.css";

type Content = (string | VNode)[];

const values = ref({ a: "9", b: "120" });
Object.assign(globalThis, { values });

const number = (value: string) => h("b", { class: "n" }, value);
const word = (text: string) => h("i", { class: "word" }, text);

/** One paragraph each, with numbers that change in lines with other text and boxes. */
const lines: Record<string, (a: string, b: string) => Content> = {
  left: (a) => ["You have ", number(a), " new ", word("mails")],
  center: (a) => [word("You"), " have ", number(a), " new ", word("mails")],
  right: (a) => [word("You"), " have ", number(a), " new ", word("mails")],
  nested: (a) => [h("u", {}, ["of ", h("b", {}, h("em", { class: "n" }, a)), " in ", word("all")]), " of ", word("it")],
  beside: (a) => ["now ", h("b", { class: "n" }, [a, " of them"]), " ", word("more")],
  two: (a, b) => [word("from"), " ", number(a), " to ", number(b), " ", word("km")],
  atoms: (a) => [h("img", { class: "atom word" }), number(a), h("span", { class: "atom word" }), " x"],
  badge: (a) => ["in ", h("span", { class: "badge" }, ["is ", h("b", { class: "n" }, a), " on"]), " ", word("here")],
  shadow: (a) => ["at ", h("b", { class: "n glow" }, a), " ", word("lit")],
  wraps: (a) => ["In all ", number(a), " unread mails ", word("and"), " some more of them"],
  clamp: (a) => ["In all ", number(a), " unread mails ", word("and"), " some more of them than fit in here"],
  ellipsis: (a) => ["In all ", number(a), " unread mails ", word("and"), " some more"],
  above: (a) => [
    h("span", { class: "part" }, ["of ", number(a), " ", word("in"), h("div", {}, "x"), "12 ", word("on")]),
    " ",
    word("after"),
  ],
  below: (a) => [
    h("span", { class: "part" }, [word("of"), " 12", h("div", {}, "x"), number(a), " ", word("on")]),
    " ",
    word("after"),
  ],
};

const paragraph = (kind: string, name: string, content: Content) =>
  h("p", { id: `${name}-${kind}`, class: [name, kind] }, content);

createApp({
  render: () =>
    h("main", {}, [
      ...["rolls", "plain", "holds"].map((kind) =>
        h(
          "section",
          { class: kind },
          Object.entries(lines).map(([name, content]) =>
            paragraph(kind, name, content(values.value.a, values.value.b)),
          ),
        ),
      ),
      ...["left", "center", "right"].flatMap((align) => [
        h("div", { class: `pair one ${align} holds` }, h("div", { class: "n" }, `You have ${values.value.a} new`)),
        h("div", { class: `pair parts ${align} holds` }, [
          "You have ",
          h("span", { class: "n" }, values.value.a),
          " ",
          word("new"),
        ]),
      ]),
      h(
        "div",
        { id: "many" },
        Array.from({ length: 300 }, (_, i) =>
          h("p", { class: "rolls" }, [
            "row ",
            h("b", { id: `cell-${i}`, class: "n" }, String(i)),
            " of ",
            word("many"),
          ]),
        ),
      ),
    ]),
}).mount("#app");
