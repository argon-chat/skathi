import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import type ts from "typescript";
import type { BundleLiveness } from "./bundle";
import { rewriteWorkerUrls, rewriteWorkletUrls } from "../vitecompat";
import {
  Builtins,
  LOCKED,
  LOCKED_OBJECTS,
  NON_THENABLE_PROTOTYPES,
  OBJECTS,
  REPLACEABLE,
  memberPath,
} from "./builtins";
import { nodeRange, rangeOf, type Finding } from "./finding";
import { EXTERNAL_MODULE_URL } from "./graph";
import type { TypeScript, Unit } from "./program";

const cryptoAlgorithms = new Map<string, string[]>(
  Object.entries(JSON.parse(readFileSync(join(import.meta.dir, "webcrypto.json"), "utf8"))),
);
const DEFINE_CALLS = new Set([
  "Object.defineProperty",
  "Object.defineProperties",
  "Object.assign",
  "Reflect.set",
  "Reflect.defineProperty",
  "Reflect.deleteProperty",
]);
const PROTOTYPE_CALLS = new Set(["Object.setPrototypeOf", "Reflect.setPrototypeOf"]);
const TIMERS = new Set(["setTimeout", "setInterval", "setImmediate"]);
const WEBASSEMBLY = new Set([
  "WebAssembly.compile",
  "WebAssembly.compileStreaming",
  "WebAssembly.instantiate",
  "WebAssembly.instantiateStreaming",
  "WebAssembly.Module",
  "WebAssembly.Module.customSections",
  "WebAssembly.Module.exports",
  "WebAssembly.Module.imports",
  "WebAssembly.Instance",
  "WebAssembly.Memory",
  "WebAssembly.Table",
  "WebAssembly.Global",
  "WebAssembly.Tag",
  "WebAssembly.Exception",
  "WebAssembly.validate",
  "WebAssembly.Suspending",
  "WebAssembly.promising",
]);
const FUNCTION_CONSTRUCTORS = new Set(["Function", "Function.constructor", "Function.prototype.constructor"]);
const RELOADS = new Set(["location.reload", "document.location.reload"]);
const ARRAY_CALLBACKS = new Set([
  "forEach",
  "map",
  "filter",
  "flatMap",
  "reduce",
  "reduceRight",
  "some",
  "every",
  "find",
  "findIndex",
  "findLast",
  "findLastIndex",
]);
const ARRAYS = new Set(["Array", "ReadonlyArray"]);
const COLLECTIONS = new Set(["Map", "ReadonlyMap", "Set", "ReadonlySet"]);

/** What changing `path` on its holder does under AOT: null when it is allowed. */
function change(holder: string, path: string): "locked" | "addition" | null {
  // The engine's table leaves the host's `console` methods open; a Skathi image does not.
  if (LOCKED.has(path) || holder === "console") return "locked";
  if (LOCKED_OBJECTS.has(holder) && !REPLACEABLE.has(path)) return "addition";
  if (path === holder + ".then" && NON_THENABLE_PROTOTYPES.has(holder)) return "addition";
  return null;
}

export class Rules {
  constructor(
    private readonly typescript: TypeScript,
    private readonly checker: ts.TypeChecker,
    private readonly builtins: Builtins,
    private readonly desktopCrypto = true,
    private readonly curveCrypto = false,
  ) {}

