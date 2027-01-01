import { readFileSync } from "node:fs";
import { join } from "node:path";
import type ts from "typescript";
import type { TypeScript } from "./program";

interface Table {
  table: string;
  engine: string;
  locked: string[];
  replaceable: string[];
  lockedObjects: string[];
  nonThenablePrototypes: string[];
  objects: string[];
}
const data = JSON.parse(readFileSync(join(import.meta.dir, "builtins.json"), "utf8")) as Table;

/** Engine built-ins whose replacement or deletion throws under AOT (`Array.prototype.push`, `Map`). */
export const LOCKED: ReadonlySet<string> = new Set(data.locked);
/** Engine built-ins that stay replaceable (`Date.now`, `Promise`). */
export const REPLACEABLE: ReadonlySet<string> = new Set(data.replaceable);
/** Objects that take no new members (`Object.prototype`). */
export const LOCKED_OBJECTS: ReadonlySet<string> = new Set(data.lockedObjects);
export const NON_THENABLE_PROTOTYPES: ReadonlySet<string> = new Set(data.nonThenablePrototypes);
/** Prototypes, constructors and namespaces. */
export const OBJECTS: ReadonlySet<string> = new Set(data.objects);
export const TABLE_ID: string = data.table;

const GLOBAL_OBJECTS = new Set(["globalThis", "window", "self", "global"]);
const PROTOTYPE_OF = new Set(["Object.getPrototypeOf", "Reflect.getPrototypeOf"]);
const WELL_KNOWN_SYMBOL = /^Symbol\.[A-Za-z]+$/;

/** `holder.member` in the table's notation. */
export const memberPath = (holder: string, member: string) =>
  holder === "globalThis" ? member : WELL_KNOWN_SYMBOL.test(member) ? `${holder}[${member}]` : `${holder}.${member}`;

/** Resolves expressions to the engine built-in they name, using the checker to see through shadowing. */
export class Builtins {
  constructor(
    private readonly typescript: TypeScript,
    private readonly program: ts.Program,
    private readonly checker: ts.TypeChecker,
  ) {}

  private globalDeclaration(declaration: ts.Declaration): boolean {
    const file = declaration.getSourceFile();
    if (this.program.isSourceFileDefaultLibrary(file)) return true;
    // In .js TypeScript can add the receiver of Promise.resolve = fn as a declaration of Promise.
    const t = this.typescript;
    const parent = declaration.parent;
    if (
      t.isIdentifier(declaration) &&
      (t.isPropertyAccessExpression(parent) || t.isElementAccessExpression(parent)) &&
      parent.expression === declaration
    )
      return true;
    if (!file.isDeclarationFile) return false;
    if (!this.typescript.isExternalModule(file)) return true;
    for (let node: ts.Node | undefined = declaration; node; node = node.parent) {
      if (this.typescript.isModuleDeclaration(node) && node.name.text === "global") return true;
    }
    return false;
  }

  /** The identifier refers to the global binding of its name, not to a local or an import. */
  isGlobal(id: ts.Identifier): boolean {
    let symbol: ts.Symbol | undefined;
    try {
      symbol = this.checker.getSymbolAtLocation(id);
    } catch {
      symbol = undefined;
    }
    const declarations = symbol?.declarations ?? [];
    return declarations.every((d) => this.globalDeclaration(d));
  }

  /** A property name as written, if it is a constant: `.push`, `["push"]`, `[Symbol.iterator]`. */
  memberName(node: ts.Expression | ts.PropertyName | ts.MemberName): string | null {
    const t = this.typescript;
    if (t.isIdentifier(node) || t.isPrivateIdentifier(node)) return t.isIdentifier(node) ? node.text : null;
    if (t.isStringLiteral(node) || t.isNoSubstitutionTemplateLiteral(node) || t.isNumericLiteral(node))
      return node.text;
    if (t.isComputedPropertyName(node)) return this.memberName(node.expression);
    if (t.isPropertyAccessExpression(node) && t.isIdentifier(node.expression) && node.expression.text === "Symbol") {
      return this.isGlobal(node.expression) ? `Symbol.${node.name.text}` : null;
    }
    return null;
  }

