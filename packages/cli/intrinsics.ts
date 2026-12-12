import ts from "typescript";
import {
  isKernelName,
  kernelOps,
  kernelReduction,
  kernelTypes,
  parseKernel,
  resolveKernelFunction,
  type KernelName,
  type KernelOperand,
  type KernelPlan,
} from "./check/kernel";
import { applyEdits, type Edit } from "./sourcemap";

export type KernelFormat = 1 | 2 | 3 | 4 | 5;

/** Only features required by the target workload, independent of the processor running the CLI. */
export interface HostCpu {
  arch: "arm64" | "x64";
  guaranteed: string[];
}

export function readHostCpu(cpu: unknown): HostCpu | undefined {
  if (!cpu || typeof cpu !== "object" || !("arch" in cpu) || !("guaranteed" in cpu)) return;
  const { arch, guaranteed } = cpu;
  if (
    (arch !== "arm64" && arch !== "x64") ||
    !Array.isArray(guaranteed) ||
    !guaranteed.every((f) => typeof f === "string")
  )
    return;
  return { arch, guaranteed };
}

const FEATURES = new Map([
  ["Sse", "sse"],
  ["Sse2", "sse2"],
  ["Sse3", "sse3"],
  ["Ssse3", "ssse3"],
  ["Sse41", "sse4.1"],
  ["Sse42", "sse4.2"],
  ["Avx", "avx"],
  ["Avx2", "avx2"],
  ["Fma", "fma"],
  ["Neon", "neon"],
]);

function isRead(node: ts.Node): boolean {
  for (let parent = node.parent; ; node = parent, parent = node.parent) {
    if (
      ts.isParenthesizedExpression(parent) ||
      ts.isAsExpression(parent) ||
      ts.isNonNullExpression(parent) ||
      ts.isTypeAssertionExpression(parent) ||
      ts.isSatisfiesExpression(parent) ||
      ts.isArrayLiteralExpression(parent) ||
      ts.isObjectLiteralExpression(parent) ||
      ts.isPropertyAssignment(parent) ||
      ts.isSpreadElement(parent) ||
      ts.isSpreadAssignment(parent)
    )
      continue;
    if (ts.isBinaryExpression(parent) && parent.left === node)
      return (
        parent.operatorToken.kind < ts.SyntaxKind.FirstAssignment ||
        parent.operatorToken.kind > ts.SyntaxKind.LastAssignment
      );
    if (ts.isForOfStatement(parent) || ts.isForInStatement(parent)) return parent.initializer !== node;
    if (ts.isPrefixUnaryExpression(parent))
      return parent.operator !== ts.SyntaxKind.PlusPlusToken && parent.operator !== ts.SyntaxKind.MinusMinusToken;
    return (
      !ts.isPostfixUnaryExpression(parent) &&
      !ts.isDeleteExpression(parent) &&
      !ts.isJsxOpeningElement(parent) &&
      !ts.isJsxSelfClosingElement(parent) &&
      !ts.isJsxClosingElement(parent)
    );
  }
}

/** Restrict folding to the imported binding. A property named Avx2 can itself be a getter. */
function imported(checker: ts.TypeChecker, expr: ts.Expression): string | undefined {
  const member = ts.isPropertyAccessExpression(expr) && !expr.questionDotToken ? expr : null;
  const id = member?.expression ?? expr;
  if (!ts.isIdentifier(id)) return;
  const decl = checker.getSymbolAtLocation(id)?.declarations?.[0];
  if (!decl) return;
  const bindings = ts.isImportSpecifier(decl) ? decl.parent : decl;
  if (!ts.isNamedImports(bindings) && !ts.isNamespaceImport(bindings)) return;
  const clause = bindings.parent;
  if (!ts.isImportClause(clause) || clause.isTypeOnly) return;
  const source = clause.parent.moduleSpecifier;
  if (!ts.isStringLiteral(source) || source.text !== "skathi:intrinsics") return;
  if (ts.isNamespaceImport(decl)) return member?.name.text;
  if (!member && ts.isImportSpecifier(decl) && !decl.isTypeOnly) return (decl.propertyName ?? decl.name).text;
  return undefined;
}

// Visit only reachable steps and intern equal operations after numbering their inputs.
function encode(plan: KernelPlan, kernel: KernelName): string {
  const { array, prefix } = kernelTypes[kernel];
  const digits = 2 * array.BYTES_PER_ELEMENT;
  const slots = ["0", "1", "2"];
  const instructions = new Map<string, string>();
  const visit = (slot: KernelOperand): string => {
    if (typeof slot !== "number") return "#" + slot.bits.toString(16).padStart(digits, "0");
    const saved = slots[slot];
    if (saved !== undefined) return saved;
    const step = plan.steps[slot - 3]!;
    const instruction = kernelOps.get(step.op === "dot" ? "mul" : step.op)!.code + step.args.map(visit).join("");
    let index = instructions.get(instruction);
    if (index === undefined) {
      index = String.fromCharCode(0x30 + 3 + instructions.size);
      instructions.set(instruction, index);
    }
    return (slots[slot] = index);
  };
  const reduction = kernelReduction(plan);
  const fold = reduction ? kernelOps.get(reduction.op)!.code : "";
  const result = visit(reduction && reduction.op !== "dot" ? reduction.args[0]! : plan.result);
  return prefix + fold + result + [...instructions.keys()].join("");
}