  run(unit: Unit, file: ts.SourceFile, out: Finding[], liveness?: BundleLiveness | null): void {
    const t = this.typescript;
    const report = (code: string, message: string, start: number, end: number, expression?: ts.Expression) => {
      const finding: Finding = { code, message, file: unit.path, range: rangeOf(file, start, end), related: [] };
      if (expression) {
        const write = t.isBinaryExpression(expression) || t.isDeleteExpression(expression);
        finding.expression = { range: nodeRange(file, expression), kind: write ? "write" : "call" };
      }
      out.push(finding);
    };
    const at = (node: ts.Node) => [node.getStart(file), node.getEnd()] as const;

    const visit = (node: ts.Node): void => {
      if (t.isIterationStatement(node, false) && this.tight(node.statement)) this.tightLoop(node, file, report);
      if (t.isBinaryExpression(node) && this.isAssignment(node.operatorToken.kind)) {
        this.assignment(node, (code, message) => report(code, message, ...at(node.left), node));
      } else if (t.isDeleteExpression(node)) {
        this.deletion(node, (code, message) => report(code, message, ...at(node.expression), node));
      } else if (t.isImportDeclaration(node) || t.isExportDeclaration(node)) {
        const spec = node.moduleSpecifier;
        const typeOnly = t.isImportDeclaration(node) ? node.importClause?.isTypeOnly : node.isTypeOnly;
        if (
          !typeOnly &&
          spec &&
          t.isStringLiteralLike(spec) &&
          this.externalModule(spec) &&
          (!liveness || liveness.hasImport(unit.path, spec.text))
        )
          report("SK2012", "Mini AOT cannot load a module from an external URL", ...at(spec));
      } else if (t.isCallExpression(node) || t.isNewExpression(node)) {
        this.call(node, file, (code, message, start, end) => {
          // Script URL rewrites can leave a live Worker without a mapping inside its original call.
          const mappedCall = code.startsWith("SK2") && code !== "SK2011";
          report(code, message, start, end, mappedCall ? node : undefined);
        });
        if (unit.typed && t.isCallExpression(node)) this.callback(node, file, report);
      } else if (t.isTaggedTemplateExpression(node) && FUNCTION_CONSTRUCTORS.has(this.builtins.path(node.tag) ?? "")) {
        report("SK2002", "Mini AOT cannot compile a function from a template string", ...at(node.tag), node);
      }
      t.forEachChild(node, visit);
    };
    visit(file);
  }

  /** A loop body that is all arithmetic and element access: no calls but `Math`'s, no closures. A `catch` block does not count. */
  private tight(body: ts.Node): boolean {
    const t = this.typescript;
    const plain = (node: ts.Node): boolean => {
      if (t.isCatchClause(node)) return true;
      if (t.isFunctionLike(node) || t.isAwaitExpression(node) || t.isYieldExpression(node)) return false;
      if (t.isNewExpression(node) || t.isTaggedTemplateExpression(node)) return false;
      if (t.isCallExpression(node) && !(this.builtins.path(node.expression) ?? "").startsWith("Math.")) return false;
      return t.forEachChild(node, (child) => !plain(child)) !== true;
    };
    return plain(body);
  }

  private tightLoop(
    loop: ts.IterationStatement,
    file: ts.SourceFile,
    report: (code: string, message: string, start: number, end: number) => void,
  ): void {
    const t = this.typescript;
    const k = t.SyntaxKind;
    const condition = t.isForStatement(loop)
      ? loop.condition
      : t.isWhileStatement(loop) || t.isDoStatement(loop)
        ? loop.expression
        : undefined;
    if (
      condition &&
      t.isBinaryExpression(condition) &&
      condition.operatorToken.kind >= k.LessThanToken &&
      condition.operatorToken.kind <= k.GreaterThanEqualsToken
    ) {
      for (const [side, other] of [
        [condition.left, condition.right],
        [condition.right, condition.left],
      ] as const) {
        if (t.isIdentifier(side) && this.numberParameter(side) && this.countsValue(loop.statement, other))
          report(
            "SK2005",
            `\`${side.text}\` bounds a tight loop as a \`number\`; an AOT image cannot assume it is an integer, and the loop runs about three times slower than with an integer bound`,
            side.getStart(file),
            side.getEnd(),
          );
      }
    }
    const body = (node: ts.Node): void => {
      if (t.isIterationStatement(node, false)) return;
      if (
        t.isBinaryExpression(node) &&
        this.isAssignment(node.operatorToken.kind) &&
        t.isElementAccessExpression(node.left) &&
        !t.isLiteralExpression(node.left.argumentExpression) &&
        this.numberArray(node.left.expression)
      )
        report(
          "SK2006",
          `\`${node.left.expression.getText(file)}\` is a \`number[]\` written by index in a tight loop; an AOT image stores into a typed array about twice as fast`,
          node.left.getStart(file),
          node.left.getEnd(),
        );
      if (t.isTryStatement(node) && !this.hasLoop(node.tryBlock)) {
        const start = node.getStart(file);
        report(
          "SK2008",
          "a `try` statement inside a tight loop; an AOT image runs such a loop about twice as slowly as with the `try` around it",
          start,
          start + 3,
        );
      }
      t.forEachChild(node, body);
    };
    body(loop.statement);
  }

