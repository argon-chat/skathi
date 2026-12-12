import type ts from "typescript";
import { stdModuleFile } from "../runtime-path";
import { Builtins } from "./builtins";
import type { BundleLiveness } from "./bundle";
import { nodeRange, type Finding } from "./finding";
import type { TypeScript, Unit } from "./program";

// Prefixes must be outside the result slot alphabet ('0' through 'r').
export const kernelTypes = {
  kernelF32: { lane: "F32", array: Float32Array, prefix: "", format: 1 },
  kernelI32: { lane: "I32", array: Int32Array, prefix: "~", format: 2 },
  kernelF64: { lane: "F64", array: Float64Array, prefix: "$", format: 5 },
} as const;
export type KernelName = keyof typeof kernelTypes;
export function isKernelName(name: string): name is KernelName {
  return Object.hasOwn(kernelTypes, name);
}

type KernelFunction = ts.ArrowFunction | ts.FunctionExpression | ts.FunctionDeclaration;
type Invocation = { call: ts.CallExpression; args: readonly ts.Expression[] };
type KernelMethod = Invocation &
  (
    | { kernel: KernelName; run: false }
    | { kernel: KernelName; run: true; source: Invocation }
    | { kernel: KernelName; run: true; reduction: boolean }
  );
type Problem = { ok: false; node: ts.Node; message: string; help: string };
export type KernelOperand = number | { bits: number | bigint };
export interface KernelPlan {
  ok: true;
  steps: { op: string; args: KernelOperand[] }[];
  result: number;
}

interface Operation {
  code: string;
  arity: number;
  kind: "arithmetic" | "float" | "compare" | "select" | "reduce";
}

export const kernelOps: ReadonlyMap<string, Operation> = new Map<string, Operation>([
  ["add", { code: "a", arity: 1, kind: "arithmetic" }],
  ["sub", { code: "s", arity: 1, kind: "arithmetic" }],
  ["mul", { code: "m", arity: 1, kind: "arithmetic" }],
  ["div", { code: "d", arity: 1, kind: "float" }],
  ["abs", { code: "b", arity: 0, kind: "float" }],
  ["sqrt", { code: "q", arity: 0, kind: "float" }],
  ["fma", { code: "f", arity: 2, kind: "float" }],
  ["equal", { code: "e", arity: 1, kind: "compare" }],
  ["greaterThan", { code: "g", arity: 1, kind: "compare" }],
  ["lessThan", { code: "l", arity: 1, kind: "compare" }],
  ["select", { code: "t", arity: 2, kind: "select" }],
  ["sum", { code: "+", arity: 0, kind: "reduce" }],
  ["min", { code: "-", arity: 0, kind: "reduce" }],
  ["max", { code: "*", arity: 0, kind: "reduce" }],
  ["dot", { code: "+", arity: 1, kind: "reduce" }],
]);
const MAX_STEPS = 64;
const MAX_CONSTANTS = 16;
const INPUTS = 3;
const MASK =
  "Use equal, greaterThan or lessThan to form a mask, then call mask.select(whenTrue, whenFalse) with two values.";
const CALLBACK =
  "Pass a synchronous arrow function or a named function with up to three plain parameters, for example (x, y) => x.mul(y).";
const BODY = "Use an expression or a block of const bindings ending in a return statement.";
const REDUCTION =
  "To reduce the batch, end the expression with sum(), min(), max() or dot(other) and return its result.";

function problemFor(kernel: KernelName, node: ts.Node, message: string, help: string): Problem {
  return { ok: false, node, message: "Simd." + kernel + " " + message, help };
}

function unwrap(t: TypeScript, expr: ts.Expression): ts.Expression {
  while (
    t.isParenthesizedExpression(expr) ||
    t.isAsExpression(expr) ||
    t.isTypeAssertionExpression(expr) ||
    t.isNonNullExpression(expr) ||
    t.isSatisfiesExpression(expr)
  )
    expr = expr.expression;
  return expr;
}

function numberLiteral(t: TypeScript, expr: ts.Node): number | undefined {
  let node = expr;
  let sign = 1;
  while (t.isPrefixUnaryExpression(node)) {
    if (node.operator === t.SyntaxKind.MinusToken) sign = -sign;
    else if (node.operator !== t.SyntaxKind.PlusToken) return;
    node = unwrap(t, node.operand);
  }
  return t.isNumericLiteral(node) ? sign * Number(node.text) : undefined;
}

function validScalar(kernel: KernelName, value: number) {
  if (kernel === "kernelF64") return Number.isFinite(value);
  return kernel === "kernelF32"
    ? Number.isFinite(Math.fround(value))
    : Number.isInteger(value) && value >= -2147483648 && value <= 2147483647;
}

