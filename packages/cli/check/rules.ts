import { readFileSync } from "node:fs";
import { join } from "node:path";
import type ts from "typescript";
import { Builtins, LOCKED, LOCKED_OBJECTS, OBJECTS, REPLACEABLE, memberPath } from "./builtins";
import { nodeRange, rangeOf, type Finding } from "./finding";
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
]);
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
const PROTOTYPE_OF = new Set(["Object.getPrototypeOf", "Reflect.getPrototypeOf"]);

/** What changing `path` on its holder does under AOT: null when it is allowed. */
function change(holder: string, path: string): "locked" | "locked-object" | null {
  // The engine's table leaves the host's `console` methods open; a Skathi image does not.
  if (LOCKED.has(path) || holder === "console") return "locked";
  if (LOCKED_OBJECTS.has(holder) && !REPLACEABLE.has(path)) return "locked-object";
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

  run(unit: Unit, file: ts.SourceFile, out: Finding[]): void {
    const t = this.typescript;
    const report = (code: string, message: string, start: number, end: number, expression?: ts.Expression) => {
      const finding: Finding = { code, message, file: unit.path, range: rangeOf(file, start, end), related: [] };
      if (expression) finding.expression = nodeRange(file, expression);
      out.push(finding);
    };
    const at = (node: ts.Node) => [node.getStart(file), node.getEnd()] as const;

    const visit = (node: ts.Node): void => {
      if (t.isIterationStatement(node, false) && this.tight(node.statement)) this.tightLoop(node, file, report);
      if (t.isBinaryExpression(node) && this.isAssignment(node.operatorToken.kind)) {
        this.assignment(node, (code, message) => report(code, message, ...at(node.left), node));
      } else if (t.isDeleteExpression(node)) {
        this.deletion(node, (code, message) => report(code, message, ...at(node.expression), node));
      } else if (t.isCallExpression(node) || t.isNewExpression(node)) {
        this.call(node, file, report);
        if (unit.typed && t.isCallExpression(node)) this.callback(node, file, report);
      } else if (t.isIdentifier(node) && node.text === "eval") {
        this.evalReference(node, (message) => report("SK2001", message, ...at(node)));
      } else if (t.isPropertyAccessExpression(node) && node.name.text === "eval") {
        if (!t.isTypeOfExpression(node.parent) && this.builtins.path(node.expression) === "globalThis")
          report("SK2001", "`eval` (through the global object) runs interpreted under AOT, without a JIT", ...at(node));
        return visit(node.expression);
      }
      if (t.isPropertyAccessExpression(node) && node.name.text === "constructor" && this.functionConstructor(node))
        report(
          "SK2002",
          "this is the `Function` constructor (or its async or generator form): what it compiles runs interpreted under AOT, without a JIT",
          ...at(node),
        );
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
    if (t.isArrayLiteralExpression(this.unwrap(callee.expression)) || !this.repeated(node)) return;
    report(
      "SK2007",
      `\`${method}\` calls this callback from a built-in that an AOT image runs in the interpreter; a \`for\` loop runs in the image`,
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
    else if (kind === "locked-object")
      report("SK1001", `\`${target.path}\` is added; ${target.holder} takes no new members under AOT`);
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

  /** `expr` names a script the build bundles and compiles: `new URL("./w.ts", import.meta.url)` or a `?worklet` / `?worker&url` import. */
  private bundledScript(expr: ts.Expression): boolean {
    const t = this.typescript;
    let e = expr;
    while (t.isParenthesizedExpression(e) || t.isAsExpression(e) || t.isNonNullExpression(e)) e = e.expression;
    if (t.isPropertyAccessExpression(e) && e.name.text === "href") e = e.expression;
    else if (
      t.isCallExpression(e) &&
      !e.arguments.length &&
      t.isPropertyAccessExpression(e.expression) &&
      e.expression.name.text === "toString"
    )
      e = e.expression.expression;
    if (t.isNewExpression(e) && t.isIdentifier(e.expression) && e.expression.text === "URL") {
      const [spec, base] = e.arguments ?? [];
      return (
        !!spec &&
        (t.isStringLiteral(spec) || t.isNoSubstitutionTemplateLiteral(spec)) &&
        /\.[cm]?[jt]sx?$/.test(spec.text) &&
        !!base &&
        t.isPropertyAccessExpression(base) &&
        base.name.text === "url" &&
        t.isMetaProperty(base.expression)
      );
    }
    if (!t.isIdentifier(e)) return false;
    const declaration = this.checker.getSymbolAtLocation(e)?.declarations?.[0];
    if (!declaration || !t.isImportClause(declaration) || !t.isStringLiteral(declaration.parent.moduleSpecifier))
      return false;
    const query = new URLSearchParams(declaration.parent.moduleSpecifier.text.split("?")[1] ?? "");
    return query.has("worklet") || (query.has("worker") && query.has("url"));
  }

  private call(
    node: ts.CallExpression | ts.NewExpression,
    file: ts.SourceFile,
    report: (code: string, message: string, start: number, end: number) => void,
  ): void {
    const t = this.typescript;
    const args: readonly ts.Expression[] = node.arguments ?? [];
    if (t.isCallExpression(node) && node.expression.kind === t.SyntaxKind.ImportKeyword) {
      const spec = args[0];
      if (spec && !t.isStringLiteral(spec) && !t.isNoSubstitutionTemplateLiteral(spec))
        report(
          "SK2004",
          "`import()` with a computed specifier; AOT loads only the modules the build could find",
          spec.getStart(file),
          spec.getEnd(),
        );
      return;
    }
    const span = (n: ts.Node) => [n.getStart(file), n.getEnd()] as const;
    const method = t.isPropertyAccessExpression(node.expression) ? node.expression : null;
    if (
      t.isCallExpression(node) &&
      method?.name.text === "addModule" &&
      t.isPropertyAccessExpression(method.expression) &&
      method.expression.name.text === "audioWorklet"
    ) {
      if (args[0] && !this.bundledScript(args[0]))
        report(
          "SK2011",
          "the build cannot see which worklet module this loads, so it is not compiled: its code runs in the interpreter, without a JIT",
          ...span(args[0]),
        );
      return;
    }
    const callee = this.builtins.path(node.expression);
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
    if (callee === "Worker" && t.isNewExpression(node)) {
      if (args[0] && !this.bundledScript(args[0]))
        report(
          "SK2011",
          "the build cannot see which script this worker runs, so it is not compiled: its code runs in the interpreter, without a JIT",
          ...span(args[0]),
        );
      return;
    }
    if (WEBASSEMBLY.has(callee)) {
      report(
        "SK2009",
        `\`${callee}\` compiles WebAssembly at run time; in a process that runs an AOT image it runs in the WebAssembly interpreter`,
        ...span(node.expression),
      );
      return;
    }
    if (RELOADS.has(callee) && t.isCallExpression(node)) {
      report(
        "SK2010",
        "after `location.reload()` an AOT build runs the app from its JavaScript, in the interpreter, until it is restarted",
        ...span(node.expression),
      );
      return;
    }
    if (
      (callee === "Reflect.construct" || callee === "Reflect.apply") &&
      args[0] &&
      this.builtins.path(args[0]) === "Function"
    ) {
      report(
        "SK2002",
        `\`${callee}(Function, …)\` compiles a string at run time; under AOT it runs interpreted, without a JIT`,
        ...span(node),
      );
      return;
    }
    if (callee === "Function") {
      const what = t.isNewExpression(node) ? "`new Function(…)`" : "`Function(…)`";
      report(
        "SK2002",
        `${what} compiles a string at run time; under AOT it runs interpreted, without a JIT`,
        node.getStart(file),
        node.expression.getEnd(),
      );
      return;
    }
    if (TIMERS.has(callee)) {
      const code = args[0];
      if (code && this.isString(code))
        report(
          "SK2003",
          `\`${callee}\` is given a string of code; Skathi timers take functions only, so it never runs`,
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
          kind === "locked-object"
            ? `\`${method.name.text}\` adds \`${shown}\`; ${holder} takes no new members under AOT`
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
      if (!kind || this.guarded(node, path, member.name)) continue;
      const shown = holder === "globalThis" ? `globalThis.${member.name}` : path;
      const message = callee.startsWith("Reflect.")
        ? `\`${callee}\` cannot change \`${shown}\` under AOT: it returns false and leaves the built-in as it was`
        : kind === "locked-object"
          ? `\`${callee}\` adds \`${shown}\`; ${holder} takes no new members under AOT`
          : `\`${callee}\` redefines \`${shown}\`; built-ins are read-only under AOT`;
      report("SK1002", message, ...span(member.node));
    }
  }

  /** `(() => {}).constructor`, `Object.getPrototypeOf(async function () {}).constructor`, `Function.prototype.constructor`. */
  private functionConstructor(node: ts.PropertyAccessExpression): boolean {
    const t = this.typescript;
    if (t.isTypeOfExpression(node.parent)) return false;
    if (
      t.isBinaryExpression(node.parent) &&
      node.parent.left === node &&
      this.isAssignment(node.parent.operatorToken.kind)
    )
      return false;
    const literal = (n: ts.Expression) => {
      const inner = this.unwrap(n);
      return t.isArrowFunction(inner) || t.isFunctionExpression(inner);
    };
    const target = this.unwrap(node.expression);
    if (literal(target)) return true;
    if (
      t.isCallExpression(target) &&
      PROTOTYPE_OF.has(this.builtins.path(target.expression) ?? "") &&
      target.arguments[0] &&
      literal(target.arguments[0])
    )
      return true;
    return this.builtins.path(node) === "Function.prototype.constructor";
  }

  private unwrap(node: ts.Expression): ts.Expression {
    let n = node;
    while (this.typescript.isParenthesizedExpression(n)) n = n.expression;
    return n;
  }

  private evalReference(node: ts.Identifier, report: (message: string) => void): void {
    const t = this.typescript;
    const parent = node.parent;
    if (t.isTypeOfExpression(parent)) return;
    if (t.isPropertyAccessExpression(parent) && parent.name === node) return;
    if (t.isQualifiedName(parent) && parent.right === node) return;
    if (t.isPropertyAssignment(parent) && parent.name === node) return;
    if (t.isMethodDeclaration(parent) || t.isPropertyDeclaration(parent) || t.isPropertySignature(parent)) return;
    if (t.isBindingElement(parent) || t.isVariableDeclaration(parent) || t.isParameter(parent)) return;
    if (t.isImportSpecifier(parent) || t.isExportSpecifier(parent)) return;
    if (!this.builtins.isGlobal(node)) return;
    const direct = t.isCallExpression(parent) && parent.expression === node;
    report(
      direct
        ? "`eval` runs interpreted under AOT, without a JIT"
        : "a reference to `eval` (an indirect eval) runs interpreted under AOT, without a JIT",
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