  /** "globalThis", a global's name, or a dotted built-in path; null when the expression is not a built-in. */
  path(node: ts.Expression, depth = 0): string | null {
    const t = this.typescript;
    if (depth > 8) return null;
    node = this.unwrap(node);
    if (t.isBinaryExpression(node)) {
      if (node.operatorToken.kind === t.SyntaxKind.CommaToken) return this.path(node.right, depth + 1);
      if (
        node.operatorToken.kind === t.SyntaxKind.BarBarToken ||
        node.operatorToken.kind === t.SyntaxKind.QuestionQuestionToken
      ) {
        const left = this.path(node.left, depth + 1);
        if (left === "Function" || left === "eval") return left;
      }
    }
    if (t.isIdentifier(node)) {
      if (this.isGlobal(node)) return GLOBAL_OBJECTS.has(node.text) ? "globalThis" : node.text;
      return this.alias(node, depth);
    }
    if (t.isPropertyAccessExpression(node) || t.isElementAccessExpression(node)) {
      const name = t.isPropertyAccessExpression(node) ? this.memberName(node.name) : this.key(node.argumentExpression);
      return this.member(node.expression, name, depth);
    }
    if (t.isCallExpression(node)) {
      const callee = this.path(node.expression, depth + 1);
      const [target, key] = node.arguments;
      if (callee === "Reflect.get" && target && key) return this.member(target, this.key(key), depth);
      if (callee === "Function.bind" || callee === "Function.prototype.constructor.bind") return "Function";
      if (callee === "eval.bind") return "eval";
    }
    return null;
  }

  unwrap(node: ts.Expression): ts.Expression {
    const t = this.typescript;
    while (
      t.isParenthesizedExpression(node) ||
      t.isNonNullExpression(node) ||
      t.isAsExpression(node) ||
      t.isSatisfiesExpression(node) ||
      t.isTypeAssertionExpression(node)
    )
      node = node.expression;
    return node;
  }

  key(node: ts.Expression): string | null {
    const t = this.typescript;
    const value = this.value(node);
    return t.isIdentifier(value) ? null : this.memberName(value);
  }

  value(node: ts.Expression): ts.Expression {
    let value = this.unwrap(node);
    for (let depth = 0; depth < 8 && this.typescript.isIdentifier(value); depth++) {
      const init = this.initializer(value);
      if (!init) break;
      value = this.unwrap(init);
    }
    return value;
  }

  private member(node: ts.Expression, name: string | null, depth: number): string | null {
    if (name === null) return null;
    const t = this.typescript;
    if (name === "constructor") {
      const target = this.unwrap(node);
      const fn = this.functionValue(target);
      if (fn) {
        const own = t.isIdentifier(target) && this.constructorWrite(target, fn);
        return own ? this.path(own, depth + 1) : "Function";
      }
      if (
        t.isCallExpression(target) &&
        target.arguments[0] &&
        this.functionValue(target.arguments[0]) &&
        PROTOTYPE_OF.has(this.path(target.expression, depth + 1) ?? "")
      )
        return "Function";
    }
    const holder = this.path(node, depth + 1);
    if (holder === null) return null;
    if (holder === "globalThis" && GLOBAL_OBJECTS.has(name)) return "globalThis";
    return memberPath(holder, name);
  }

  private functionValue(node: ts.Expression): ts.FunctionLikeDeclaration | undefined {
    const t = this.typescript;
    const value = this.value(node);
    if (t.isIdentifier(value)) {
      const declaration = this.checker.getSymbolAtLocation(value)?.valueDeclaration;
      return declaration && t.isFunctionDeclaration(declaration) ? declaration : undefined;
    }
    return t.isArrowFunction(value) || t.isFunctionExpression(value) ? value : undefined;
  }