function scalarHelp(kernel: KernelName) {
  if (kernel === "kernelF64") return "Use a finite number.";
  return kernel === "kernelF32"
    ? "Use a number that stays finite when rounded to f32."
    : "Use an integer between -2147483648 and 2147483647.";
}

/** Numbers identify input slots (0..2) or earlier results. Constants carry the exact lane bits. */
export function parseKernel(t: TypeScript, fn: KernelFunction, kernel: KernelName = "kernelF32"): KernelPlan | Problem {
  const expressionHelp =
    kernel !== "kernelI32"
      ? "Build the result with add, sub, mul, div, abs, sqrt, fma or a comparison followed by select."
      : "Build the result with add, sub, mul or a comparison followed by select.";
  const problem = (node: ts.Node, message: string, help = expressionHelp + " " + REDUCTION) =>
    problemFor(kernel, node, message, help);
  if (!fn.body || fn.asteriskToken || fn.modifiers?.some((m) => m.kind === t.SyntaxKind.AsyncKeyword))
    return problem(fn, "needs a synchronous function with a body", CALLBACK);
  const slots = new Map<string, KernelOperand>();
  for (const [i, p] of fn.parameters.entries()) {
    if (
      i >= INPUTS ||
      !t.isIdentifier(p.name) ||
      p.initializer ||
      p.dotDotDotToken ||
      p.questionToken ||
      p.name.text === "this" ||
      slots.has(p.name.text)
    )
      return problem(
        p,
        "takes at most three distinct, required parameters without defaults or destructuring",
        CALLBACK,
      );
    slots.set(p.name.text, i);
  }

  const steps: KernelPlan["steps"] = [];
  const masks = new Set<number>();
  const constants = new Set<number | bigint>();
  const scalar = new DataView(new ArrayBuffer(kernelTypes[kernel].array.BYTES_PER_ELEMENT));
  let terminal: ts.CallExpression | undefined;
  const expression = (expr: ts.Expression, depth = 0): KernelOperand | Problem => {
    const node = unwrap(t, expr);
    if (t.isIdentifier(node)) {
      return (
        slots.get(node.text) ??
        problem(
          node,
          "cannot use `" + node.text + "` from outside the kernel or before its declaration",
          "Use a local const or pass a changing value as the second or third input to run().",
        )
      );
    }
    const literal = numberLiteral(t, node);
    if (literal !== undefined) {
      if (!validScalar(kernel, literal)) return problem(node, "has an invalid scalar literal", scalarHelp(kernel));
      if (kernel === "kernelF64") {
        scalar.setFloat64(0, literal);
        return { bits: scalar.getBigUint64(0) };
      }
      if (kernel === "kernelF32") scalar.setFloat32(0, literal);
      else scalar.setInt32(0, literal);
      return { bits: scalar.getUint32(0) };
    }
    if (
      !t.isCallExpression(node) ||
      !t.isPropertyAccessExpression(node.expression) ||
      node.expression.questionDotToken ||
      node.questionDotToken
    )
      return problem(node, "expects an expression made from its inputs");
    const { name, expression: receiver } = node.expression;
    const op = kernelOps.get(name.text);
    if (!op || (op.kind === "float" && kernel === "kernelI32"))
      return problem(name, "has no operation named `" + name.text + "`");
    if (terminal || (op.kind === "reduce" && depth !== 0))
      return problem(node, "allows a single reduction as the final operation", REDUCTION);
    const { arity } = op;
    if (node.arguments.length !== arity)
      return problem(node, "`" + name.text + "()` takes " + arity + (arity === 1 ? " argument" : " arguments"));
    if (depth + steps.length >= MAX_STEPS)
      return problem(
        node,
        "exceeds the limit of 64 operations",
        "Split the expression into smaller kernels or reuse common results with const.",
      );
    const args: KernelOperand[] = [];
    for (const arg of [receiver, ...node.arguments]) {
      const slot = expression(arg, depth + 1);
      if (typeof slot !== "number") {
        if ("ok" in slot) return slot;
        if (args.length === 0)
          return problem(
            arg,
            "cannot call a kernel method on a number",
            "Call the method on a kernel expression, for example x.mul(2).",
          );
        constants.add(slot.bits);
        if (constants.size > MAX_CONSTANTS)
          return problem(
            arg,
            "exceeds the limit of 16 distinct scalar constants",
            "Reuse a constant or split the expression into smaller kernels.",
          );
      } else if (op.kind === "select" && args.length === 0) {
        if (!masks.has(slot)) return problem(arg, "requires a comparison mask before select()", MASK);
      } else if (masks.has(slot)) return problem(arg, "cannot use a comparison mask as a value", MASK);
      args.push(slot);
    }
    if (op.kind === "compare") masks.add(INPUTS + steps.length);
    if (op.kind === "reduce") terminal = node;
    steps.push({ op: name.text, args });
    return INPUTS + steps.length - 1;
  };

  let result: ts.Expression;
  if (t.isBlock(fn.body)) {
    const statements = fn.body.statements.filter((s) => !t.isEmptyStatement(s));
    const last = statements.pop();
    for (const statement of statements) {
      if (
        !t.isVariableStatement(statement) ||
        !(statement.declarationList.flags & t.NodeFlags.Const) ||
        statement.declarationList.flags & t.NodeFlags.Using
      )
        return problem(statement, "only allows const bindings before the return", BODY);
      for (const decl of statement.declarationList.declarations) {
        if (!decl.initializer || !t.isIdentifier(decl.name) || slots.has(decl.name.text))
          return problem(decl, "needs a unique local name and an expression in each const binding", BODY);
        const slot = expression(decl.initializer);
        if (typeof slot !== "number" && "ok" in slot) return slot;
        slots.set(decl.name.text, slot);
      }
    }
    if (!last || !t.isReturnStatement(last) || !last.expression)
      return problem(last ?? fn.body, "must return an expression", BODY);
    result = last.expression;
  } else result = fn.body;
  const slot = expression(result);
  if (typeof slot !== "number")
    return "ok" in slot
      ? slot
      : problem(
          result,
          "cannot return a scalar literal",
          "Return a kernel expression or a reduction. Use numbers as operands, for example x.add(1).",
        );
  if (terminal && slot !== INPUTS + steps.length - 1)
    return problem(terminal, "must return the result of the reduction", REDUCTION);
  if (masks.has(slot)) return problem(result, "cannot return a comparison mask", MASK);
  return { ok: true, steps, result: slot };
}