  /** The counter compared with the bound is read as a value in the body, not only as an index: `total + i`, `i & 3`. */
  private countsValue(body: ts.Statement, counter: ts.Expression): boolean {
    const t = this.typescript;
    if (!t.isIdentifier(counter)) return false;
    const symbol = this.checker.getSymbolAtLocation(counter);
    if (!symbol) return false;
    const k = t.SyntaxKind;
    const look = (node: ts.Node): boolean => {
      if (t.isElementAccessExpression(node)) return look(node.expression);
      if (t.isIdentifier(node) && this.checker.getSymbolAtLocation(node) === symbol) {
        const parent = node.parent;
        if (
          t.isPostfixUnaryExpression(parent) ||
          (t.isPrefixUnaryExpression(parent) &&
            (parent.operator === k.PlusPlusToken || parent.operator === k.MinusMinusToken))
        )
          return false;
        return !(t.isBinaryExpression(parent) && parent.left === node && this.isAssignment(parent.operatorToken.kind));
      }
      return t.forEachChild(node, (child) => look(child) || undefined) === true;
    };
    return look(body);
  }

  private hasLoop(node: ts.Node): boolean {
    const t = this.typescript;
    return (
      t.isIterationStatement(node, false) || t.forEachChild(node, (child) => this.hasLoop(child) || undefined) === true
    );
  }

  /** `values.forEach((v) => …)` with a callback that would make a tight loop body. */
  private callback(
    node: ts.CallExpression,
    file: ts.SourceFile,
    report: (code: string, message: string, start: number, end: number) => void,
  ): void {
    const t = this.typescript;
    const callee = node.expression;
    const fn = node.arguments[0];
    if (!t.isPropertyAccessExpression(callee) || !fn || !(t.isArrowFunction(fn) || t.isFunctionExpression(fn))) return;
    const method = callee.name.text;
    if (!this.collectionMethod(callee) || !this.tight(fn.body)) return;
    if (t.isArrayLiteralExpression(this.builtins.unwrap(callee.expression)) || !this.repeated(node)) return;
    report(
      "SK2007",
      `\`${method}\` invokes a callback for each element inside a loop. Consider a direct loop on a hot path`,
      callee.name.getStart(file),
      callee.name.getEnd(),
    );
  }

  /** `forEach`, `map` and the rest on an array, or `forEach` on a Map or Set. */
  private collectionMethod(callee: ts.PropertyAccessExpression): boolean {
    const method = callee.name.text;
    if (!ARRAY_CALLBACKS.has(method)) return false;
    try {
      const holder = this.checker.getTypeAtLocation(callee.expression).getSymbol()?.name;
      return !!holder && (ARRAYS.has(holder) || (method === "forEach" && COLLECTIONS.has(holder)));
    } catch {
      return false;
    }
  }

  /** The call runs once per pass of a loop, or once per element of an outer array method, in the same function. */
  private repeated(call: ts.CallExpression): boolean {
    const t = this.typescript;
    let child: ts.Node = call;
    for (let node: ts.Node = call.parent; node; child = node, node = node.parent) {
      if (t.isIterationStatement(node, false)) {
        if (child === node.statement) return true;
        if (t.isForStatement(node) && (child === node.condition || child === node.incrementor)) return true;
        if ((t.isWhileStatement(node) || t.isDoStatement(node)) && child === node.expression) return true;
        continue;
      }
      if (t.isFunctionLike(node)) {
        const outer = node.parent;
        return (
          t.isCallExpression(outer) &&
          outer.arguments[0] === node &&
          t.isPropertyAccessExpression(outer.expression) &&
          this.collectionMethod(outer.expression)
        );
      }
    }
    return false;
  }

  private numberParameter(name: ts.Identifier): boolean {
    const t = this.typescript;
    const declaration = this.checker.getSymbolAtLocation(name)?.valueDeclaration;
    if (!declaration || !t.isParameter(declaration) || declaration.dotDotDotToken) return false;
    return this.checker.getTypeAtLocation(name).flags === t.TypeFlags.Number;
  }

  private numberArray(target: ts.Expression): boolean {
    const type = this.checker.getTypeAtLocation(target);
    if (type.symbol?.name !== "Array") return false;
    const [element] = this.checker.getTypeArguments(type as ts.TypeReference);
    return element?.flags === this.typescript.TypeFlags.Number;
  }

  private isAssignment(kind: ts.SyntaxKind): boolean {
    const k = this.typescript.SyntaxKind;
    return kind >= k.FirstAssignment && kind <= k.LastAssignment;
  }

