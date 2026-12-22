import { createApp } from "vue";
import App from "./App.vue";
import { trail } from "./logic";

Object.assign(globalThis, { trail });
createApp(App).mount();