export function kernelReduction(plan: KernelPlan) {
  const step = plan.steps[plan.result - INPUTS];
  return step && kernelOps.get(step.op)!.kind === "reduce" ? step : undefined;
}

/** The host requires inputs up to the highest one reachable from the result. */
export function kernelInputs(plan: KernelPlan): number {
  const live = new Set([plan.result]);
  for (let i = plan.steps.length - 1; i >= 0; i--) {
    if (live.has(INPUTS + i)) for (const slot of plan.steps[i]!.args) if (typeof slot === "number") live.add(slot);
  }
  for (let i = INPUTS - 1; i > 0; i--) if (live.has(i)) return i + 1;
  return 1;
}

function declaration(t: TypeScript, checker: ts.TypeChecker, name: ts.Node) {
  const symbol =
    t.isShorthandPropertyAssignment(name.parent) && name.parent.name === name
      ? checker.getShorthandAssignmentValueSymbol(name.parent)
      : checker.getSymbolAtLocation(name);
  return (symbol && symbol.flags & t.SymbolFlags.Alias ? checker.getAliasedSymbol(symbol) : symbol)?.valueDeclaration;
}

function propertyValue(t: TypeScript, decl: ts.Declaration) {
  if (t.isPropertyAssignment(decl)) return decl.initializer;
  if (t.isShorthandPropertyAssignment(decl)) return decl.name;
  return;
}

type Replacement = (decl: ts.Declaration, read: ts.Expression) => ts.Expression | null | undefined;
type Binding = ts.Expression | ts.FunctionDeclaration;

function binding(t: TypeScript, checker: ts.TypeChecker, expr: ts.Expression): Binding;
function binding(
  t: TypeScript,
  checker: ts.TypeChecker,
  expr: ts.Expression,
  replacement?: Replacement,
): Binding | null;
function binding(
  t: TypeScript,
  checker: ts.TypeChecker,
  expr: ts.Expression,
  replacement?: Replacement,
): Binding | null {
  let node = unwrap(t, expr);
  const seen = new Set<ts.Node>();
  while (!seen.has(node)) {
    seen.add(node);
    let name: ts.Node = node;
    if (t.isPropertyAccessExpression(node) || t.isElementAccessExpression(node)) {
      const owner = unwrap(t, node.expression);
      if (!t.isIdentifier(owner) || !checker.getSymbolAtLocation(owner)?.declarations?.some(t.isNamespaceImport)) break;
      name = t.isPropertyAccessExpression(node) ? node.name : node.argumentExpression;
      if (t.isElementAccessExpression(node) && !t.isStringLiteralLike(name)) break;
    } else if (!t.isIdentifier(node)) break;
    const decl = declaration(t, checker, name);
    if (!decl) break;
    if (t.isFunctionDeclaration(decl)) {
      const value = replacement?.(decl, node);
      if (value === null) return null;
      if (!value) return decl;
      node = unwrap(t, value);
      continue;
    }
    if (!t.isVariableDeclaration(decl) || !decl.initializer || !(decl.parent.flags & t.NodeFlags.Const)) break;
    node = unwrap(t, decl.initializer);
  }
  return node;
}