  /** The members `node` can name: one, or each string of a key whose type is a union of literals. */
  private targets(node: ts.Expression): { holder: string; name: string; path: string }[] {
    const t = this.typescript;
    if (!t.isPropertyAccessExpression(node) && !t.isElementAccessExpression(node)) return [];
    const key = t.isPropertyAccessExpression(node) ? node.name : node.argumentExpression;
    // In `holder[key]` an identifier is a variable, not the member's name.
    const name = t.isElementAccessExpression(node) && t.isIdentifier(key) ? null : this.builtins.memberName(key);
    const names = name !== null ? [name] : this.keys(key);
    if (!names.length) return [];
    const holder = this.builtins.path(node.expression);
    if (holder === null) return [];
    return names.map((name) => ({ holder, name, path: memberPath(holder, name) }));
  }

  /** The member names an argument can be: a literal, or a variable whose type is a union of string literals. */
  private named(argument: ts.Expression): string[] {
    if (this.typescript.isIdentifier(argument)) return this.keys(argument);
    const name = this.builtins.memberName(argument);
    return name === null ? [] : [name];
  }

  private keys(key: ts.Node): string[] {
    try {
      const type = this.checker.getTypeAtLocation(key);
      const parts = type.isUnion() ? type.types : [type];
      return parts.every((part) => part.isStringLiteral())
        ? parts.map((part) => (part as ts.StringLiteralType).value)
        : [];
    } catch {
      return [];
    }
  }

  private assignment(node: ts.BinaryExpression, report: (code: string, message: string) => void): void {
    const t = this.typescript;
    const left = node.left;
    if (t.isIdentifier(left)) {
      if (
        LOCKED.has(left.text) &&
        !left.text.includes(".") &&
        this.builtins.isGlobal(left) &&
        !this.guarded(node, left.text, left.text)
      )
        report("SK1004", `the global \`${left.text}\` is assigned; AOT code cannot replace the language's globals`);
      return;
    }
    for (const target of this.targets(left)) this.assigned(node, target, report);
  }

  private assigned(
    node: ts.BinaryExpression,
    target: { holder: string; name: string; path: string },
    report: (code: string, message: string) => void,
  ): void {
    const t = this.typescript;
    if (target.name === "__proto__") {
      if (OBJECTS.has(target.holder))
        report(
          "SK1003",
          `\`${target.holder}.__proto__\` is assigned; AOT code cannot change what a built-in inherits from`,
        );
      return;
    }
    const kind = change(target.holder, target.path);
    // `??=` and `||=` write only when the member is missing, which a built-in never is.
    const k = t.SyntaxKind;
    const fills =
      node.operatorToken.kind === k.QuestionQuestionEqualsToken || node.operatorToken.kind === k.BarBarEqualsToken;
    if (
      !kind ||
      (fills && kind === "locked") ||
      this.restores(node.right, target.path) ||
      this.guarded(node, target.path, target.name)
    )
      return;
    if (target.holder === "globalThis")
      report("SK1004", `\`globalThis.${target.name}\` is replaced; AOT code cannot replace the language's globals`);
    else if (kind === "addition") report("SK1001", `AOT code cannot add \`${target.path}\` to this built-in`);
    else report("SK1001", `\`${target.path}\` is replaced; AOT code cannot change built-in methods`);
  }

  private deletion(node: ts.DeleteExpression, report: (code: string, message: string) => void): void {
    for (const target of this.targets(node.expression)) {
      if (change(target.holder, target.path) !== "locked" || this.guarded(node, target.path, target.name)) continue;
      if (target.holder === "globalThis")
        report("SK1004", `\`globalThis.${target.name}\` is deleted; AOT code cannot remove the language's globals`);
      else report("SK1001", `\`${target.path}\` is deleted; AOT code cannot change built-in methods`);
    }
  }

  private receiver(expr: ts.Expression, name: string): ts.Expression | null {
    const t = this.typescript;
    const e = this.builtins.unwrap(expr);
    if (t.isPropertyAccessExpression(e) && e.name.text === name) return e.expression;
    if (t.isElementAccessExpression(e) && this.builtins.key(e.argumentExpression) === name) return e.expression;
    return null;
  }

  private audioWorklet(expr: ts.Expression, depth = 0): boolean {
    if (depth > 8) return false;
    const t = this.typescript;
    const e = this.builtins.unwrap(expr);
    if (this.receiver(e, "audioWorklet")) return true;
    if (t.isIdentifier(e)) {
      const init = this.builtins.initializer(e);
      if (init && this.audioWorklet(init, depth + 1)) return true;
      const d = this.checker.getSymbolAtLocation(e)?.valueDeclaration;
      if (d && t.isBindingElement(d) && t.isObjectBindingPattern(d.parent)) {
        const key = d.propertyName ?? d.name;
        if (t.isIdentifier(key) && key.text === "audioWorklet") return true;
      }
    }
    const type = this.checker.getTypeAtLocation(e).getNonNullableType().getSymbol();
    return type?.name === "AudioWorklet" && !!type.declarations?.some((d) => d.getSourceFile().isDeclarationFile);
  }

