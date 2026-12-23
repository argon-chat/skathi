// Which parts of the host an app may use, read from what `sk publish` is about to pack: the finished bundle, its worker
// and worklet scripts, and the scripts and pages among the assets.
//
// A part is reached by name: a global, a member, an element. One of its names anywhere in the app's own code, in an
// identifier or inside a string, keeps the part. Code that can make up a name (`eval`, `window[name]`, a script loaded
// by URL) keeps every part.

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

/** A string an expression can be: whole, or only its start. */
interface Text {
  text: string;
  open: boolean;
}

class Names {
  readonly #exact = new Map<string, string>();
  readonly #prefixes: [string, string][] = [];
  readonly #pattern: RegExp;

  constructor(parts: readonly TrimPart[]) {
    const escaped: string[] = [];
    for (const { name: part, names } of parts) {
      for (const name of names) {
        const open = name.endsWith("*");
        const text = open ? name.slice(0, -1) : name;
        if (open) this.#prefixes.push([text, part]);
        else this.#exact.set(text, part);
        escaped.push(text.replace(/[^\w]/g, "\\$&") + (open ? "[\\w$]+" : ""));
      }
    }
    escaped.sort((a, b) => b.length - a.length);
    this.#pattern = new RegExp(`(?<![\\w$])(?:${escaped.join("|")})(?![\\w$])`, "g");
  }

  /** Every name in `text`, with its part. */
  *in(text: string): Generator<{ name: string; part: string }> {
    for (const [name] of text.matchAll(this.#pattern)) {
      const part = this.#exact.get(name) ?? this.#prefixes.find(([start]) => name.startsWith(start))?.[1];
      if (part) yield { name, part };
    }
  }

  /** Whether a string that begins with `start` may be one of the names. */
  canBegin(start: string): boolean {
    for (const name of this.#exact.keys()) if (name.startsWith(start)) return true;
    return this.#prefixes.some(([name]) => name.startsWith(start) || start.startsWith(name));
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

class ScriptReader {
  readonly #source: ts.SourceFile;
  readonly #checker: ts.TypeChecker;
  readonly #names: Names;
  readonly #known: ReadonlySet<string>;
  readonly #where: (pos: number) => { text: string; own: boolean };
  /** Variables, properties and functions that hold or return a global object. */
  readonly #symbols = new Set<ts.Symbol>();
  readonly #properties = new Set<string>();
  readonly #returning = new Set<ts.Symbol>();
  readonly #calls = new Map<ts.Symbol, ts.CallExpression[]>();
  readonly #references = new Map<ts.Symbol, number>();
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
    if (e.kind === ts.SyntaxKind.ThisKeyword)
      return !ts.findAncestor(e, (n) => ts.isFunctionLike(n) || ts.isClassLike(n));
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

  /** What an expression used as a property name can be; null when that is not known. */
  #texts(node: ts.Expression, depth = 0): Text[] | null {
    if (depth > 8) return null;
    const e = this.#bare(node);
    if (ts.isStringLiteralLike(e) || ts.isNumericLiteral(e)) return [{ text: e.text, open: false }];
    if (ts.isTemplateExpression(e)) return e.head.text ? [{ text: e.head.text, open: true }] : null;
    if (ts.isConditionalExpression(e)) {
      const [a, b] = [this.#texts(e.whenTrue, depth + 1), this.#texts(e.whenFalse, depth + 1)];
      return a && b && [...a, ...b];
    }
    if (ts.isBinaryExpression(e) && e.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      const left = this.#texts(e.left, depth + 1);
      if (!left) return null;
      const right = this.#texts(e.right, depth + 1);
      const joined = left.flatMap((l) =>
        l.open || !right ? [{ text: l.text, open: true }] : right.map((r) => ({ text: l.text + r.text, open: r.open })),
      );
      return joined.some((t) => t.open && !t.text) || joined.length > 256 ? null : joined;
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
    if (!calls?.length || calls.length !== this.#references.get(name!)) return null;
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
    return ts.isVariableDeclaration(declaration) && declaration.initializer
      ? this.#elements(declaration.initializer, depth + 1)
      : null;
  }

  #use(text: string, node: ts.Node): void {
    for (const { part, name } of this.#names.in(text)) {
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
      else nodes.push(n);
      ts.forEachChild(n, visit);
    };
    visit(this.#source);
    this.#follow(nodes);
    for (const n of nodes) this.#check(n);
  }

  /** Counts the uses of a variable, its calls and whether anything but its declaration sets it. */
  #note(n: ts.Identifier): void {
    const { parent } = n;
    if (ts.isPropertyAccessExpression(parent) && parent.name === n) return;
    if (n.text === "eval" && !ts.isTypeOfExpression(parent) && !this.#variable(n)) this.#doubt("eval", n);
    const symbol = this.#variable(n);
    if (!symbol || symbol.declarations!.some((d) => ts.getNameOfDeclaration(d) === n)) return;
    this.#references.set(symbol, (this.#references.get(symbol) ?? 0) + 1);
    if (ts.isCallExpression(parent) && parent.expression === n) {
      const calls = this.#calls.get(symbol);
      if (calls) calls.push(parent);
      else this.#calls.set(symbol, [parent]);
    }
    const sets =
      (ts.isBinaryExpression(parent) &&
        parent.left === n &&
        parent.operatorToken.kind >= ts.SyntaxKind.FirstAssignment &&
        parent.operatorToken.kind <= ts.SyntaxKind.LastAssignment) ||
      ((ts.isPrefixUnaryExpression(parent) || ts.isPostfixUnaryExpression(parent)) &&
        (parent.operator === ts.SyntaxKind.PlusPlusToken || parent.operator === ts.SyntaxKind.MinusMinusToken)) ||
      ((ts.isForInStatement(parent) || ts.isForOfStatement(parent)) && parent.initializer === n) ||
      ts.isShorthandPropertyAssignment(parent) ||
      ts.isArrayLiteralExpression(parent);
    if (sets && !(ts.isArrayLiteralExpression(parent) || ts.isShorthandPropertyAssignment(parent)))
      this.#written.add(symbol);
    else if (sets && this.#isPattern(parent)) this.#written.add(symbol);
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

  #check(n: ts.Node): void {
    if (ts.isElementAccessExpression(n)) {
      if (this.#isGlobal(n.expression) && this.#mayName(n.argumentExpression))
        this.#doubt(`${this.#short(n.expression)}[…] with a name made at run time`, n);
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
      if (ts.isObjectBindingPattern(n.name) && this.#holdsGlobal(n)) {
        for (const { propertyName: from, dotDotDotToken: rest } of n.name.elements) {
          if (rest || (from && ts.isComputedPropertyName(from) && this.#mayName(from.expression)))
            this.#doubt("a global object taken apart by names made at run time", n);
        }
      }
    } else if (ts.isPropertyAccessExpression(n)) {
      // How code gets at the constructors of async functions and generators.
      let of = this.#bare(n.expression);
      if (ts.isCallExpression(of) && of.arguments[0]) of = this.#bare(of.arguments[0]);
      if (n.name.text === "constructor" && (ts.isFunctionExpression(of) || ts.isArrowFunction(of)))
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
    if (ts.isNewExpression(n) && this.#isFree(callee, WORKERS)) {
      const texts = first && this.#scriptUrl(first);
      if (!texts?.every((t) => !t.open && this.#known.has(t.text.replace(/[?#].*$/, "").replace(/^\.?\//, ""))))
        this.#doubt(`new ${callee.getText(this.#source)}() of a script that is not in the app`, n);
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
  }
  return { used, doubts: [...doubts] };
}
