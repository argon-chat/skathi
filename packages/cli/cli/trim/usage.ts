// Which parts of the host an app may use, read from what `sk publish` is about to pack: the finished bundle, its worker
// and worklet scripts, and the scripts and pages among the assets.
//
// A part is reached by name: a global, a member, an element. One of its names anywhere in the app's own code, in an
// identifier or inside a string, keeps the part. Code that can make up a name (`eval`, `window[name]`, `"sk-" + kind`, a
// script loaded by URL) keeps every part.

import { extname, relative, resolve, sep } from "node:path";
import ts from "typescript";
import { RUNTIME_SRC_DIR } from "../../runtime-path";
import { mapperOf, type RawSourceMap } from "../../sourcemap";
import type { TrimPart } from "./cut";

export interface AppScript {
  /** What a reason calls it. */
  name: string;
  code: string;
  /** The map to the app's sources, and the folder its paths are relative to. */
  map?: { map: RawSourceMap; dir: string };
}

export interface AppCode {
  root: string;
  scripts: AppScript[];
  /** Files of the package that can hold code or markup: `"assets/help.html"` and its text. */
  files: AppScript[];
  /** The URLs and keys of scripts that are among `scripts` or `files`. */
  known: ReadonlySet<string>;
}

export interface Usage {
  /** Where the first use of a part is, by the part's name. */
  used: Map<string, string>;
  /** What can reach a part without naming it. */
  doubts: string[];
}

/** Assets read for names. */
export const CODE_FILE = /\.(?:[cm]?js|html?|json|wasm)$/i;

const GLOBALS = new Set(["globalThis", "window", "self", "global", "top", "parent", "frames", "navigator"]);
const FUNCTIONS = new Set(["Function"]);
const WORKERS = new Set(["Worker", "SharedWorker"]);
const IMPORT_SCRIPTS = new Set(["importScripts"]);
/** What runs code the build may not have; under another name, it is not seen running it. */
const RUNS_CODE = new Set([...FUNCTIONS, ...WORKERS, ...IMPORT_SCRIPTS]);
/** `skathi:` modules that run code the bundle does not have. */
const UNKNOWN_CODE: Readonly<Record<string, string>> = {
  isolator: "skathi:isolator runs scripts of its own",
  ffi: "skathi:ffi calls native code",
};
/** Methods that read or write the names they are given. */
const NAMED_ACCESS = new Set(["get", "has", "getOwnPropertyDescriptor", "hasOwn"]);
const ALL_NAMES = new Set([
  "keys",
  "values",
  "entries",
  "ownKeys",
  "getOwnPropertyNames",
  "getOwnPropertyDescriptors",
  "create",
]);

/** Methods of a list that do not change it. */
const READS_LIST = new Set([
  "at",
  "concat",
  "every",
  "filter",
  "find",
  "findIndex",
  "flatMap",
  "forEach",
  "includes",
  "indexOf",
  "join",
  "map",
  "reduce",
  "slice",
  "some",
]);

const WRITES_FIRST = /^Object\.(?:assign|definePropert(?:y|ies))$/;
const PASSES_THIS = new Set(["call", "apply", "bind"]);

/** A string an expression can be: whole, or only its start. */
interface Text {
  text: string;
  open: boolean;
}

const anyOf = (patterns: string[], flags: string): RegExp =>
  new RegExp(`(?<![\\w$])(?:${patterns.sort((a, b) => b.length - a.length).join("|") || "(?!)"})(?![\\w$])`, flags);

class Names {
  readonly #exact = new Map<string, string>();
  readonly #prefixes: [string, string][] = [];
  /** By their names in lower case. */
  readonly #elements = new Map<string, string>();
  readonly #pattern: RegExp;
  readonly #elementPattern: RegExp;

  constructor(parts: readonly TrimPart[]) {
    const patterns: string[] = [];
    const escape = (text: string) => text.replace(/[^\w]/g, "\\$&");
    for (const { name: part, names } of parts) {
      for (const name of names) {
        if (name.startsWith("<")) this.#elements.set(name.slice(1, -1), part);
        else if (name.endsWith("*")) {
          this.#prefixes.push([name.slice(0, -1), part]);
          patterns.push(`${escape(name.slice(0, -1))}[\\w$]+`);
        } else {
          this.#exact.set(name, part);
          patterns.push(escape(name));
        }
      }
    }
    this.#pattern = anyOf(patterns, "g");
    this.#elementPattern = anyOf([...this.#elements.keys()].map(escape), "gi");
  }