  private bundledScript(
    node: ts.NewExpression | ts.CallExpression,
    expr: ts.Expression,
    kind: "worker" | "worklet",
    depth = 0,
  ): boolean {
    if (depth > 8) return false;
    const t = this.typescript;
    let e = this.builtins.unwrap(expr);
    if (t.isPropertyAccessExpression(e) && e.name.text === "href" && t.isNewExpression(e.expression)) e = e.expression;
    else if (
      t.isCallExpression(e) &&
      !e.arguments.length &&
      t.isPropertyAccessExpression(e.expression) &&
      e.expression.name.text === "toString"
    )
      e = e.expression.expression;
    if (!depth && t.isNewExpression(e) && t.isIdentifier(e.expression) && e.expression.text === "URL") {
      // Only a URL at the call site is rewritten, and only for the spelling the bundler recognizes.
      const file = node.getSourceFile();
      const code = file.text.slice(node.getStart(file), expr.end) + ")";
      let path: string | undefined;
      const record = (spec: string) => (path = spec);
      if (kind === "worker") rewriteWorkerUrls(code, file.fileName, record);
      else rewriteWorkletUrls(code, record);
      return path !== undefined && t.sys.fileExists(resolve(dirname(file.fileName), path));
    }
    if (!t.isIdentifier(e)) return false;
    const init = this.builtins.initializer(e);
    if (init) return this.bundledScript(node, init, kind, depth + 1);
    let declaration = this.checker.getSymbolAtLocation(e)?.declarations?.[0];
    if (declaration && t.isImportSpecifier(declaration) && declaration.propertyName?.text === "default")
      declaration = declaration.parent.parent;
    if (!declaration || !t.isImportClause(declaration) || !t.isStringLiteral(declaration.parent.moduleSpecifier))
      return false;
    const query = new URLSearchParams(declaration.parent.moduleSpecifier.text.split("?")[1] ?? "");
    if (query.has("sharedworker")) return false;
    return query.has("worker") ? kind === "worker" && query.has("url") : kind === "worklet" && query.has("worklet");
  }

  private externalModule(spec: ts.Expression, depth = 0): boolean {
    const t = this.typescript;
    if (depth > 8) return false;
    const node = this.builtins.unwrap(spec);
    if (t.isStringLiteralLike(node) || t.isTemplateExpression(node))
      return EXTERNAL_MODULE_URL.test(t.isTemplateExpression(node) ? node.head.text : node.text);
    if (t.isBinaryExpression(node) && node.operatorToken.kind === t.SyntaxKind.PlusToken)
      return this.externalModule(node.left, depth + 1);
    if (t.isConditionalExpression(node))
      return this.externalModule(node.whenTrue, depth + 1) && this.externalModule(node.whenFalse, depth + 1);
    const init = t.isIdentifier(node) && this.builtins.initializer(node);
    return !!init && this.externalModule(init, depth + 1);
  }