function member(t: TypeScript, checker: ts.TypeChecker, callee: ts.Node) {
  if (t.isPropertyAccessExpression(callee)) return { receiver: callee.expression, name: callee.name.text };
  if (t.isElementAccessExpression(callee)) {
    const key = binding(t, checker, callee.argumentExpression);
    if (t.isStringLiteralLike(key)) return { receiver: callee.expression, name: key.text };
    return;
  }
  if (!t.isIdentifier(callee)) return;
  const decl = declaration(t, checker, callee);
  if (
    !decl ||
    !t.isBindingElement(decl) ||
    !t.isObjectBindingPattern(decl.parent) ||
    decl.initializer ||
    decl.dotDotDotToken
  )
    return;
  const owner = decl.parent.parent;
  if (!t.isVariableDeclaration(owner) || !owner.initializer || !(owner.parent.flags & t.NodeFlags.Const)) return;
  const key = decl.propertyName ?? decl.name;
  if (t.isIdentifier(key) || t.isStringLiteralLike(key)) return { receiver: owner.initializer, name: key.text };
  return;
}

function nullish(t: TypeScript, checker: ts.TypeChecker, expr: ts.Expression) {
  const value = binding(t, checker, expr);
  if (value.kind === t.SyntaxKind.NullKeyword || t.isVoidExpression(value)) return true;
  const symbol = checker.getSymbolAtLocation(value);
  return symbol && checker.isUndefinedSymbol(symbol);
}

function invocation(t: TypeScript, checker: ts.TypeChecker, call: ts.CallExpression) {
  let callee = binding(t, checker, call.expression);
  let args = spreadArgs(t, call.arguments);
  if (t.isPropertyAccessExpression(callee) && (callee.name.text === "call" || callee.name.text === "apply")) {
    if (args[0] && t.isSpreadElement(args[0])) return;
    if (callee.name.text === "call") args = args.slice(1);
    else {
      const array = args[1] && unwrap(t, args[1]);
      if (array && t.isArrayLiteralExpression(array)) args = spreadArgs(t, array.elements);
      else if (!array || nullish(t, checker, array)) args = [];
      else return;
    }
    callee = binding(t, checker, callee.expression);
  }
  return { callee, args };
}

function loopCarriesWrite(t: TypeScript, decl: ts.Declaration, read: ts.Expression, write: ts.Node) {
  return t.findAncestor(read, (loop) => {
    if (t.isFunctionLike(loop)) return "quit";
    if (!t.isIterationStatement(loop, false) || write.end > loop.end) return false;
    if (t.isForStatement(loop) && loop.initializer && read.end <= loop.initializer.end) return false;
    if ((t.isForInStatement(loop) || t.isForOfStatement(loop)) && read.end <= loop.expression.end) return false;
    // A literal in the loop body creates a fresh object on every iteration.
    return !t.findAncestor(decl, (node) => node === loop.statement);
  });
}