  /** Every name in `text`, with its part. Element names have no case, but in an identifier only their own counts. */
  *in(text: string, identifier = false): Generator<{ name: string; part: string }> {
    for (const [name] of text.matchAll(this.#pattern)) {
      const part = this.#exact.get(name) ?? this.#prefixes.find(([start]) => name.startsWith(start))?.[1];
      if (part) yield { name, part };
    }
    for (const [name] of text.matchAll(this.#elementPattern)) {
      const part = this.#elements.get(identifier ? name : name.toLowerCase());
      if (part) yield { name, part };
    }
  }

  /** Whether a member that begins with `start` may be one of the names. */
  canBegin(start: string): boolean {
    for (const name of this.#exact.keys()) if (name.startsWith(start)) return true;
    return this.#prefixes.some(([name]) => name.startsWith(start) || start.startsWith(name));
  }

  /** One letter does not tell: keys such as `s${index}` are common. */
  canBeginElement(start: string): boolean {
    const lower = start.toLowerCase();
    return lower.length > 1 && [...this.#elements.keys()].some((name) => name.startsWith(lower));
  }
}

const isBinding = (d: ts.Declaration): boolean =>
  ts.isVariableDeclaration(d) ||
  ts.isParameter(d) ||
  ts.isBindingElement(d) ||
  ts.isFunctionDeclaration(d) ||
  ts.isFunctionExpression(d) ||
  ts.isClassLike(d);

type FunctionNode = ts.FunctionLikeDeclaration;

const isPlus = (e: ts.Node): e is ts.BinaryExpression =>
  ts.isBinaryExpression(e) && e.operatorToken.kind === ts.SyntaxKind.PlusToken;

/** Whether an identifier only names a member, and does not read a variable. */
function isMemberName(n: ts.Identifier): boolean {
  const { parent } = n;
  if (ts.isShorthandPropertyAssignment(parent)) return false;
  if (ts.isBindingElement(parent)) return parent.propertyName === n;
  return (
    (ts.isPropertyAccessExpression(parent) || ts.isObjectLiteralElement(parent) || ts.isClassElement(parent)) &&
    parent.name === n
  );
}

const TESTS: ReadonlySet<ts.SyntaxKind> = new Set([
  ts.SyntaxKind.EqualsEqualsToken,
  ts.SyntaxKind.EqualsEqualsEqualsToken,
  ts.SyntaxKind.ExclamationEqualsToken,
  ts.SyntaxKind.ExclamationEqualsEqualsToken,
  ts.SyntaxKind.InstanceOfKeyword,
  ts.SyntaxKind.InKeyword,
]);
/** Members of a constructor that do not run it. */
const PLAIN_MEMBERS = new Set(["prototype", "name", "length"]);

/** What becomes of a value: it is only looked at, or called there, or goes where it is not followed. */
function fateOf(node: ts.Expression): "tested" | "called" | "gone" {
  for (let at: ts.Node = node; ; at = at.parent) {
    const { parent } = at;
    if (ts.isParenthesizedExpression(parent)) continue;
    if (ts.isBinaryExpression(parent)) {
      const op = parent.operatorToken.kind;
      const left = parent.left === at;
      if (TESTS.has(op)) return "tested";
      if (left && (op === ts.SyntaxKind.AmpersandAmpersandToken || op === ts.SyntaxKind.CommaToken)) return "tested";
      if (left && op === ts.SyntaxKind.EqualsToken) return "tested";
      if (op < ts.SyntaxKind.FirstAssignment || op > ts.SyntaxKind.LastAssignment) continue;
      return "gone";
    }
    if (ts.isConditionalExpression(parent)) {
      if (parent.condition === at) return "tested";
      continue;
    }
    if ((ts.isCallExpression(parent) || ts.isNewExpression(parent)) && parent.expression === at) return "called";
    if (ts.isPropertyAccessExpression(parent) && PLAIN_MEMBERS.has(parent.name.text)) {
      const next = parent.parent;
      return ts.isPropertyAccessExpression(next) && next.name.text === "constructor" ? "gone" : "tested";
    }
    const looks =
      ts.isTypeOfExpression(parent) ||
      ts.isDeleteExpression(parent) ||
      ts.isPrefixUnaryExpression(parent) ||
      ts.isExpressionStatement(parent) ||
      ts.isIfStatement(parent) ||
      ts.isCaseClause(parent);
    return looks ? "tested" : "gone";
  }
}

class ScriptReader {
  readonly #source: ts.SourceFile;
  readonly #checker: ts.TypeChecker;
  readonly #names: Names;
  readonly #known: ReadonlySet<string>;
  readonly #where: (pos: number) => { text: string; own: boolean };
  /** Variables, properties and functions that hold or return a global object. */
  readonly #symbols = new Set<ts.Symbol>();
  readonly #properties = new Set<string>();
  /** Functions called with a global object as `this`. */
  readonly #ownThis = new Set<ts.Node>();
  readonly #returning = new Set<ts.Symbol>();
  readonly #calls = new Map<ts.Symbol, ts.CallExpression[]>();
  readonly #references = new Map<ts.Symbol, ts.Identifier[]>();
  readonly #written = new Set<ts.Symbol>();
  readonly used: { part: string; why: string }[] = [];
  readonly doubts: string[] = [];

  constructor(script: AppScript, root: string, names: Names, known: ReadonlySet<string>) {
    this.#names = names;
    this.#known = known;
    const file = "/script.js";
    this.#source = ts.createSourceFile(file, script.code, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS);
    const host: ts.CompilerHost = {
      getSourceFile: (name) => (name === file ? this.#source : undefined),
      getDefaultLibFileName: () => "lib.d.ts",
      writeFile: () => {},
      getCurrentDirectory: () => "/",
      getCanonicalFileName: (name) => name,
      useCaseSensitiveFileNames: () => true,
      getNewLine: () => "\n",
      fileExists: (name) => name === file,
      readFile: () => undefined,
    };
    const options: ts.CompilerOptions = {
      allowJs: true,
      noLib: true,
      noResolve: true,
      types: [],
      target: ts.ScriptTarget.Latest,
    };
    this.#checker = ts.createProgram([file], options, host).getTypeChecker();
    this.#where = this.#locator(script, root);
  }

  #locator({ name, map }: AppScript, root: string): (pos: number) => { text: string; own: boolean } {
    if (!map) return () => ({ text: name, own: true });
    const locate = mapperOf(map.map, (s) => (s === null ? "" : resolve(map.dir, s)));
    const std = resolve(RUNTIME_SRC_DIR, "std") + sep;
    return (pos) => {
      const { line, character } = this.#source.getLineAndCharacterOfPosition(pos);
      const at = locate(line, character);
      if (!at?.source) return { text: name, own: true };
      // A `skathi:` module is in the bundle because the app imports it; the rest of the runtime always is.
      const own = !at.source.startsWith(RUNTIME_SRC_DIR + sep) || at.source.startsWith(std);
      const shown = at.source.startsWith(std)
        ? `skathi:${at.source.slice(std.length, -3)}`
        : /[\\/]node_modules[\\/]/.test(at.source)
          ? at.source.replace(/^.*[\\/]node_modules[\\/]/, "")
          : relative(root, at.source);
      return { text: `${shown.replaceAll("\\", "/")}:${at.line + 1}`, own };
    };
  }

  #doubt(what: string, node: ts.Node): void {
    const { text, own } = this.#where(node.getStart(this.#source));
    if (own) this.doubts.push(`${what} in ${text}`);
  }

  #symbol(node: ts.Node): ts.Symbol | undefined {
    const symbol = this.#checker.getSymbolAtLocation(node);
    return symbol?.declarations?.length ? symbol : undefined;
  }

  /** The variable of the script a use names; none for a global, which `globalThis.x = …` declares for the checker. */
  #variable(node: ts.Identifier): ts.Symbol | undefined {
    // A shorthand property's own symbol is the property.
    const symbol = ts.isShorthandPropertyAssignment(node.parent)
      ? this.#checker.getShorthandAssignmentValueSymbol(node.parent)
      : this.#checker.getSymbolAtLocation(node);
    return symbol?.declarations?.some(isBinding) ? symbol : undefined;
  }

  #isFree(node: ts.Expression, names: ReadonlySet<string>): boolean {
    if (ts.isIdentifier(node)) return names.has(node.text) && !this.#variable(node);
    return ts.isPropertyAccessExpression(node) && names.has(node.name.text) && this.#isGlobal(node.expression);
  }