  private constructorWrite(target: ts.Identifier, fn: ts.FunctionLikeDeclaration): ts.Expression | undefined {
    const t = this.typescript;
    for (let scope = target.parent; scope; scope = scope.parent) {
      if (!t.isSourceFile(scope) && !t.isBlock(scope)) continue;
      for (let i = scope.statements.length - 1; i >= 0; i--) {
        const statement = scope.statements[i]!;
        if (statement.end > target.pos || !t.isExpressionStatement(statement)) continue;
        const expr = this.unwrap(statement.expression);
        if (t.isCallExpression(expr) && t.isPropertyAccessExpression(expr.expression)) {
          const [obj, key, value, receiver] = expr.arguments;
          if (!obj || !key || this.key(key) !== "constructor" || this.functionValue(obj) !== fn) continue;
          const holder = expr.expression.expression;
          if (!t.isIdentifier(holder) || !this.isGlobal(holder)) continue;
          const method = memberPath(holder.text, expr.expression.name.text);
          if (method === "Reflect.deleteProperty") return undefined;
          if (method === "Reflect.set" && (!receiver || this.functionValue(receiver) === fn)) return value;
          if (value && (method === "Object.defineProperty" || method === "Reflect.defineProperty")) {
            const descriptor = this.value(value);
            if (!t.isObjectLiteralExpression(descriptor)) continue;
            for (const p of descriptor.properties)
              if (t.isPropertyAssignment(p) && this.memberName(p.name) === "value") return p.initializer;
          }
          continue;
        }
        const remove = t.isDeleteExpression(expr);
        if (!remove && !(t.isBinaryExpression(expr) && expr.operatorToken.kind === t.SyntaxKind.EqualsToken)) continue;
        const left = this.unwrap(remove ? expr.expression : expr.left);
        if (!t.isPropertyAccessExpression(left) && !t.isElementAccessExpression(left)) continue;
        const key = t.isPropertyAccessExpression(left) ? left.name.text : this.key(left.argumentExpression);
        if (key === "constructor" && this.functionValue(left.expression) === fn) return remove ? undefined : expr.right;
      }
    }
    return undefined;
  }

  initializer(id: ts.Identifier): ts.Expression | undefined {
    const t = this.typescript;
    const d = this.checker.getSymbolAtLocation(id)?.valueDeclaration;
    return d && t.isVariableDeclaration(d) && t.isIdentifier(d.name) && t.getCombinedNodeFlags(d) & t.NodeFlags.Const
      ? d.initializer
      : undefined;
  }

  /** `const AP = Array.prototype`, `const { prototype } = Array`: the built-in a constant names. */
  private alias(id: ts.Identifier, depth: number): string | null {
    const t = this.typescript;
    const declaration = this.checker.getSymbolAtLocation(id)?.valueDeclaration;
    if (declaration && t.isBindingElement(declaration)) return this.destructured(declaration, depth);
    const init = this.initializer(id);
    return init ? this.path(init, depth + 1) : null;
  }

  private destructured(element: ts.BindingElement, depth: number): string | null {
    const t = this.typescript;
    const names: string[] = [];
    let node: ts.Node = element;
    while (t.isBindingElement(node)) {
      if (node.dotDotDotToken || !t.isObjectBindingPattern(node.parent)) return null;
      const key = node.propertyName ?? node.name;
      const name = t.isComputedPropertyName(key)
        ? this.key(key.expression)
        : t.isIdentifier(key) || t.isStringLiteral(key)
          ? this.memberName(key)
          : null;
      if (name === null) return null;
      names.unshift(name);
      node = node.parent.parent;
    }
    if (!t.isVariableDeclaration(node) || !node.initializer || !(t.getCombinedNodeFlags(node) & t.NodeFlags.Const))
      return null;
    let path = this.path(node.initializer, depth + 1);
    for (const name of names) {
      if (path === null) return null;
      path = path === "globalThis" && GLOBAL_OBJECTS.has(name) ? "globalThis" : memberPath(path, name);
    }
    return path;
  }
}
