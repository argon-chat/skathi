import { createApp, h } from "@skathi-native/runtime";
import { Database, Statement, SQLiteError } from "skathi:sqlite";

function disposeScope(db: Database) {
  using tx = db.begin();
  if (tx.active) db.run("insert into t values(99)");
}
function disposable() {
  using db = new Database();
  using stmt = db.prepare("select 42 as n");
  return stmt.get()?.n;
}
function worker() {
  return new Worker<"write" | "interrupt", string>(new URL("./db.worker.ts", import.meta.url), { type: "module" });
}
Object.assign(globalThis, { Database, Statement, SQLiteError, disposeScope, disposable, worker });
createApp({ render: () => h("div", { id: "ready" }, "SQLite") }).mount("#app");
