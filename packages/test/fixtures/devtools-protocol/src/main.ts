import { createApp, h, ref } from "@skathi-native/runtime";
import "./style.css";

const status = ref("opening");
const open = indexedDB.open("fixture", 1);
open.onupgradeneeded = () => {
  const store = open.result.createObjectStore("notes", { keyPath: "id" });
  store.createIndex("title", "title");
  store.put({ id: 1, title: "Test", tags: ["first"] });
};
open.onsuccess = () => {
  status.value = "ready";
};
open.onerror = () => {
  status.value = String(open.error);
};

createApp({
  render: () =>
    h("div", { class: "page" }, [
      h("div", { class: "tile", onClick: () => console.log("clicked") }, status.value),
      h("input", { id: "field", type: "text" }),
      h("input", { id: "file", type: "file" }),
      h("div", { class: "scroll" }, [h("div", { class: "content" }, "Scroll me")]),
    ]),
}).mount();
