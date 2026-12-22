import { createApp, h } from "@skathi-native/runtime";
import "./a";
import "./b";
import { show } from "./log";

createApp({ render: () => h("div", { id: "log" }) }).mount();
show();
