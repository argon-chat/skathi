import type { NativeBuffer } from "./memory";

/** What a column holds when read. INTEGER is a `number`, or a `bigint` with `safeIntegers`. */
export type SQLValue = string | number | bigint | Uint8Array | null;

/**
 * What a parameter takes. A boolean binds 1 or 0. Any `ArrayBufferView`, an `ArrayBuffer` or a
 * `NativeBuffer` binds a BLOB of a copy of its bytes. `undefined` binds NULL. A `Date`, `Map`,
 * `Set`, promise or other object is a `TypeError`.
 */
export type Binding = SQLValue | boolean | undefined | ArrayBuffer | ArrayBufferView | NativeBuffer;

/** Named parameters. `$id`, `:id` and `@id` take the key `id` or the prefixed key. */
export type NamedBindings = Readonly<Record<string, Binding>>;

/** Positional values, or one plain object of named ones. */
export type Bindings = Binding[] | [NamedBindings];

export type Row = Record<string, SQLValue>;
export type ColumnType = "INTEGER" | "REAL" | "TEXT" | "BLOB" | "NULL";

export interface Changes {
  /** Rows changed by the statement itself; triggers and foreign-key actions are not counted. */
  readonly changes: number;
  /** A `bigint` with `safeIntegers`, or whenever it is beyond ±2^53. */
  readonly lastInsertRowid: number | bigint;
}

export type TransactionMode = "deferred" | "immediate" | "exclusive";

export interface DatabaseOptions {
  /** Default `false`. An explicit `create: true` with it is a `TypeError`. */
  readonly?: boolean;
  /** Makes the file when missing. Default `true`, except with `readonly`; `false` and missing throws `SQLITE_CANTOPEN`. */
  create?: boolean;
  /** Missing named parameters and wrong positional counts throw. Default `true`. */
  strict?: boolean;
  /** INTEGER columns read as `bigint`. Default `false`. */
  safeIntegers?: boolean;
  /** Milliseconds to wait on another connection's lock before `SQLITE_BUSY`. Default 0. */
  busyTimeout?: number;
  /** Whole-file ChaCha20-Poly1305 under this 32-byte key, the WAL included. */
  key?: Uint8Array;
}

export interface FunctionOptions {
  /** Any number of arguments, rather than `fn.length`. */
  varargs?: boolean;
  /** Same inputs always produce the same output. */
  deterministic?: boolean;
  /** Safe for use by a database schema even with trusted_schema off. */
  innocuous?: boolean;
  /** Not callable from views, triggers, CHECK constraints or generated columns. */
  directOnly?: boolean;
  /** INTEGER arguments as `bigint`. Default: the database's setting. */
  safeIntegers?: boolean;
}

export interface AggregateOptions<Acc> extends FunctionOptions {
  /** The accumulator, or a function that makes one per group. Default `null`. */
  start?: Acc | (() => Acc);
  /** The next accumulator; `undefined` keeps the current one. */
  step(acc: Acc, ...args: SQLValue[]): Acc | undefined;
  /** Undoes `step` for a row leaving the window: makes it a window function. */
  inverse?(acc: Acc, ...args: SQLValue[]): Acc | undefined;
  /** The result. Default: the accumulator. */
  result?(acc: Acc): Binding;
}

/** Runs during the statement, before commit. A throw goes to `reportError`; the statement goes on. */
export type UpdateHook = (
  this: Database,
  database: Database,
  table: string,
  rowid: number | bigint,
  schema: string,
) => void;

export interface BackupOptions {
  /** Pages per step; 0 copies all in one step. Default 0. */
  pagesPerStep?: number;
  /** After each step. */
  onProgress?: (remaining: number, total: number) => void;
  /** Aborting rolls the destination back to what it was. */
  signal?: AbortSignal;
  /**
   * The destination's key. Required when the source has a `key`; `null` writes plaintext on
   * purpose. Without a source key, a `Uint8Array` encrypts the copy.
   */
  key?: Uint8Array | null;
}