function compileKernel(
  checker: ts.TypeChecker,
  file: ts.SourceFile,
  call: ts.CallExpression,
  format: KernelFormat,
): (Edit & { encoded: string }) | null {
  const callee = call.expression;
  if (
    !ts.isPropertyAccessExpression(callee) ||
    callee.questionDotToken ||
    call.questionDotToken ||
    !isKernelName(callee.name.text) ||
    format < kernelTypes[callee.name.text].format ||
    call.arguments.length !== 1 ||
    imported(checker, callee.expression) !== "Simd"
  )
    return null;
  const arg = call.arguments[0]!;
  const fn = resolveKernelFunction(ts, checker, arg);
  // Keep reads of named functions in place, including initialization and live binding checks.
  if (!fn || fn.pos < arg.pos || fn.end > arg.end) return null;
  const plan = parseKernel(ts, fn, callee.name.text);
  if (!plan.ok) return null;
  if (format < 4 && plan.steps.some((step) => step.args.some((arg) => typeof arg !== "number"))) return null;
  if (format < 3 && kernelReduction(plan)) return null;
  if (format < 2 && plan.steps.some((step) => kernelOps.get(step.op)!.kind === "compare")) return null;
  const start = callee.name.getStart(file);
  const original = file.text.slice(start, call.end);
  const encoded = encode(plan, callee.name.text);
  const head = `_k1(${JSON.stringify(encoded)}`;
  // Keep the original line breaks. A compact callback can be shorter than its encoded constants.
  const endOfLine = original.search(/[\r\n]/);
  const rest = original.slice(endOfLine < 0 ? head.length : Math.min(head.length, endOfLine), -1);
  return { start, end: call.end, text: head + rest.replace(/[^\r\n]/g, " ") + ")", encoded };
}

export class IntrinsicsLowering {
  private readonly checks = new Map<string, boolean>();
  readonly plans = new Set<string>();
  folded = 0;
  compiled = 0;

  constructor(
    cpu?: HostCpu,
    private readonly kernels: boolean | KernelFormat = false,
  ) {
    if (!cpu) return;
    for (const feature of FEATURES.values()) {
      if ((feature === "neon") !== (cpu.arch === "arm64")) this.checks.set(feature, false);
      else if (cpu.guaranteed.includes(feature)) this.checks.set(feature, true);
    }
  }

  lower(path: string, source: string): string | null {
    if (!source.includes("skathi:intrinsics")) return null;
    const file = ts.createSourceFile(
      /\.[cm]?[jt]sx?$/.test(path) ? path : path + ".ts",
      source,
      ts.ScriptTarget.Latest,
      true,
    );
    const options = { allowJs: true, noLib: true, noResolve: true, types: [] };
    const host = ts.createCompilerHost(options);
    host.getSourceFile = (name) => (name === file.fileName ? file : undefined);
    const program = ts.createProgram([file.fileName], options, host);
    const checker = program.getTypeChecker();

    const featureOf = (node: ts.Node): string | undefined => {
      if (
        ts.isPropertyAccessExpression(node) &&
        !node.questionDotToken &&
        node.name.text === "isSupported" &&
        isRead(node)
      )
        return FEATURES.get(imported(checker, node.expression) ?? "");
      if (ts.isCallExpression(node) && !node.questionDotToken && node.arguments.length === 1) {
        const callee = node.expression;
        const arg = node.arguments[0]!;
        if (
          ts.isPropertyAccessExpression(callee) &&
          !callee.questionDotToken &&
          callee.name.text === "supports" &&
          ts.isStringLiteral(arg) &&
          imported(checker, callee.expression) === "Cpu"
        )
          return arg.text;
      }
      return undefined;
    };
    const edits: Edit[] = [];
    const format = this.kernels === true ? 1 : this.kernels;
    const visit = (node: ts.Node): void => {
      if (format && ts.isCallExpression(node)) {
        const edit = compileKernel(checker, file, node, format);
        if (edit) {
          this.compiled++;
          this.plans.add(edit.encoded);
          edits.push(edit);
          return;
        }
      }
      const feature = featureOf(node);
      const value = feature && this.checks.get(feature);
      if (typeof value !== "boolean") return ts.forEachChild(node, visit);
      const start = node.getStart(file);
      const literal = String(value);
      // Preserve source positions even when a check is split over several lines.
      if (/[\r\n]/.test(source.slice(start, start + literal.length))) return;
      const text = literal + source.slice(start + literal.length, node.end).replace(/[^\r\n]/g, " ");
      edits.push({ start, end: node.end, text });
      this.folded++;
    };
    ts.forEachChild(file, visit);
    if (!edits.length) return null;
    return applyEdits(source, edits);
  }
}