  private call(
    node: ts.CallExpression | ts.NewExpression,
    file: ts.SourceFile,
    report: (code: string, message: string, start: number, end: number) => void,
  ): void {
    const t = this.typescript;
    const args: readonly ts.Expression[] = node.arguments ?? [];
    const imported = node.expression.kind === t.SyntaxKind.ImportKeyword;
    const callee = this.builtins.path(node.expression);
    if (t.isCallExpression(node) && (imported || callee === "require")) {
      const spec = args[0];
      if (spec && this.externalModule(spec))
        report("SK2012", "Mini AOT cannot load a module from an external URL", spec.getStart(file), spec.getEnd());
      else if (spec && !t.isStringLiteralLike(this.builtins.unwrap(spec)))
        report(
          "SK2004",
          `\`${imported ? "import" : "require"}()\` uses a computed specifier. AOT loads only bundled modules`,
          spec.getStart(file),
          spec.getEnd(),
        );
      return;
    }
    const span = (n: ts.Node) => [n.getStart(file), n.getEnd()] as const;
    const method = t.isPropertyAccessExpression(node.expression) ? node.expression : null;
    const worklet = t.isCallExpression(node) && this.receiver(node.expression, "addModule");
    if (worklet && this.audioWorklet(worklet)) {
      if (args[0] && !this.bundledScript(node, args[0], "worklet"))
        report(
          "SK2011",
          "Mini AOT requires a bundled script image. Import the URL with `?worklet` or pass `new URL(…, import.meta.url)` directly to `addModule`.",
          ...span(args[0]),
        );
      return;
    }
    if (callee === null) return;
    if (t.isCallExpression(node) && method && /^(?:crypto\.)?subtle\.[^.]+$/.test(callee)) {
      const name = method.name.text;
      if (!cryptoAlgorithms.has(name) || name === "derivedKeyType") {
        if (!(name in Object.prototype)) report("SK6015", `SubtleCrypto has no ${name} method`, ...span(method.name));
        return;
      }
      if (this.curveCrypto)
        for (const arg of args) {
          if (!t.isObjectLiteralExpression(arg)) continue;
          for (const p of arg.properties) {
            const member = p.name ? this.builtins.memberName(p.name) : null;
            if (
              t.isPropertyAssignment(p) &&
              (member === "namedCurve" || member === "crv") &&
              t.isStringLiteralLike(p.initializer) &&
              p.initializer.text === "P-256"
            )
              report(
                "SK6016",
                "P-256 is not recommended: its security is under review. Use P-384, Ed25519 or ML-DSA for signatures and X25519 or ML-KEM for key agreement",
                ...span(p.initializer),
              );
          }
        }
      const check = (op: string, arg?: ts.Expression) => {
        if (!arg) return;
        let literal = arg;
        if (t.isObjectLiteralExpression(arg)) {
          const member = arg.properties.find((p) => p.name && this.builtins.memberName(p.name) === "name");
          if (
            !member ||
            !t.isPropertyAssignment(member) ||
            arg.properties.some((p) => t.isSpreadAssignment(p) || (p.name && t.isComputedPropertyName(p.name)))
          )
            return;
          literal = member.initializer;
        }
        const supported = cryptoAlgorithms.get(op);
        if (
          this.desktopCrypto &&
          t.isStringLiteralLike(literal) &&
          supported &&
          !supported.includes(literal.text.toUpperCase())
        )
          report(
            "SK6015",
            supported.length === 0
              ? `${JSON.stringify(literal.text)} is unavailable: the desktop host has no algorithm for ${name}`
              : `${JSON.stringify(literal.text)} is unavailable for ${name}. Supported algorithms include ${supported.join(", ")}`,
            ...span(literal),
          );
      };
      if (name !== "exportKey")
        check(name, args[name === "importKey" ? 2 : name === "wrapKey" || name === "unwrapKey" ? 3 : 0]);
      if (name === "deriveKey") check("derivedKeyType", args[2]);
      if (name === "unwrapKey") check("importKey", args[4]);
      if (name === "encapsulateKey") check("importKey", args[2]);
      if (name === "decapsulateKey") check("importKey", args[3]);
      return;
    }
    const { target, params, fn } = this.invocation(callee, node.expression, args);
    if (target === "importScripts" && t.isCallExpression(node) && params?.length !== 0) {
      report(
        "SK2011",
        "Mini AOT cannot load source with `importScripts`. Use a static import in a module worker.",
        ...span(node.expression),
      );
      return;
    }
    if (target === "Worker" && (t.isNewExpression(node) || callee === "Reflect.construct")) {
      const url = params?.[0];
      if (!params || (url && !this.bundledScript(node, url, "worker")))
        report(
          "SK2011",
          "Mini AOT requires a bundled script image. Import the URL with `?worker&url` or use `new Worker(new URL(…, import.meta.url))`.",
          ...span(url ?? args[1] ?? node),
        );
      return;
    }
    if (target === "eval") {
      const code = this.boundEvalArgument(fn) ?? params?.[0];
      if (code ? this.nonString(code) : params !== undefined) return;
      report("SK2001", "`eval` cannot run JavaScript source in Mini AOT", ...span(node.expression));
      return;
    }
    if (target && FUNCTION_CONSTRUCTORS.has(target)) {
      report(
        "SK2002",
        "the `Function` constructor and its async and generator forms cannot compile code in Mini AOT",
        node.getStart(file),
        node.expression.getEnd(),
      );
      return;
    }
    if (target && WEBASSEMBLY.has(target)) {
      report(
        "SK2009",
        `\`${target}\` requires WebAssembly, which is unavailable in Mini AOT`,
        ...span(node.expression),
      );
      return;
    }
    if (target && RELOADS.has(target) && t.isCallExpression(node)) {
      report(
        "SK2010",
        "`location.reload()` cannot reload a Mini AOT image. Reset the app state or restart the app",
        ...span(node.expression),
      );
      return;
    }
    if (target && TIMERS.has(target)) {
      const code = params?.[0];
      if (code && this.isString(code))
        report(
          "SK2003",
          `\`${target}\` is given a string of code; Skathi timers take functions only, so it never runs`,
          ...span(code),
        );
      return;
    }
    if (PROTOTYPE_CALLS.has(callee)) {
      const target = args[0] && this.builtins.path(args[0]);
      if (target && (OBJECTS.has(target) || target === "globalThis") && !this.guarded(node, target, ""))
        report(
          "SK1003",
          `\`${callee}\` changes what \`${target}\` inherits from; AOT built-ins cannot be rewired`,
          ...span(node),
        );
      return;
    }
    if (method && /^__define[GS]etter__$/.test(method.name.text)) {
      const holder = this.builtins.path(method.expression);
      if (!holder || !args[0] || !(OBJECTS.has(holder) || holder === "globalThis")) return;
      for (const name of this.named(args[0])) {
        const path = memberPath(holder, name);
        const kind = change(holder, path);
        if (!kind || this.guarded(node, path, name)) continue;
        const shown = holder === "globalThis" ? `globalThis.${name}` : path;
        report(
          "SK1002",
          kind === "addition"
            ? `\`${method.name.text}\` cannot add \`${shown}\` under AOT`
            : `\`${method.name.text}\` redefines \`${shown}\`; built-ins are read-only under AOT`,
          ...span(args[0]),
        );
      }
      return;
    }
    if (!DEFINE_CALLS.has(callee)) return;
    const holder = args[0] && this.builtins.path(args[0]);
    if (!holder || !(OBJECTS.has(holder) || holder === "globalThis")) return;
    const members: { name: string; node: ts.Node }[] = [];
    const fromObject = (arg: ts.Expression | undefined) => {
      if (!arg || !t.isObjectLiteralExpression(arg)) return;
      for (const property of arg.properties) {
        if (!property.name) continue;
        const name = this.builtins.memberName(property.name);
        if (name !== null) members.push({ name, node: property.name });
      }
    };
    if (callee === "Object.defineProperties") fromObject(args[1]);
    else if (callee === "Object.assign") for (const arg of args.slice(1)) fromObject(arg);
    else if (args[1]) for (const name of this.named(args[1])) members.push({ name, node: args[1] });
    for (const member of members) {
      const path = memberPath(holder, member.name);
      const kind = change(holder, path);
      if (callee === "Reflect.deleteProperty" && kind === "addition") continue;
      if (!kind || this.guarded(node, path, member.name)) continue;
      const shown = holder === "globalThis" ? `globalThis.${member.name}` : path;
      const message = callee.startsWith("Reflect.")
        ? `\`${callee}\` cannot change \`${shown}\` under AOT: it returns false and leaves the built-in as it was`
        : kind === "addition"
          ? `\`${callee}\` cannot add \`${shown}\` under AOT`
          : `\`${callee}\` redefines \`${shown}\`; built-ins are read-only under AOT`;
      report("SK1002", message, ...span(member.node));
    }
  }