// Only an unconditional write in the same statement list gives a known replacement.
function replacements(t: TypeScript, program: ts.Program, units: readonly Unit[]): Replacement {
  const checker = program.getTypeChecker();
  const builtins = new Builtins(t, program, checker);
  const writes = new Map<ts.Declaration, { site: ts.Node; value: ts.Expression | null }[]>();
  const add = (decl: ts.Declaration, site: ts.Node, value: ts.Expression | null = null) => {
    const previous = writes.get(decl);
    if (previous) previous.push({ site, value });
    else writes.set(decl, [{ site, value }]);
  };
  const property = (owner: ts.ObjectLiteralExpression, name: string | null, site: ts.Node, value?: ts.Expression) => {
    if (name === null) return owner.properties.forEach((p) => add(p, site));
    const decl = checker.getTypeAtLocation(owner).getProperty(name)?.valueDeclaration;
    if (decl) add(decl, site, value);
  };
  const key = (expr: ts.Expression | undefined) => {
    const name = expr && binding(t, checker, expr);
    return name && t.isStringLiteralLike(name) ? name.text : null;
  };
  const call = (node: ts.CallExpression) => {
    if (!node.arguments.length) return;
    const target = invocation(t, checker, node);
    if (!target) return;
    const { callee, args } = target;
    for (const [i, arg] of args.entries()) {
      const ref = unwrap(t, arg);
      if (!t.isIdentifier(ref) && !t.isPropertyAccessExpression(ref) && !t.isElementAccessExpression(ref)) continue;
      const owner = binding(t, checker, ref);
      if (!t.isObjectLiteralExpression(owner)) continue;
      const method = t.isFunctionDeclaration(callee) ? null : builtins.path(callee);
      if (method === "Object.assign" || method === "Object.defineProperties") {
        if (i !== 0) continue;
        for (const source of args.slice(1)) {
          const obj = unwrap(t, source);
          if (!t.isObjectLiteralExpression(obj)) {
            property(owner, null, node);
            continue;
          }
          for (const p of obj.properties) {
            const name = !p.name
              ? null
              : t.isComputedPropertyName(p.name)
                ? key(p.name.expression)
                : builtins.memberName(p.name);
            const value = method === "Object.assign" ? propertyValue(t, p) : undefined;
            property(owner, name, node, value);
          }
        }
      } else if (method === "Reflect.set") {
        if (i === (args.length > 3 ? 3 : 0)) property(owner, key(args[1]), node);
      } else if (
        method === "Object.defineProperty" ||
        method === "Reflect.defineProperty" ||
        method === "Reflect.deleteProperty"
      ) {
        if (i === 0) property(owner, key(args[1]), node);
      } else if (!method || !/^(?:Object|Reflect|console)\.\w+$/.test(method)) {
        // A helper that receives this object can change any of its properties.
        property(owner, null, node);
      }
    }
  };
  const record = (expr: ts.Expression): void => {
    const node = unwrap(t, expr);
    if (t.isArrayLiteralExpression(node)) return node.elements.forEach(record);
    if (t.isObjectLiteralExpression(node)) {
      for (const p of node.properties) {
        if (t.isPropertyAssignment(p)) record(p.initializer);
        if (t.isShorthandPropertyAssignment(p)) record(p.name);
        if (t.isSpreadAssignment(p)) record(p.expression);
      }
      return;
    }
    if (t.isSpreadElement(node)) return record(node.expression);
    const site = node.parent;
    const value =
      t.isBinaryExpression(site) && site.operatorToken.kind === t.SyntaxKind.EqualsToken ? site.right : undefined;
    if (t.isIdentifier(node)) {
      const decl = declaration(t, checker, node);
      if (decl && t.isFunctionDeclaration(decl)) add(decl, site, value);
    } else if (t.isPropertyAccessExpression(node) || t.isElementAccessExpression(node)) {
      const owner = binding(t, checker, node.expression);
      if (!t.isObjectLiteralExpression(owner)) return;
      property(owner, member(t, checker, node)?.name ?? null, site, value);
    }
  };
  const visit = (node: ts.Node): void => {
    if (
      t.isBinaryExpression(node) &&
      node.operatorToken.kind >= t.SyntaxKind.FirstAssignment &&
      node.operatorToken.kind <= t.SyntaxKind.LastAssignment
    )
      record(node.left);
    else if (t.isCallExpression(node)) call(node);
    else if (t.isDeleteExpression(node)) record(node.expression);
    else if ((t.isForOfStatement(node) || t.isForInStatement(node)) && !t.isVariableDeclarationList(node.initializer))
      record(node.initializer);
    t.forEachChild(node, visit);
  };
  let scanned = false;
  return (decl, read) => {
    if (!scanned) {
      for (const unit of units) if (unit.sourceFile) visit(unit.sourceFile);
      scanned = true;
    }
    const targets = writes.get(decl);
    if (!targets) return;
    const scope = (node: ts.Node) => t.isBlock(node) || t.isSourceFile(node) || t.isFunctionLike(node);
    const block = t.findAncestor(read, scope);
    let value: ts.Expression | null | undefined;
    for (const write of targets) {
      if (write.site.end > read.pos && t.findAncestor(write.site, scope) === block) {
        if (value === undefined && loopCarriesWrite(t, decl, read, write.site)) return null;
        continue;
      }
      const statement = write.site.parent;
      if (!t.isExpressionStatement(statement) || statement.parent !== block) return null;
      value = write.value;
    }
    return value;
  };
}

function spreadArgs(t: TypeScript, args: readonly ts.Expression[]): readonly ts.Expression[] {
  if (!args.some(t.isSpreadElement)) return args;
  return args.flatMap((arg) => {
    if (!t.isSpreadElement(arg)) return [arg];
    const array = unwrap(t, arg.expression);
    return t.isArrayLiteralExpression(array) ? spreadArgs(t, array.elements) : [arg];
  });
}

