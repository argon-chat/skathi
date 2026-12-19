import { importLine, section } from "./shared";

export const sqlite = section(
  "skathi:sqlite",
  {
    worker: true,
    workerNote:
      "Each worker opens its own connections. Terminating it interrupts a running query and rolls back unfinished transactions.",
  },
  [
    {
      slug: "sqlite",
      name: "skathi:sqlite",
      kind: "namespace",
      unreleased: true,
      summary:
        "Keep local data in a SQLite file or a private memory database. Query rows, group writes in transactions and make encrypted copies.",
      syntax: importLine("skathi:sqlite", "Database", "Statement", "SQLiteError"),
      notes: [
        "Use [Database](/std/sqlite-database/) to open a file, then pass values separately to a [Statement](/std/sqlite-statement/). SQLite includes JSON, date and time functions, math functions and FTS5.",
        "Queries run synchronously. Move expensive work into a [worker](/guides/workers/) and send the rows back. Open the file separately in each context. Connections cannot be sent with `postMessage`.",
        "A new file uses write-ahead logging (WAL). Readers can continue while one writer holds a transaction. Set `busyTimeout` in milliseconds to let a second writer wait. An existing file keeps its journal mode.",
        "The desktop and IoT hosts include SQLite. An embedder enables the `sqlite` feature of the `skathi` crate. In a host built without it, importing works and construction throws `NotSupportedError`.",
      ],
      examples: [
        {
          title: "Save and find notes",
          lang: "ts",
          code: `import { Database } from "skathi:sqlite";

using db = new Database("notes.db");
db.run("CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, title TEXT)");
db.run("INSERT INTO notes(title) VALUES (?)", "Read later");
const rows = db.query("SELECT id, title FROM notes WHERE title LIKE ?").all("Read%");
`,
        },
      ],
    },
    {
      slug: "sqlite-database",
      name: "Database",
      kind: "class",
      unreleased: true,
      summary:
        "Open a connection, run SQL, or copy a database. Dispose it to finalize its statements and roll back unfinished writes.",
      declaration: ["DatabaseConstructor", "DatabaseOptions", "Database", "BackupOptions", "Changes"],
      notes: [
        'Omit the name or use `":memory:"` or `""` for private memory. A relative path starts under [dirs.data](/std/fs-dirs/). The same rule applies to `ATTACH`, `VACUUM INTO` and backup paths. A `file:` name may be `file:path`, `file:///path` or `file://localhost/path`, with `%XX` escapes, and accepts only `mode=ro|rw|rwc|memory` and `immutable=1`. Only use immutable for a file that cannot change.',
        "The app's own folders are available automatically. Elsewhere grant [permissions.fs](/sk-config/#permissions) read or write access. Host storage stays private. A read-only grant opens the database read-only. For a WAL file the shared-memory file must already exist, or open an unchanging copy with `immutable=1`. SQLite opens that `-shm` file beside the database itself, outside the grant check.",
        "With no bindings, `run` and `exec` run all statements until the first error. With bindings they run one. `query` caches the 20 most recently used SQL strings of up to 64 KiB. `prepare` always returns a new statement. `clearQueryCache()` drops the cache's references.",
        "Pass a 32-byte `Uint8Array` as `key` to encrypt the database and WAL with ChaCha20-Poly1305. Keep the key separately. Keyed connections keep temporary tables in memory. Outside a transaction, `rekey(bytes)` changes the key and `rekey(null)` decrypts. Close other connections first because SQLite must leave WAL mode during the change. Keys change only through `key` and `rekey`: SQL that sets `PRAGMA key` or `rekey`, or attaches with `KEY`, fails. An attached database uses the main database's key.",
        "`serialize(schema?)` returns **plaintext**, even for an encrypted file. `Database.deserialize(bytes, options?)` makes a private memory copy. `backup(path, options?)` uses separate connections on a background thread. A memory source is serialized on the caller first. For an encrypted source specify a destination key, or explicitly pass `key: null` for plaintext. A copy that adds or removes encryption holds the whole database in memory, about twice its size. Aborting before the last step rolls back the copy.",
        "`close()` is repeatable. `close(true)` reports close errors and is what `using` calls. Close connections in a hot module's dispose hook. Loading native extensions is unsupported.",
      ],
      examples: [
        {
          title: "Back up committed rows",
          lang: "ts",
          code: `import { Database } from "skathi:sqlite";

using db = new Database("notes.db", { busyTimeout: 2000 });
await db.backup("notes-copy.db", {
  pagesPerStep: 256,
  onProgress(remaining, total) {
    console.log(total - remaining, total);
  },
});`,
        },
      ],
    },
    {
      slug: "sqlite-statement",
      name: "Statement",
      kind: "class",
      unreleased: true,
      summary: "Bind parameters and read one row, all rows, arrays of values or a synchronous iterator.",
      declaration: ["Statement", "SQLValue", "Binding", "NamedBindings", "Bindings", "Row", "ColumnType"],
      notes: [
        "Supply positional arguments or one plain object. A key `id` matches `$id`, `:id` or `@id`. Prefixed keys work too. Extra keys are ignored. Strict mode is on by default and rejects missing names and incorrect argument counts.",
        "Booleans bind as 1 or 0, and `undefined` binds as NULL. Safe integers bind as INTEGER except negative zero. Other numbers bind as REAL. A bigint must fit in a signed 64-bit integer. Convert a Date with `toISOString()` or `getTime()`. Buffer sources and NativeBuffer bind a copy. BLOB results are fresh Uint8Arrays.",
        "`get()` returns null for no row. Duplicate names keep the last column. `as(Class)` uses its prototype without calling its constructor. `columnTypes` describes the last row stepped, and is null before one is read.",
        "A statement has one cursor. Running it again invalidates a previous iterator. Leaving a loop calls `return()`. An abandoned iterator can hold a read transaction until collection, finalization or close.",
        "Enable `safeIntegers` on a connection or statement to read all INTEGERs as bigint. Otherwise a value outside the safe integer range throws RangeError. A large `lastInsertRowid` is always returned as bigint.",
      ],
      examples: [
        {
          title: "Bind a named parameter",
          lang: "ts",
          code: `import { Database } from "skathi:sqlite";

using db = new Database("notes.db");
using find = db.prepare("SELECT title FROM notes WHERE id = $id");
const row = find.get({ id: 5 });`,
        },
      ],
    },
    {
      slug: "sqlite-transaction",
      name: "Database.transaction",
      kind: "function",
      unreleased: true,
      summary: "Commit synchronous work together or roll it back when a callback throws.",
      declaration: ["TransactionMode", "Transaction", "TransactionScope"],
      notes: [
        "`db.transaction(fn)` makes a callable with deferred, immediate and exclusive variants. Immediate takes the write lock before reading. Returning a thenable rolls back and throws TypeError.",
        "`using tx = db.begin(mode?)` rolls back on disposal unless you call `tx.commit()`. Nested scopes and callbacks use savepoints. Finish the innermost scope first.",
      ],
      examples: [
        {
          title: "Insert a batch with a write lock",
          lang: "ts",
          code: `import { Database } from "skathi:sqlite";

using db = new Database("notes.db");
const insert = db.prepare("INSERT INTO notes(title) VALUES (?)");
const add = db.transaction((titles: string[]) => {
  for (const title of titles) insert.run(title);
});
add.immediate(["Read later", "Archive"]);`,
        },
      ],
    },
    {
      slug: "sqlite-functions",
      name: "Database.function",
      kind: "function",
      unreleased: true,
      summary: "Register scalar, aggregate and window functions or observe changes to rows.",
      declaration: ["FunctionOptions", "AggregateOptions", "UpdateHook"],
      notes: [
        "Connections start with SQLite's defensive mode on and `trusted_schema` off, so a database file's own triggers, views, indexes and CHECK constraints cannot call app functions. For a database the app made itself, run `PRAGMA trusted_schema=ON` to use a function there.",
        "Use `db.function(name, options?, fn)`. The callback's declared length determines the argument count unless `varargs` is true. Set `deterministic` for a function suitable for an index and `directOnly` to prevent calls from schema objects.",
        "For `db.aggregate(name, options)`, make a fresh accumulator per group with `start()`. Return the next accumulator from `step` or mutate it and return undefined. Add `inverse` to remove a row leaving a window. `result` converts the accumulator to a SQLite value.",
        "Set `onInsert`, `onUpdate` or `onDelete` to observe a change before commit. Hooks can miss WITHOUT ROWID tables and whole-table deletes. Hook errors go to reportError and the statement continues. A callback cannot use the same connection while it is executing.",
      ],
      examples: [
        {
          title: "Use a deterministic function in SQL",
          lang: "ts",
          code: `import { Database } from "skathi:sqlite";

using db = new Database();
db.function("slug", { deterministic: true }, value => String(value).toLowerCase().replaceAll(" ", "-"));
const row = db.query("SELECT slug(?) AS slug").get("Read later");`,
        },
      ],
    },
    {
      slug: "sqlite-errors",
      name: "SQLiteError",
      kind: "class",
      unreleased: true,
      summary: "Inspect the primary and extended SQLite result codes and the byte offset of a SQL error.",
      declaration: ["SQLiteError"],
      notes: [
        "Check `code` for an extended name such as `SQLITE_CONSTRAINT_UNIQUE`, `errno` for its number, and `baseCode` for the whole family. `byteOffset` is a UTF-8 byte position or −1.",
        "Opening a forbidden file throws NotAllowedError with code EFORBIDDEN. A refusal inside SQL has code SQLITE_PERM. SQLITE_BUSY means another connection holds a conflicting lock.",
      ],
      examples: [
        {
          title: "Distinguish a unique constraint",
          lang: "ts",
          code: `import { Database, SQLiteError } from "skathi:sqlite";

using db = new Database();
db.run("CREATE TABLE tags(name TEXT UNIQUE)");
try {
  db.run("INSERT INTO tags VALUES ('one'), ('one')");
} catch (error) {
  if (!(error instanceof SQLiteError) || error.code !== "SQLITE_CONSTRAINT_UNIQUE") throw error;
}`,
        },
      ],
    },
  ],
);