  private invocation(callee: string, expression: ts.Expression, args: readonly ts.Expression[]) {
    const array = (arg?: ts.Expression) => {
      const value = arg && this.builtins.unwrap(arg);
      return value && this.typescript.isArrayLiteralExpression(value) ? value.elements : undefined;
    };
    if (callee === "Reflect.apply" || callee === "Reflect.construct") {
      const target = args[0] ? this.builtins.path(args[0]) : null;
      return { target, params: array(args[callee === "Reflect.apply" ? 2 : 1]), fn: args[0] };
    }
    if (callee.endsWith(".call"))
      return { target: callee.slice(0, -5), params: args.slice(1), fn: this.receiver(expression, "call") };
    if (callee.endsWith(".apply"))
      return { target: callee.slice(0, -6), params: array(args[1]), fn: this.receiver(expression, "apply") };
    return { target: callee, params: args, fn: expression };
  }

  private boundEvalArgument(fn: ts.Expression | null | undefined, depth = 0): ts.Expression | undefined {
    if (!fn || depth > 8) return;
    const value = this.builtins.value(fn);
    if (!this.typescript.isCallExpression(value) || this.builtins.path(value.expression) !== "eval.bind") return;
    return this.boundEvalArgument(this.receiver(value.expression, "bind"), depth + 1) ?? value.arguments[1];
  }