// run() accepts computed numbers. The kernel callback itself only accepts literals.
function scalarEvaluator(t: TypeScript, program: ts.Program) {
  const checker = program.getTypeChecker();
  const values = new Map<ts.Node, number | undefined>();
  const value = (expr: ts.Expression): number | undefined => {
    const node = binding(t, checker, expr);
    if (values.has(node)) return values.get(node);
    values.set(node, undefined);
    const result = evaluate(node);
    values.set(node, result);
    return result;
  };
  const evaluate = (node: ts.Node): number | undefined => {
    if (t.isNumericLiteral(node)) return Number(node.text);
    if (t.isPrefixUnaryExpression(node)) {
      const n = value(node.operand);
      if (n === undefined) return;
      if (node.operator === t.SyntaxKind.MinusToken) return -n;
      if (node.operator === t.SyntaxKind.PlusToken) return n;
      return;
    }
    if (t.isBinaryExpression(node)) {
      const x = value(node.left),
        y = value(node.right);
      if (x === undefined || y === undefined) return;
      switch (node.operatorToken.kind) {
        case t.SyntaxKind.PlusToken:
          return x + y;
        case t.SyntaxKind.MinusToken:
          return x - y;
        case t.SyntaxKind.AsteriskToken:
          return x * y;
        case t.SyntaxKind.SlashToken:
          return x / y;
        case t.SyntaxKind.PercentToken:
          return x % y;
        case t.SyntaxKind.AsteriskAsteriskToken:
          return x ** y;
      }
      return;
    }
    const builtin = (id: ts.Node) =>
      checker.getSymbolAtLocation(id)?.declarations?.some((d) => program.isSourceFileDefaultLibrary(d.getSourceFile()));
    if (t.isIdentifier(node) && (node.text === "Infinity" || node.text === "NaN") && builtin(node))
      return Number(node.text);
    const access = member(t, checker, node);
    if (!access) return;
    const owner = binding(t, checker, access.receiver);
    if (!t.isIdentifier(owner)) return;
    const name = access.name;
    if (owner.text === "globalThis" && (name === "NaN" || name === "Infinity")) {
      const key = t.isPropertyAccessExpression(node)
        ? node.name
        : t.isElementAccessExpression(node)
          ? node.argumentExpression
          : undefined;
      if (key && builtin(key)) return Number(name);
    }
    if (owner.text !== "Number" || !builtin(owner)) return;
    const constant: unknown = Object.getOwnPropertyDescriptor(Number, name)?.value;
    return typeof constant === "number" ? constant : undefined;
  };
  return value;
}

export function resolveKernelFunction(
  t: TypeScript,
  checker: ts.TypeChecker,
  expr: ts.Expression,
  replacement?: Replacement,
): KernelFunction | null | undefined {
  const target = binding(t, checker, expr, replacement);
  if (target === null) return null;
  if (t.isArrowFunction(target) || t.isFunctionExpression(target) || t.isFunctionDeclaration(target)) return target;
  return undefined;
}

function invalidInput(
  t: TypeScript,
  program: ts.Program,
  type: ts.Type,
  array: string,
  scalar: KernelName | undefined,
): boolean {
  if (type.isUnion()) return type.types.every((part) => invalidInput(t, program, part, array, scalar));
  const f = t.TypeFlags;
  if (scalar && type.flags & f.NumberLike) return type.isNumberLiteral() && !validScalar(scalar, type.value);
  if (
    type.flags &
    (f.StringLike | f.NumberLike | f.BigIntLike | f.BooleanLike | f.ESSymbolLike | f.Null | f.Undefined | f.Void)
  )
    return true;
  if (program.getTypeChecker().isTupleType(type)) return true;
  const symbol = type.getSymbol();
  if (!symbol?.declarations?.some((d) => program.isSourceFileDefaultLibrary(d.getSourceFile()))) return false;
  if (symbol.name === array) {
    const [backing] = program.getTypeChecker().getTypeArguments(type as ts.TypeReference);
    return backing?.getSymbol()?.name === "SharedArrayBuffer";
  }
  return /^(?:(?:Int|Uint|Float|BigInt|BigUint)\d+(?:Clamped)?Array|(?:Shared)?ArrayBuffer|DataView|Array|ReadonlyArray|Number|Boolean|String)$/.test(
    symbol.name,
  );
}