  #bare(node: ts.Expression): ts.Expression {
    let e = node;
    while (ts.isParenthesizedExpression(e) || ts.isAwaitExpression(e)) e = e.expression;
    return e;
  }

  #isGlobal(node: ts.Expression): boolean {
    const e = this.#bare(node);
    if (ts.isIdentifier(e)) {
      const symbol = this.#variable(e);
      return symbol ? this.#symbols.has(symbol) : GLOBALS.has(e.text);
    }
    if (e.kind === ts.SyntaxKind.ThisKeyword) {
      const f = ts.findAncestor(e, (n) => (ts.isFunctionLike(n) && !ts.isArrowFunction(n)) || ts.isClassLike(n));
      return !f || this.#ownThis.has(f);
    }
    if (ts.isPropertyAccessExpression(e)) {
      const name = e.name.text;
      return (
        name === "defaultView" || this.#properties.has(name) || (GLOBALS.has(name) && this.#isGlobal(e.expression))
      );
    }
    if (ts.isConditionalExpression(e)) return this.#isGlobal(e.whenTrue) || this.#isGlobal(e.whenFalse);
    if (ts.isBinaryExpression(e)) {
      const op = e.operatorToken.kind;
      if (op === ts.SyntaxKind.CommaToken || op === ts.SyntaxKind.EqualsToken) return this.#isGlobal(e.right);
      const either =
        op === ts.SyntaxKind.BarBarToken ||
        op === ts.SyntaxKind.QuestionQuestionToken ||
        op === ts.SyntaxKind.AmpersandAmpersandToken;
      return either && (this.#isGlobal(e.left) || this.#isGlobal(e.right));
    }
    if (ts.isCallExpression(e)) {
      const callee = this.#bare(e.expression);
      if ((ts.isCallExpression(callee) || ts.isNewExpression(callee)) && this.#isCodeCall(callee))
        return this.#returnsThis(callee);
      if (ts.isFunctionExpression(callee) || ts.isArrowFunction(callee)) return this.#returnsGlobal(callee);
      const symbol = ts.isIdentifier(callee) ? this.#variable(callee) : undefined;
      return !!symbol && this.#returning.has(symbol);
    }
    return false;
  }

  /** `Function("…")`, called or constructed. */
  #isCodeCall(e: ts.CallExpression | ts.NewExpression): boolean {
    return this.#isFree(this.#bare(e.expression), FUNCTIONS);
  }

  #returnsThis(call: ts.CallExpression | ts.NewExpression): boolean {
    const code = call.arguments?.at(-1);
    return !!code && ts.isStringLiteralLike(code) && /^\s*return\s+this\s*;?\s*$/.test(code.text);
  }

  #returnsGlobal(f: FunctionNode): boolean {
    if (!f.body) return false;
    if (!ts.isBlock(f.body)) return this.#isGlobal(f.body);
    let found = false;
    const visit = (n: ts.Node): void => {
      if (found || ts.isFunctionLike(n)) return;
      if (ts.isReturnStatement(n) && n.expression && this.#isGlobal(n.expression)) found = true;
      else ts.forEachChild(n, visit);
    };
    ts.forEachChild(f.body, visit);
    return found;
  }

  #functionOf(e: ts.Expression): FunctionNode | undefined {
    const callee = this.#bare(e);
    if (ts.isFunctionExpression(callee) || ts.isArrowFunction(callee)) return callee;
    const symbol = ts.isIdentifier(callee) ? this.#variable(callee) : undefined;
    if (!symbol || this.#written.has(symbol)) return undefined;
    for (const d of symbol.declarations ?? []) {
      if (ts.isFunctionDeclaration(d)) return d;
      if (ts.isClassLike(d)) return d.members.find(ts.isConstructorDeclaration);
      if (ts.isVariableDeclaration(d) && d.initializer) {
        const init = this.#bare(d.initializer);
        if (ts.isFunctionExpression(init) || ts.isArrowFunction(init)) return init;
        if (ts.isClassExpression(init)) return init.members.find(ts.isConstructorDeclaration);
      }
    }
    return undefined;
  }

  /** The variable a function is called by. */
  #nameOf(f: ts.Node): ts.Symbol | undefined {
    if (ts.isFunctionDeclaration(f) && f.name) return this.#symbol(f.name);
    let at = f.parent;
    while (ts.isParenthesizedExpression(at)) at = at.parent;
    return ts.isVariableDeclaration(at) && ts.isIdentifier(at.name) ? this.#symbol(at.name) : undefined;
  }

  /** The pieces a template or a sum is put together from: what each can be, null when that is not known. */
  #pieces(e: ts.TemplateExpression | ts.BinaryExpression, depth: number): (Text[] | null)[] {
    if (ts.isTemplateExpression(e)) {
      const literal = (text: string): Text[] => [{ text, open: false }];
      return [
        literal(e.head.text),
        ...e.templateSpans.flatMap((span) => [this.#texts(span.expression, depth + 1), literal(span.literal.text)]),
      ];
    }
    const operands: ts.Expression[] = [];
    let at: ts.Expression = e;
    for (; isPlus(at); at = this.#bare(at.left)) operands.unshift(at.right);
    return [at, ...operands].map((operand) => this.#texts(operand, depth + 1));
  }

  #joined(pieces: readonly (Text[] | null)[]): Text[] | null {
    let all: Text[] = [{ text: "", open: false }];
    for (const piece of pieces) {
      all = all.flatMap((start) => {
        if (start.open) return [start];
        if (!piece) return [{ text: start.text, open: true }];
        return piece.map(({ text, open }) => ({ text: start.text + text, open }));
      });
      if (all.length > 256) return null;
    }
    return all.some((t) => t.open && !t.text) ? null : all;
  }

  /** What an expression used as a property name can be; null when that is not known. */
  #texts(node: ts.Expression, depth = 0): Text[] | null {
    if (depth > 8) return null;
    const e = this.#bare(node);
    if (ts.isStringLiteralLike(e) || ts.isNumericLiteral(e)) return [{ text: e.text, open: false }];
    if (ts.isTemplateExpression(e) || isPlus(e)) return this.#joined(this.#pieces(e, depth));
    if (ts.isConditionalExpression(e)) {
      const [a, b] = [this.#texts(e.whenTrue, depth + 1), this.#texts(e.whenFalse, depth + 1)];
      return a && b && [...a, ...b];
    }
    if (ts.isCallExpression(e) || ts.isNewExpression(e)) {
      const callee = ts.isPropertyAccessExpression(e.expression) ? e.expression.expression : e.expression;
      return ts.isIdentifier(callee) && callee.text === "Symbol" && !this.#variable(callee) ? [] : null;
    }
    if (ts.isPropertyAccessExpression(e))
      return ts.isIdentifier(e.expression) && e.expression.text === "Symbol" && !this.#variable(e.expression)
        ? []
        : null;
    if (!ts.isIdentifier(e)) return null;
    const symbol = this.#variable(e);
    const declaration = symbol?.declarations?.[0];
    if (!symbol || !declaration || symbol.declarations!.length > 1 || this.#written.has(symbol)) return null;
    if (ts.isVariableDeclaration(declaration)) {
      if (declaration.initializer) return this.#texts(declaration.initializer, depth + 1);
      const loop = declaration.parent.parent;
      return ts.isForOfStatement(loop) ? this.#elements(loop.expression, depth + 1) : null;
    }
    if (!ts.isParameter(declaration) || declaration.dotDotDotToken || declaration.initializer) return null;
    const f = declaration.parent;
    const index = f.parameters.indexOf(declaration);
    let use = f.parent;
    while (ts.isParenthesizedExpression(use)) use = use.parent;
    if (ts.isCallExpression(use) && use.arguments[0] === f && index === 0) {
      const method = this.#bare(use.expression);
      if (ts.isPropertyAccessExpression(method) && /^(?:forEach|map|some|every|find|filter)$/.test(method.name.text))
        return this.#elements(method.expression, depth + 1);
    }
    const name = this.#nameOf(f);
    const calls = name && this.#calls.get(name);
    if (!calls?.length || calls.length !== this.#references.get(name!)?.length) return null;
    const all: Text[] = [];
    for (const call of calls) {
      const argument = call.arguments[index];
      if (!argument || call.arguments.slice(0, index + 1).some(ts.isSpreadElement)) return null;
      const texts = this.#texts(argument, depth + 1);
      if (!texts || all.length > 256) return null;
      all.push(...texts);
    }
    return all;
  }

  /** What the elements of a list can be. */
  #elements(node: ts.Expression, depth: number): Text[] | null {
    const e = this.#bare(node);
    if (ts.isArrayLiteralExpression(e)) {
      const all: Text[] = [];
      for (const item of e.elements) {
        const texts = ts.isSpreadElement(item) ? null : this.#texts(item, depth);
        if (!texts) return null;
        all.push(...texts);
      }
      return all;
    }
    const symbol = ts.isIdentifier(e) ? this.#variable(e) : undefined;
    const declaration = symbol?.declarations?.[0];
    if (!symbol || !declaration || this.#written.has(symbol) || depth > 8) return null;
    if (!this.#references.get(symbol)?.every((n) => this.#readsList(n))) return null;
    return ts.isVariableDeclaration(declaration) && declaration.initializer
      ? this.#elements(declaration.initializer, depth + 1)
      : null;
  }

  /** Whether a use of a list neither changes it nor hands it to something that may. */
  #readsList(n: ts.Identifier): boolean {
    const { parent } = n;
    if (ts.isForOfStatement(parent)) return parent.expression === n;
    if (ts.isSpreadElement(parent)) return !this.#isPattern(parent);
    if (ts.isElementAccessExpression(parent)) return parent.expression === n && !this.#isSet(parent);
    if (!ts.isPropertyAccessExpression(parent)) return false;
    if (parent.name.text === "length") return !this.#isSet(parent);
    const call = parent.parent;
    return READS_LIST.has(parent.name.text) && ts.isCallExpression(call) && call.expression === parent;
  }

  #use(text: string, node: ts.Node): void {
    for (const { part, name } of this.#names.in(text, ts.isIdentifier(node))) {
      const { text: from, own } = this.#where(node.getStart(this.#source));
      if (own) this.used.push({ part, why: `${name} in ${from}` });
    }
  }

  /** Whether a computed name may be one of a part. One that is known counts as a use. */
  #mayName(key: ts.Expression): boolean {
    const texts = this.#texts(key);
    if (!texts || texts.some(({ text, open }) => open && this.#names.canBegin(text))) return true;
    for (const { text, open } of texts) if (!open) this.#use(text, key);
    return false;
  }

  /** A string put together at run time may be the name of an element, or markup with one. */
  #checkText(n: ts.TemplateExpression | ts.BinaryExpression): void {
    let { parent } = n;
    while (ts.isParenthesizedExpression(parent)) ({ parent } = parent);
    if (isPlus(parent)) return;
    const pieces = this.#pieces(n, 0);
    const texts = this.#joined(pieces) ?? [];
    const starts = texts.flatMap(({ text, open }) => (open ? [text] : []));
    pieces.forEach((piece, i) => {
      const next = pieces[i + 1];
      if (next === undefined || next?.every(({ open }) => !open)) return;
      for (const { text } of piece ?? []) {
        const tag = /<([a-z][\w-]*)$/i.exec(text)?.[1];
        if (tag) starts.push(tag);
      }
    });
    if (starts.some((start) => this.#names.canBeginElement(start)))
      this.#doubt(`a name made at run time that begins like an element's`, n);
    for (const { text, open } of texts) if (!open) this.#use(text, n);
  }

  #fromParameter(value: ts.Expression): boolean {
    const e = this.#bare(value);
    return ts.isIdentifier(e) && !!this.#variable(e)?.declarations?.some(ts.isParameter);
  }

  #hold(symbol: ts.Symbol | undefined): boolean {
    if (!symbol || this.#symbols.has(symbol)) return false;
    this.#symbols.add(symbol);
    return true;
  }

  /**
   * Follows global objects into variables, properties, parameters and returns, until nothing new holds one. A property
   * is followed by its name alone, whatever object it is on, so what a parameter holds does not reach one: a framework
   * passes everything through the same few properties. The runtime's own code reads no name of a part.
   */
  #follow(nodes: ts.Node[]): void {
    for (let changed = true, round = 0; changed && round < 12; round++) {
      changed = false;
      const property = (name: ts.PropertyName | ts.MemberName, value: ts.Expression) => {
        if (!(ts.isIdentifier(name) || ts.isStringLiteral(name)) || this.#properties.has(name.text)) return;
        if (!this.#fromParameter(value) && this.#where(name.getStart(this.#source)).own) {
          this.#properties.add(name.text);
          changed = true;
        }
      };
      const target = (name: ts.BindingName) => {
        if (ts.isIdentifier(name)) changed = this.#hold(this.#symbol(name)) || changed;
        else if (ts.isObjectBindingPattern(name)) {
          for (const element of name.elements) {
            const from = element.propertyName ?? element.name;
            if (ts.isIdentifier(from) && (GLOBALS.has(from.text) || this.#properties.has(from.text)))
              target(element.name);
          }
        }
      };
      for (const n of nodes) {
        if (ts.isVariableDeclaration(n) || ts.isParameter(n)) {
          if (n.initializer && this.#isGlobal(n.initializer)) target(n.name);
        } else if (ts.isBindingElement(n)) {
          const from = n.propertyName ?? n.name;
          if (
            (ts.isIdentifier(from) && this.#properties.has(from.text)) ||
            (n.initializer && this.#isGlobal(n.initializer))
          )
            target(n.name);
        } else if (ts.isBinaryExpression(n)) {
          if (
            n.operatorToken.kind < ts.SyntaxKind.FirstAssignment ||
            n.operatorToken.kind > ts.SyntaxKind.LastAssignment
          )
            continue;
          if (!this.#isGlobal(n.right)) continue;
          if (ts.isIdentifier(n.left)) changed = this.#hold(this.#variable(n.left)) || changed;
          else if (ts.isPropertyAccessExpression(n.left)) property(n.left.name, n.right);
        } else if (ts.isPropertyAssignment(n) || ts.isPropertyDeclaration(n)) {
          if (n.initializer && this.#isGlobal(n.initializer)) property(n.name, n.initializer);
        } else if (ts.isShorthandPropertyAssignment(n)) {
          if (this.#isGlobal(n.name)) property(n.name, n.name);
        } else if (ts.isCallExpression(n) || ts.isNewExpression(n)) {
          if (!n.arguments?.some((a) => this.#isGlobal(a))) continue;
          const f = this.#functionOf(n.expression);
          n.arguments.forEach((a, i) => {
            const parameter = f?.parameters[i];
            if (parameter && this.#isGlobal(a)) target(parameter.name);
          });
        } else if (ts.isFunctionLike(n) && "body" in n) {
          const name = this.#nameOf(n);
          if (name && !this.#returning.has(name) && this.#returnsGlobal(n as FunctionNode)) {
            this.#returning.add(name);
            changed = true;
          }
        }
      }
    }
  }

  read(): void {
    const nodes: ts.Node[] = [];
    const visit = (n: ts.Node): void => {
      if (ts.isIdentifier(n) || ts.isStringLiteralLike(n) || ts.isTemplateLiteralToken(n)) this.#use(n.text, n);
      if (ts.isIdentifier(n)) this.#note(n);
      if (!ts.isIdentifier(n) || (RUNS_CODE.has(n.text) && !isMemberName(n))) nodes.push(n);
      ts.forEachChild(n, visit);
    };
    visit(this.#source);
    this.#follow(nodes);
    for (const n of nodes) this.#checkEscape(n);
    // Only what these functions read counts: Svelte hands the window it was called on to the event it handles.
    while (this.#bindThis(nodes)) this.#follow(nodes);
    for (const n of nodes) this.#check(n);
  }

  /** Counts the uses of a variable, its calls and whether anything but its declaration sets it. */
  #note(n: ts.Identifier): void {
    const { parent } = n;
    if (ts.isPropertyAccessExpression(parent) && parent.name === n) return;
    if (n.text === "eval" && !ts.isTypeOfExpression(parent) && !this.#variable(n)) this.#doubt("eval", n);
    const symbol = this.#variable(n);
    // In JavaScript, `list[0] = x` counts as a declaration of `list` too.
    if (!symbol || symbol.declarations!.some((d) => isBinding(d) && ts.getNameOfDeclaration(d) === n)) return;
    const references = this.#references.get(symbol);
    if (references) references.push(n);
    else this.#references.set(symbol, [n]);
    if (ts.isCallExpression(parent) && parent.expression === n) {
      const calls = this.#calls.get(symbol);
      if (calls) calls.push(parent);
      else this.#calls.set(symbol, [parent]);
    }
    if (this.#isSet(n)) this.#written.add(symbol);
  }

  /** Whether an expression is assigned to, alone or in a pattern. */
  #isSet(n: ts.Expression): boolean {
    const { parent } = n;
    if (ts.isBinaryExpression(parent)) {
      const op = parent.operatorToken.kind;
      return parent.left === n && op >= ts.SyntaxKind.FirstAssignment && op <= ts.SyntaxKind.LastAssignment;
    }
    if (ts.isPrefixUnaryExpression(parent) || ts.isPostfixUnaryExpression(parent))
      return parent.operator === ts.SyntaxKind.PlusPlusToken || parent.operator === ts.SyntaxKind.MinusMinusToken;
    if (ts.isForInStatement(parent) || ts.isForOfStatement(parent)) return parent.initializer === n;
    return (
      ts.isDeleteExpression(parent) ||
      ((ts.isObjectLiteralElement(parent) || ts.isArrayLiteralExpression(parent) || ts.isSpreadElement(parent)) &&
        this.#isPattern(parent))
    );
  }

  /** Whether a literal is the left side of `[a, b] = …` or `({ a } = …)`. */
  #isPattern(node: ts.Node): boolean {
    let at: ts.Node = node;
    while (
      ts.isObjectLiteralElement(at) ||
      ts.isObjectLiteralExpression(at) ||
      ts.isArrayLiteralExpression(at) ||
      ts.isSpreadElement(at)
    ) {
      const { parent } = at;
      if (ts.isBinaryExpression(parent) && parent.left === at)
        return parent.operatorToken.kind === ts.SyntaxKind.EqualsToken;
      if ((ts.isForInStatement(parent) || ts.isForOfStatement(parent)) && parent.initializer === at) return true;
      at = parent;
    }
    return false;
  }

  /** `Function`, `Worker` or `importScripts` as a value that something else may call. */
  #checkRunsCode(n: ts.Identifier | ts.PropertyAccessExpression): void {
    if (!this.#isFree(n, RUNS_CODE) || fateOf(n) !== "gone") return;
    // The type of a prop: `{ type: Function }`, `[String, Function]`.
    const isType =
      ts.isIdentifier(n) &&
      FUNCTIONS.has(n.text) &&
      (ts.isPropertyAssignment(n.parent) || ts.isArrayLiteralExpression(n.parent));
    if (!isType) this.#doubt(`${n.getText(this.#source)} passed on`, n);
  }

  /** Whether an expression is a function of the script, or its prototype. */
  #isFunction(node: ts.Expression): boolean {
    let e = this.#bare(node);
    const literal = () => ts.isFunctionExpression(e) || ts.isArrowFunction(e);
    if (ts.isCallExpression(e) && e.arguments[0]) {
      const prototype = /getProto(?:typeOf)?$/.test(e.expression.getText(this.#source));
      e = this.#bare(e.arguments[0]);
      if (!prototype) return literal();
    }
    if (literal()) return true;
    const f = ts.isIdentifier(e) ? this.#functionOf(e) : undefined;
    return !!f && !ts.isConstructorDeclaration(f);
  }

  /** The function that a `call`, `apply` or `bind` gives a global object as `this`. */
  #boundBy(n: ts.CallExpression | ts.NewExpression): ts.Expression | undefined {
    const callee = this.#bare(n.expression);
    const [first] = n.arguments ?? [];
    if (!first || !ts.isPropertyAccessExpression(callee) || !PASSES_THIS.has(callee.name.text)) return undefined;
    return this.#isGlobal(first) ? callee.expression : undefined;
  }

  #bindThis(nodes: readonly ts.Node[]): boolean {
    const before = this.#ownThis.size;
    for (const n of nodes) {
      // Outside strict mode, a plain call has the global object as `this`.
      const f = ts.isCallExpression(n) ? this.#functionOf(this.#boundBy(n) ?? n.expression) : undefined;
      if (f) this.#ownThis.add(f);
    }
    return this.#ownThis.size > before;
  }

  /** Whether an argument is the global object of a call that reads no name of it. */
  #isHarmless(n: ts.CallExpression | ts.NewExpression, index: number): boolean {
    const callee = this.#bare(n.expression);
    if (!ts.isPropertyAccessExpression(callee)) return false;
    if (/^(?:add|remove)EventListener$/.test(callee.name.text)) return true;
    if (index) return false;
    if (WRITES_FIRST.test(callee.getText(this.#source))) return this.#isUnused(n);
    let of = this.#boundBy(n);
    if (of && this.#functionOf(of)) return true;
    // A function of the host, such as `fetch.bind(window)`.
    while (of && ts.isPropertyAccessExpression(of)) of = this.#bare(of.expression);
    return !!of && ts.isIdentifier(of) && !this.#variable(of);
  }

  #isUnused(n: ts.Expression): boolean {
    const { parent } = n;
    if (ts.isParenthesizedExpression(parent)) return this.#isUnused(parent);
    if (ts.isBinaryExpression(parent) && parent.operatorToken.kind === ts.SyntaxKind.CommaToken)
      return parent.left === n || this.#isUnused(parent);
    return ts.isExpressionStatement(parent);
  }

  /** A global object that goes where it is not followed may be read by a computed name there. */
  #checkEscape(n: ts.Node): void {
    const gone = (what: string, at: ts.Node) => this.#doubt(`a global object ${what}`, at);
    const holds = (e: ts.Expression) => this.#isGlobal(ts.isSpreadElement(e) ? e.expression : e);
    if (ts.isArrayLiteralExpression(n)) {
      if (n.elements.some(holds) && !this.#isPattern(n)) gone("in a list", n);
    } else if (ts.isPropertyAssignment(n)) {
      if (this.#isGlobal(n.initializer) && !this.#isFollowed(n.name, n.initializer)) gone("in an object", n);
    } else if (ts.isShorthandPropertyAssignment(n)) {
      if (this.#isGlobal(n.name) && !this.#isFollowed(n.name, n.name)) gone("in an object", n);
    } else if (ts.isBinaryExpression(n)) {
      const op = n.operatorToken.kind;
      if (op < ts.SyntaxKind.FirstAssignment || op > ts.SyntaxKind.LastAssignment || !this.#isGlobal(n.right)) return;
      if (ts.isPropertyAccessExpression(n.left)) {
        if (!this.#isFollowed(n.left.name, n.right)) gone("in an object", n);
      } else if (!ts.isIdentifier(n.left)) gone("in an object", n);
    } else if (ts.isCallExpression(n) || ts.isNewExpression(n)) {
      const f = this.#functionOf(n.expression);
      n.arguments?.forEach((a, i) => {
        if (this.#isHarmless(n, i)) return;
        const parameter = f?.parameters[i];
        if (
          holds(a) &&
          (!parameter || parameter.dotDotDotToken || n.arguments!.slice(0, i + 1).some(ts.isSpreadElement))
        )
          gone(`given to ${n.expression.getText(this.#source).slice(0, 40)}`, n);
      });
    } else if (ts.isReturnStatement(n) || ts.isArrowFunction(n)) {
      const value = ts.isReturnStatement(n) ? n.expression : ts.isBlock(n.body) ? undefined : n.body;
      if (!value || !this.#isGlobal(value)) return;
      const f = ts.isArrowFunction(n) ? n : ts.findAncestor(n, ts.isFunctionLike);
      let use = f?.parent;
      while (use && ts.isParenthesizedExpression(use)) use = use.parent;
      if (f && !this.#nameOf(f) && !(use && ts.isCallExpression(use) && this.#bare(use.expression) === f))
        gone("returned", n);
    } else if (ts.isThrowStatement(n) || ts.isYieldExpression(n) || ts.isWithStatement(n)) {
      if (n.expression && this.#isGlobal(n.expression)) gone("in a throw, yield or with", n);
    }
  }

  #isFollowed(name: ts.PropertyName | ts.MemberName, value: ts.Expression): boolean {
    return (
      (ts.isIdentifier(name) || ts.isStringLiteral(name)) && name.text !== "__proto__" && !this.#fromParameter(value)
    );
  }

  #check(n: ts.Node): void {
    if (ts.isIdentifier(n) || ts.isPropertyAccessExpression(n)) this.#checkRunsCode(n);
    if (ts.isTemplateExpression(n) || isPlus(n)) this.#checkText(n);
    if (ts.isElementAccessExpression(n)) {
      if (!this.#isGlobal(n.expression)) return;
      if (this.#mayName(n.argumentExpression))
        this.#doubt(`${this.#short(n.expression)}[…] with a name made at run time`, n);
      else if (this.#texts(n.argumentExpression)?.some(({ text }) => RUNS_CODE.has(text)))
        this.#doubt(n.getText(this.#source), n);
    } else if (ts.isBinaryExpression(n)) {
      if (
        n.operatorToken.kind === ts.SyntaxKind.InKeyword &&
        this.#isGlobal(n.right) &&
        this.#mayName(n.left as ts.Expression)
      )
        this.#doubt(`a look for a name made at run time in ${this.#short(n.right)}`, n);
    } else if (ts.isForInStatement(n)) {
      if (this.#isGlobal(n.expression)) this.#doubt(`a loop over the names of ${this.#short(n.expression)}`, n);
    } else if (ts.isSpreadAssignment(n)) {
      if (this.#isGlobal(n.expression)) this.#doubt(`a copy of ${this.#short(n.expression)}`, n);
    } else if (ts.isVariableDeclaration(n) || ts.isParameter(n)) {
      if (!ts.isObjectBindingPattern(n.name)) return;
      const global = this.#holdsGlobal(n);
      const isFunction = !!n.initializer && this.#isFunction(n.initializer);
      for (const { propertyName, name, dotDotDotToken: rest } of n.name.elements) {
        const from = propertyName ?? name;
        const taken = ts.isIdentifier(from) ? from.text : "";
        if (isFunction && taken === "constructor") this.#doubt("new Function", n);
        if (!global) continue;
        if (rest || (ts.isComputedPropertyName(from) && this.#mayName(from.expression)))
          this.#doubt("a global object taken apart by names made at run time", n);
        else if (RUNS_CODE.has(taken)) this.#doubt(`${taken} passed on`, n);
      }
    } else if (ts.isPropertyAccessExpression(n)) {
      // How code gets at the constructors of async functions and generators.
      if (n.name.text === "constructor" && fateOf(n) !== "tested" && this.#isFunction(n.expression))
        this.#doubt("new Function", n);
      else if (n.name.text === "eval" && this.#isGlobal(n.expression)) this.#doubt("eval", n);
    } else if (ts.isCallExpression(n) || ts.isNewExpression(n)) this.#checkCall(n);
  }

  #holdsGlobal(n: ts.VariableDeclaration | ts.ParameterDeclaration): boolean {
    if (n.initializer && this.#isGlobal(n.initializer)) return true;
    if (!ts.isParameter(n)) return false;
    const name = this.#nameOf(n.parent);
    const index = n.parent.parameters.indexOf(n);
    return !!name && !!this.#calls.get(name)?.some((c) => c.arguments[index] && this.#isGlobal(c.arguments[index]));
  }

  #short(e: ts.Expression): string {
    const text = e.getText(this.#source);
    return ts.isIdentifier(e) && this.#variable(e) ? "a global object" : text.length > 40 ? "a global object" : text;
  }

  #checkCall(n: ts.CallExpression | ts.NewExpression): void {
    const callee = this.#bare(n.expression);
    const [first] = n.arguments ?? [];
    if (callee.kind === ts.SyntaxKind.ImportKeyword)
      return this.#doubt("import() of a module that is not in the app", n);
    if (this.#isCodeCall(n)) {
      // `Function("return this")()` is how older packages find the global object.
      if (n.arguments?.length && !this.#returnsThis(n)) this.#doubt("new Function", n);
      return;
    }
    if (this.#isFree(callee, WORKERS)) {
      if (!first || !this.#isKnownScript(first))
        this.#doubt(`new ${callee.getText(this.#source)}() of a script that is not in the app`, n);
      return;
    }
    if (this.#isFree(callee, IMPORT_SCRIPTS)) {
      if (!n.arguments?.every((script) => this.#isKnownScript(script)))
        this.#doubt("importScripts() of a script that is not in the app", n);
      return;
    }
    if (!first || !ts.isPropertyAccessExpression(callee) || !this.#isGlobal(first)) return;
    const owner = callee.expression;
    if (!ts.isIdentifier(owner) || !/^(?:Object|Reflect)$/.test(owner.text) || this.#variable(owner)) return;
    const method = callee.name.text;
    const key = n.arguments?.[1];
    if (ALL_NAMES.has(method)) this.#doubt(`${owner.text}.${method}() of ${this.#short(first)}`, n);
    else if (NAMED_ACCESS.has(method) && key && this.#mayName(key))
      this.#doubt(`${owner.text}.${method}() with a name made at run time`, n);
  }

  #isKnownScript(e: ts.Expression): boolean {
    const texts = this.#scriptUrl(e);
    return !!texts?.every((t) => !t.open && this.#known.has(t.text.replace(/[?#].*$/, "").replace(/^\.?\//, "")));
  }

  #scriptUrl(e: ts.Expression): Text[] | null {
    const url = this.#bare(e);
    if (ts.isNewExpression(url) && ts.isIdentifier(url.expression) && url.expression.text === "URL")
      return url.arguments?.[0] ? this.#texts(url.arguments[0]) : null;
    return this.#texts(url);
  }
}

function unknownCode({ code, map }: AppScript): string[] {
  const found: string[] = [];
  for (const [module, why] of Object.entries(UNKNOWN_CODE)) {
    const file = map && resolve(RUNTIME_SRC_DIR, "std", `${module}.ts`);
    const imported = file && map.map.sources.some((s) => s !== null && resolve(map.dir, s) === file);
    if (imported || code.includes(`__sk_std.${module}`)) found.push(why);
  }
  return found;
}

const PAGE_SCRIPT = /(<script\b(?:"[^"]*"|'[^']*'|[^>"'])*>)([\s\S]*?)(?=<\/script|$)/gi;
const PAGE_HANDLER = /([\s"'/]on[a-z]+\s*=\s*)("[^"]*"|'[^']*'|[^\s>"']+)/gi;
/** Code of a page that `pageScript` does not give. */
const PAGE_UNREAD = /<script\b[^>]*\ssrc\s*=\s*["']?\s*(?:https?:)?\/\/|\bjavascript:|\ssrcdoc\s*=/i;

/** The inline scripts and handlers of a page as one script, as they share their globals, at the places they have. */
function pageScript(html: string): { code: string; unread: boolean } {
  const blank = (text: string) => text.replace(/[^\n]/g, " ");
  const out = [...blank(html).split("")];
  const put = (start: number, code: string) => {
    for (const at of [start - 1, start + code.length]) if (out[at] === " ") out[at] = ";";
    for (let i = 0; i < code.length; i++) out[start + i] = code[i]!;
  };
  const markup = html.replace(PAGE_SCRIPT, (_, tag: string, code: string) => tag + blank(code));
  let unread = PAGE_UNREAD.test(html);
  for (const m of markup.matchAll(PAGE_HANDLER)) {
    const quoted = /^["']/.test(m[2]!);
    const code = quoted ? m[2]!.slice(1, -1) : m[2]!;
    put(m.index + m[1]!.length + (quoted ? 1 : 0), code);
    unread ||= /&#?\w+;/.test(code);
  }
  for (const m of html.matchAll(PAGE_SCRIPT)) put(m.index + m[1]!.length, m[2]!);
  return { code: out.join(""), unread };
}

export function readUsage(app: AppCode, parts: readonly TrimPart[]): Usage {
  const names = new Names(parts);
  const used = new Map<string, string>();
  const doubts = new Set<string>();
  const note = (part: string, why: string) => {
    if (!used.has(part)) used.set(part, why);
  };
  const root = resolve(app.root);
  const read = (script: AppScript) => {
    const reader = new ScriptReader(script, root, names, app.known);
    reader.read();
    for (const { part, why } of reader.used) note(part, why);
    for (const doubt of [...unknownCode(script), ...reader.doubts]) doubts.add(doubt);
  };
  for (const script of app.scripts) read(script);
  for (const file of app.files) {
    if (/^\.[cm]?js$/i.test(extname(file.name))) read(file);
    else for (const { name, part } of names.in(file.code)) note(part, `${name} in ${file.name}`);
    if (!/^\.html?$/i.test(extname(file.name))) continue;
    const { code, unread } = pageScript(file.code);
    read({ name: file.name, code });
    if (unread) doubts.add(`a script the build cannot read in ${file.name}`);
  }
  return { used, doubts: [...doubts] };
}