  private nonString(value: ts.Expression): boolean {
    const t = this.typescript;
    const node = this.builtins.value(value);
    return (
      t.isNumericLiteral(node) ||
      t.isBigIntLiteral(node) ||
      t.isObjectLiteralExpression(node) ||
      t.isArrayLiteralExpression(node) ||
      t.isArrowFunction(node) ||
      t.isFunctionExpression(node) ||
      node.kind === t.SyntaxKind.NullKeyword ||
      node.kind === t.SyntaxKind.TrueKeyword ||
      node.kind === t.SyntaxKind.FalseKeyword ||
      t.isVoidExpression(node) ||
      this.builtins.path(node) === "undefined"
    );
  }

  private isString(node: ts.Expression): boolean {
    const t = this.typescript;
    if (t.isStringLiteralLike(node) || t.isTemplateExpression(node)) return true;
    try {
      const type = this.checker.getTypeAtLocation(node);
      return (type.flags & t.TypeFlags.StringLike) !== 0;
    } catch {
      return false;
    }
  }

  /** `x = x` or `x = saved` where `saved` was read from `x`: putting the original back is allowed. */
  private restores(value: ts.Expression, path: string): boolean {
    const t = this.typescript;
    let node = value;
    while (t.isParenthesizedExpression(node)) node = node.expression;
    if (
      t.isBinaryExpression(node) &&
      (node.operatorToken.kind === t.SyntaxKind.BarBarToken ||
        node.operatorToken.kind === t.SyntaxKind.QuestionQuestionToken)
    )
      return this.restores(node.left, path);
    if (this.builtins.path(node) === path) return true;
    if (t.isIdentifier(node)) {
      const declaration = this.checker.getSymbolAtLocation(node)?.valueDeclaration;
      return (
        !!declaration &&
        t.isVariableDeclaration(declaration) &&
        !!declaration.initializer &&
        this.builtins.path(declaration.initializer) === path
      );
    }
    return false;
  }

  /** A polyfill guard around the change: `if (!X.prototype.m)`, `"m" in X.prototype`, `X.m || (X.m = …)`. */
  private guarded(node: ts.Node, path: string, name: string): boolean {
    const t = this.typescript;
    const mentions = (condition: ts.Node): boolean => {
      let found = false;
      const look = (n: ts.Node): void => {
        if (found) return;
        if (
          (t.isPropertyAccessExpression(n) || t.isElementAccessExpression(n) || t.isIdentifier(n)) &&
          this.builtins.path(n) === path
        )
          found = true;
        else if (name && t.isStringLiteralLike(n) && n.text === name) found = true;
        // `if (!Runtime.isAot())`: the change does not run from an image.
        else if (t.isPropertyAccessExpression(n) && n.name.text === "isAot") found = true;
        else t.forEachChild(n, look);
      };
      look(condition);
      return found;
    };
    let child: ts.Node = node;
    for (let parent = node.parent; parent; child = parent, parent = parent.parent) {
      if (t.isFunctionLike(parent) || t.isClassLike(parent)) return false;
      if (t.isIfStatement(parent) && child !== parent.expression && mentions(parent.expression)) return true;
      if (t.isConditionalExpression(parent) && child !== parent.condition && mentions(parent.condition)) return true;
      if (
        t.isBinaryExpression(parent) &&
        child === parent.right &&
        [t.SyntaxKind.AmpersandAmpersandToken, t.SyntaxKind.BarBarToken, t.SyntaxKind.QuestionQuestionToken].includes(
          parent.operatorToken.kind,
        ) &&
        mentions(parent.left)
      )
        return true;
      if (t.isBlock(parent) || t.isSourceFile(parent) || t.isModuleBlock(parent) || t.isCaseClause(parent)) {
        // An early exit before the change: `if (Array.prototype.at) return;`
        for (const statement of parent.statements) {
          if (statement === child) break;
          if (t.isIfStatement(statement) && mentions(statement.expression) && this.exits(statement.thenStatement))
            return true;
        }
      }
    }
    return false;
  }

  private exits(statement: ts.Statement): boolean {
    const t = this.typescript;
    if (t.isReturnStatement(statement) || t.isThrowStatement(statement)) return true;
    return t.isBlock(statement) && statement.statements.some((s) => t.isReturnStatement(s) || t.isThrowStatement(s));
  }
}