/** Callable. Commits when `fn` returns and rolls back when it throws. Nested, it is a savepoint. */
export interface Transaction<A extends unknown[], T> {
  (...args: A): T;
  deferred(...args: A): T;
  immediate(...args: A): T;
  exclusive(...args: A): T;
}

/**
 * `using tx = db.begin()`. Disposed uncommitted, it rolls back. Inside another `begin()` or a
 * `transaction()` it is a savepoint. Ending an outer scope while an inner one is active is a `TypeError`.
 */
export interface TransactionScope extends Disposable {
  readonly active: boolean;
  commit(): void;
  rollback(): void;
}

export interface Database extends Disposable {
  /** The absolute path opened, or `""` in memory. */
  readonly filename: string;
  readonly readonly: boolean;
  readonly inTransaction: boolean;

  /** Compiled once and kept, up to `MAX_QUERY_CACHE_SIZE` (20) SQL strings; SQL over 64 KiB is not kept. */
  query<R = Row, P extends Bindings = Bindings>(sql: string): Statement<R, P>;
  prepare<R = Row, P extends Bindings = Bindings>(sql: string): Statement<R, P>;
  /** Without bindings, every statement in `sql` runs and the first error throws; with bindings, one statement. */
  run(sql: string, ...bindings: Bindings): Changes;
  exec(sql: string, ...bindings: Bindings): Changes;

  transaction<A extends unknown[], T>(fn: (...args: A) => T): Transaction<A, T>;
  begin(mode?: TransactionMode): TransactionScope;

  /** Replaces a function of the same name and arity, a built-in one too. */
  function(name: string, fn: (...args: SQLValue[]) => Binding): this;
  function(name: string, options: FunctionOptions, fn: (...args: SQLValue[]) => Binding): this;
  aggregate<Acc>(name: string, options: AggregateOptions<Acc>): this;

  /** Not called for `WITHOUT ROWID` tables or for `DELETE` without `WHERE` on a table with no triggers. */
  onInsert: UpdateHook | null;
  onUpdate: UpdateHook | null;
  onDelete: UpdateHook | null;

  /** The database's bytes, decrypted when it has a `key`; `schema` defaults to `"main"`. */
  serialize(schema?: string): Uint8Array;
  /** A copy into a file, made on a SQLite thread over connections of its own. */
  backup(destination: string, options?: BackupOptions): Promise<void>;
  /**
   * Re-encrypts under a new 32-byte key, or decrypts with `null`. A `TypeError` inside a transaction.
   * A WAL database leaves WAL for the call, so another connection on the file makes it throw `SQLITE_BUSY`.
   */
  rekey(key: Uint8Array | null): void;
  /** Always throws `NotSupportedError`. */
  loadExtension(path: string, entryPoint?: string): never;
  clearQueryCache(): void;
  /** Finalizes every statement and closes; a second close does nothing. `throwOnError` throws what SQLite reports. */
  close(throwOnError?: boolean): void;
  /** `close(true)`. */
  [Symbol.dispose](): void;
}

export interface DatabaseConstructor {
  /**
   * `":memory:"`, `""` or no argument: private, in memory. A relative path is under `dirs.data`.
   * A `file:` URI takes `mode=ro|rw|rwc|memory` and `immutable=1` and nothing else. A file this
   * call creates (read-write, not in memory) starts in WAL mode.
   */
  new (filename?: string, options?: DatabaseOptions): Database;
  /** In memory, a copy of `bytes`. */
  deserialize(
    bytes: BufferSource | NativeBuffer,
    options?: Pick<DatabaseOptions, "readonly" | "strict" | "safeIntegers">,
  ): Database;
  readonly MAX_QUERY_CACHE_SIZE: number;
  readonly prototype: Database;
}