/** Only constructors with a known fixed size. A mutable array or a view can change before run(). */
function knownBytes(
  t: TypeScript,
  program: ts.Program,
  node: ts.Node,
  array: (typeof kernelTypes)[KernelName]["array"],
): number | undefined {
  const checker = program.getTypeChecker();
  if (t.isNewExpression(node)) {
    const ctor = checker.getResolvedSignature(node)?.declaration;
    if (
      !ctor ||
      !program.isSourceFileDefaultLibrary(ctor.getSourceFile()) ||
      !t.isInterfaceDeclaration(ctor.parent) ||
      ctor.parent.name.text !== array.name + "Constructor"
    )
      return;
    const length = node.arguments?.[0];
    if (!length) return 0;
    const size = unwrap(t, length);
    if (t.isNumericLiteral(size)) return array.BYTES_PER_ELEMENT * Math.trunc(Number(size.text));
    if (t.isArrayLiteralExpression(size) && !size.elements.some(t.isSpreadElement))
      return array.BYTES_PER_ELEMENT * size.elements.length;
    const count = node.arguments?.[2] && unwrap(t, node.arguments[2]);
    if (count && t.isNumericLiteral(count) && checker.getTypeAtLocation(size).getSymbol()?.name === "ArrayBuffer")
      return array.BYTES_PER_ELEMENT * Math.trunc(Number(count.text));
    if (t.isNewExpression(size) && size.arguments?.length === 1 && !count) {
      const buffer = checker.getResolvedSignature(size)?.declaration;
      const length = size.arguments[0]!;
      const offset = node.arguments?.[1];
      if (
        buffer &&
        t.isInterfaceDeclaration(buffer.parent) &&
        buffer.parent.name.text === "ArrayBufferConstructor" &&
        program.isSourceFileDefaultLibrary(buffer.getSourceFile()) &&
        t.isNumericLiteral(length) &&
        (!offset || t.isNumericLiteral(offset))
      )
        return Math.trunc(Number(length.text)) - (offset ? Math.trunc(Number(offset.text)) : 0);
    }
  } else if (t.isCallExpression(node)) {
    const method = checker.getResolvedSignature(node)?.declaration;
    if (!method || !t.isMethodSignature(method) || !t.isIdentifier(method.name)) return;
    if (
      method.name.text === "of" &&
      t.isInterfaceDeclaration(method.parent) &&
      method.parent.name.text === array.name + "Constructor" &&
      program.isSourceFileDefaultLibrary(method.getSourceFile()) &&
      !node.arguments.some(t.isSpreadElement)
    )
      return node.arguments.length * array.BYTES_PER_ELEMENT;
    if (
      method.name.text === "alloc" &&
      method.getSourceFile() === program.getSourceFile(stdModuleFile("skathi:memory"))
    ) {
      const length = node.arguments[0] && unwrap(t, node.arguments[0]);
      if (length && t.isNumericLiteral(length)) return Number(length.text);
    }
  }
  return;
}

