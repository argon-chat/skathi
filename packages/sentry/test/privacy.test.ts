import { expect, test } from "bun:test";
import type { Event } from "@sentry/core";
import { homeRedactor, redactEvent } from "../src/privacy";

test("the home folder leaves messages, frames and breadcrumbs as ~, and a longer name stays", () => {
  const redact = homeRedactor("C:\\Users\\bob\\", true);
  const event: Event = {
    exception: {
      values: [
        {
          value: "ENOENT: c:\\users\\BOB\\notes.txt",
          stacktrace: { frames: [{ filename: "file:///C:/Users/bob/app/main.js" }] },
        },
      ],
    },
    breadcrumbs: [
      { message: "opened C:\\Users\\bobby\\x and C:\\Users\\bob\\y", data: { url: "file:///C:/Users/bob/z" } },
    ],
  };
  const out = redactEvent(event, redact);
  expect(out.exception?.values?.[0]?.value).toBe("ENOENT: ~\\notes.txt");
  expect(out.exception?.values?.[0]?.stacktrace?.frames?.[0]?.filename).toBe("file:///~/app/main.js");
  expect(out.breadcrumbs?.[0]?.message).toBe("opened C:\\Users\\bobby\\x and ~\\y");
  expect(out.breadcrumbs?.[0]?.data?.["url"]).toBe("file:///~/z");
});