export interface Statement<R = Row, P extends Bindings = Bindings> extends Disposable, Iterable<R> {
  all(...params: P): R[];
  /** The first row or `null`; it steps once and resets. */
  get(...params: P): R | null;
  run(...params: P): Changes;
  values(...params: P): SQLValue[][];
  /**
   * One cursor per statement. Running it again inside the loop makes the loop throw at its next row.
   * Until the iterator ends or `return()` is called, it keeps a read transaction open.
   */
  iterate(...params: P): IterableIterator<R>;
  /** Rows get `cls.prototype` and own properties per column; the constructor is not called. */
  as<C extends object>(cls: abstract new (...args: never[]) => C): Statement<C, P>;
  safeIntegers(enabled: boolean): this;
  safeIntegers(): boolean;
  readonly columnNames: readonly string[];
  readonly declaredTypes: readonly (string | null)[];
  /** The storage classes of the last row stepped; `null` before the first. */
  readonly columnTypes: readonly (ColumnType | null)[] | null;
  readonly paramsCount: number;
  readonly readonly: boolean;
  readonly isFinalized: boolean;
  /** The SQL with the last bound values; `""` once finalized. */
  toString(): string;
  finalize(): void;
  [Symbol.dispose](): void;
}

export interface SQLiteError extends Error {
  readonly name: "SQLiteError";
  /** The extended code's name: `"SQLITE_CONSTRAINT_UNIQUE"`. */
  readonly code: string;
  /** The extended code: 2067. */
  readonly errno: number;
  /** The primary code's name: `"SQLITE_CONSTRAINT"`. */
  readonly baseCode: string;
  /** Where in the SQL, from `sqlite3_error_offset`; -1 when SQLite does not say. */
  readonly byteOffset: number;
}

export interface SQLOptions extends Omit<DatabaseOptions, "busyTimeout"> {
  /** Milliseconds to wait for a lock on a SQLite thread. Defaults to 5000. */
  busyTimeout?: number;
}

export interface Fragment {
  readonly [Symbol.toStringTag]: "Fragment";
}

export interface Result<R> extends Array<R> {
  readonly count: number;
  readonly command: string;
  readonly affectedRows: number;
  readonly lastInsertRowid: number | bigint | null;
}

/** Starts when awaited or on `execute()`. */
export interface Query<R> extends Promise<Result<R>> {
  values(): Query<SQLValue[]>;
  execute(): this;
  /** Interrupts this query only. It rejects with SQLITE_INTERRUPT. */
  cancel(): void;
  /** Holds the connection until the last batch, iterator return or garbage collection. */
  cursor(size: number): AsyncIterable<R[]>;
}

export interface SQLTemplate {
  <R = Row>(strings: TemplateStringsArray, ...values: unknown[]): Query<R>;
  /** An identifier, an IN list or columns and values for INSERT or UPDATE. */
  (value: string | readonly Binding[] | Row | readonly Row[], ...columns: string[]): Fragment;
  /** With bindings, run one statement. Without bindings, run all statements and return the last result. */
  unsafe<R = Row>(sql: string, bindings?: Binding[]): Query<R>;
}

export interface TransactionSQL extends SQLTemplate {
  savepoint<T>(fn: (sp: TransactionSQL) => Promise<T> | T): Promise<T>;
}

export interface SQL extends SQLTemplate, AsyncDisposable {
  readonly filename: string;
  /** Use `tx` inside the callback. Outer queries wait up to busyTimeout then reject with SQLITE_BUSY. */
  begin<T>(fn: (tx: TransactionSQL) => Promise<T> | T): Promise<T>;
  begin<T>(mode: TransactionMode, fn: (tx: TransactionSQL) => Promise<T> | T): Promise<T>;
  /** Drains queued work for up to `timeout` seconds, then interrupts outstanding queries. */
  close(options?: { timeout?: number }): Promise<void>;
}

export interface SQLConstructor {
  new (filename?: string, options?: SQLOptions): SQL;
  readonly prototype: SQL;
}

declare const __sk_std: {
  sqlite: {
    SQL: SQLConstructor;
    Database: DatabaseConstructor;
    Statement: abstract new () => Statement;
    SQLiteError: abstract new () => SQLiteError;
  };
};
export const SQL: SQLConstructor = __sk_std.sqlite.SQL;
export const Database: DatabaseConstructor = __sk_std.sqlite.Database;
export const Statement: abstract new () => Statement = __sk_std.sqlite.Statement;
export const SQLiteError: abstract new () => SQLiteError = __sk_std.sqlite.SQLiteError;