export function kernelFindings(
  t: TypeScript,
  program: ts.Program,
  units: readonly Unit[],
  liveness: BundleLiveness | null = null,
): Finding[] {
  const sdk = program.getSourceFile(stdModuleFile("skathi:intrinsics"));
  if (!sdk) return [];
  const checker = program.getTypeChecker();
  const out: Finding[] = [];
  const replacement = replacements(t, program, units);
  const scalarValue = scalarEvaluator(t, program);
  const paths = new Map(units.map((u) => [u.sourceFile, u.path]));
  const live = (call: ts.CallExpression) => {
    if (!liveness) return true;
    const source = call.getSourceFile();
    return liveness.live(paths.get(source) ?? source.fileName, nodeRange(source, call), "call");
  };
  const seen = new Set<ts.Node>();
  const report = (node: ts.Node, code: string, message: string, help: string) => {
    if (seen.has(node)) return;
    seen.add(node);
    const source = node.getSourceFile();
    out.push({
      code,
      message,
      file: paths.get(source) ?? source.fileName,
      range: nodeRange(source, node),
      help,
      related: [],
    });
  };
  const plans = new Map<ts.CallExpression, KernelPlan | Problem>();
  const parse = ({ call, args }: Invocation, kernel: KernelName) => {
    const saved = plans.get(call);
    if (saved) return saved;
    const arg = args[0];
    const fn = arg && args.length === 1 && resolveKernelFunction(t, checker, arg, replacement);
    if (fn === null) return;
    const parsed = fn
      ? parseKernel(t, fn, kernel)
      : problemFor(kernel, args[1] ?? arg ?? call, "requires one statically known callback", CALLBACK);
    plans.set(call, parsed);
    return parsed;
  };
  const method = (call: ts.CallExpression, resolveSource = true): KernelMethod | undefined => {
    const target = invocation(t, checker, call);
    if (!target) return;
    const { callee, args } = target;
    const access = member(t, checker, callee);
    let signature: ts.Declaration | undefined;
    if (access) {
      const methodName = access.name;
      const receiver = binding(t, checker, access.receiver);
      if (!isKernelName(methodName) && methodName !== "run" && !t.isObjectLiteralExpression(receiver)) return;
      // The factory determines the buffer type even when a cast changes its declared return type.
      if (resolveSource && methodName === "run" && t.isCallExpression(receiver)) {
        const source = method(receiver, false);
        if (source?.run === false) return { kernel: source.kernel, run: true, source, call, args };
      }
      const type = checker.getNonNullableType(checker.getTypeAtLocation(receiver));
      signature = type.getProperty(methodName)?.valueDeclaration;
      const property = signature && propertyValue(t, signature);
      if (signature && property) {
        const update = replacement(signature, access.receiver);
        if (update === null) return;
        const init = binding(t, checker, update ?? property, replacement);
        if (init === null) return;
        signature = checker.getTypeAtLocation(init).getCallSignatures()[0]?.declaration;
      }
    } else signature = checker.getTypeAtLocation(callee).getCallSignatures()[0]?.declaration;
    if (
      !signature ||
      signature.getSourceFile() !== sdk ||
      !t.isMethodSignature(signature) ||
      !t.isIdentifier(signature.name)
    )
      return;
    const name = signature.name.text;
    if (isKernelName(name)) return { kernel: name, run: false, call, args };
    if (name !== "run" || !t.isInterfaceDeclaration(signature.parent)) return;
    const owner = signature.parent.name.text;
    if (owner === "KernelF32" || owner === "ReductionF32")
      return { kernel: "kernelF32", run: true, reduction: owner === "ReductionF32", call, args };
    if (owner === "KernelF64" || owner === "ReductionF64")
      return { kernel: "kernelF64", run: true, reduction: owner === "ReductionF64", call, args };
    if (owner === "KernelI32" || owner === "ReductionI32")
      return { kernel: "kernelI32", run: true, reduction: owner === "ReductionI32", call, args };
    return;
  };
  const run = (target: Extract<KernelMethod, { run: true }>) => {
    const { call, args } = target;
    const kind = target.kernel;
    const { array, lane } = kernelTypes[kind];
    const unit = array.BYTES_PER_ELEMENT;
    let inputs = 1;
    let reduction: boolean;
    if ("source" in target) {
      const plan = parse(target.source, kind);
      if (!plan?.ok) return;
      inputs = kernelInputs(plan);
      reduction = !!kernelReduction(plan);
    } else reduction = target.reduction;
    const name = (reduction ? "Reduction" : "Kernel") + lane + ".run";
    const required = reduction ? inputs : inputs + 1;
    const exact = reduction && "source" in target;
    const limit = exact ? required : reduction ? INPUTS : INPUTS + 1;
    if (args.length > limit && !args.some(t.isSpreadElement)) {
      report(
        args[limit]!,
        "SK7003",
        name +
          (exact
            ? ` takes exactly ${inputs} ${inputs === 1 ? "input" : "inputs"}`
            : reduction
              ? " accepts at most three inputs"
              : " accepts a destination and at most three inputs"),
        reduction
          ? "Pass only the inputs. The result is a number."
          : "Pass a destination, an input buffer and up to two more buffers or numbers.",
      );
      return;
    }
    let bytes: number | undefined;
    for (let i = 0; i < Math.max(required, args.length); i++) {
      const arg = args[i];
      if (!arg) {
        report(
          call,
          "SK7003",
          name +
            " requires " +
            (reduction ? "" : "a destination and ") +
            inputs +
            (inputs === 1 ? " input" : " inputs"),
          "Pass all inputs through the last one used by the kernel, in parameter order.",
        );
        return;
      }
      if (t.isSpreadElement(arg)) return;
      const value = binding(t, checker, arg);
      const type = checker.getTypeAtLocation(value);
      if (i >= required && type.flags & t.TypeFlags.Undefined) continue;
      const scalar = i >= (reduction ? 1 : 2) ? kind : undefined;
      const literal = scalar && type.flags & t.TypeFlags.NumberLike ? scalarValue(arg) : undefined;
      if (literal !== undefined && !validScalar(kind, literal)) {
        report(arg, "SK7003", `${name} has an invalid scalar at argument ${i + 1}`, scalarHelp(kind));
        continue;
      }
      if (
        t.isObjectLiteralExpression(value) ||
        t.isFunctionDeclaration(value) ||
        t.isFunctionExpression(value) ||
        t.isArrowFunction(value) ||
        invalidInput(t, program, type, array.name, scalar)
      ) {
        report(
          arg,
          "SK7003",
          `${name} requires an ${lane.toLowerCase()} buffer${scalar ? " or number" : ""} at argument ${i + 1}`,
          `Pass a NativeBuffer or a fixed, non-shared ${array.name}.` + (scalar ? " " + scalarHelp(kind) : ""),
        );
        continue;
      }
      if (i >= required) continue;
      const size = knownBytes(t, program, value, array);
      if (size === undefined) continue;
      if (size % unit !== 0 || (bytes !== undefined && size !== bytes)) {
        report(
          arg,
          "SK7003",
          size % unit !== 0
            ? `${name} cannot read a whole number of ${unit * 8}-bit values from ${size} bytes`
            : `${name} received buffers of ${bytes} and ${size} bytes`,
          `Use equal byte lengths with ${unit} bytes per value. Use subarray() to select a range.`,
        );
        return;
      }
      bytes = size;
    }
  };
  const visit = (node: ts.Node): void => {
    if (t.isCallExpression(node)) {
      const target = method(node);
      if (target && live(node)) {
        if (target.run) run(target);
        else {
          const parsed = parse(target, target.kernel);
          if (parsed && !parsed.ok) report(parsed.node, "SK7002", parsed.message, parsed.help);
        }
      }
    }
    t.forEachChild(node, visit);
  };
  for (const unit of units) if (unit.sourceFile && unit.sourceFile !== sdk) visit(unit.sourceFile);
  return out;
}
