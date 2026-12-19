import { Database } from "skathi:sqlite";
declare const self: DedicatedWorkerGlobalScope<"write" | "interrupt", string>;
self.onmessage = ({ data }) => {
  using db = new Database("workers.db", { busyTimeout: 5000 });
  if (data === "write") {
    for (let i = 0; i < 50; i++) db.run("insert into t values(?)", i);
    self.postMessage("written");
  } else {
    db.run("begin immediate; insert into t values(99)");
    db.function("started", () => {
      self.postMessage("running");
      return 0;
    });
    db.run(
      "WITH RECURSIVE seq(x) AS (SELECT started() UNION ALL SELECT x+1 FROM seq WHERE x<1000000000) SELECT sum(x) FROM seq",
    );
  }
};
