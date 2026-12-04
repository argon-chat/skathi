import App from "./App.vue";
import Widget from "./Widget.svelte";
import { step } from "./counter.svelte";
import { failPlain } from "./plain";

(globalThis as Record<string, unknown>).__parts = [App, Widget, step, failPlain];
